//! Editing the items of the desktop menu in the settings window, apart from how the window shows them.

use crate::config::{Config, DesktopMenu, MenuItem};

/// Where a move takes the selected item.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Direction {
    Up,
    Down,
    /// To the end of the submenu right above.
    In,
    /// To right after the submenu it is in.
    Out,
}

/// How many submenus, one in the other, adding or a move may make. A file nested far deeper cannot be read back once saved, and at the
/// smallest width of the settings window a name still has to be readable at this depth.
pub const MAX_SUBMENU_DEPTH: usize = 8;

/// The items while they are edited.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Draft {
    pub items: Vec<MenuItem>,
    /// The place of the selected item: its number in each list on the way to it, from the outermost one, counted from 0. A place with no
    /// item counts as none selected.
    pub selected: Option<Vec<usize>>,
}

impl Draft {
    /// The items of the settings, with none selected.
    pub fn of(menu: &DesktopMenu) -> Self {
        Self { items: menu.items.clone().unwrap_or_default(), selected: None }
    }

    /// Whether the items differ from those of the settings.
    pub fn is_changed(&self, menu: &DesktopMenu) -> bool {
        self.items != menu.items.as_deref().unwrap_or_default()
    }

    /// Goes back to the items of the settings. The selection stays at its place if there is still an item there.
    pub fn revert(&mut self, menu: &DesktopMenu) {
        let selected = self.selected.take();
        *self = Self::of(menu);
        self.selected = selected.filter(|place| item_at(&self.items, place).is_some());
    }

    /// Puts the items into the settings and has `save` write them. If that fails, the settings keep the items they had, so that the
    /// draft still counts as changed.
    pub fn apply(&self, config: &mut Config, save: impl FnOnce(&Config) -> Result<(), String>) -> Result<(), String> {
        let before = config.desktop_menu.items.replace(self.items.clone());
        let result = save(config);
        if result.is_err() {
            config.desktop_menu.items = before;
        }
        result
    }

    /// Turns the menu on or off. The default items that the first time brings go into the draft too.
    pub fn turn(&mut self, menu: &mut DesktopMenu, on: bool) {
        if !on {
            menu.enabled = false;
            return;
        }
        let first = menu.items.is_none();
        menu.enable();
        if first {
            self.revert(menu);
        }
    }

    /// Every item with its place, those in a submenu right after it.
    pub fn rows(&self) -> Vec<(Vec<usize>, &MenuItem)> {
        fn walk<'a>(items: &'a [MenuItem], parent: &[usize], rows: &mut Vec<(Vec<usize>, &'a MenuItem)>) {
            for (at, item) in items.iter().enumerate() {
                let place = [parent, &[at]].concat();
                rows.push((place.clone(), item));
                if let MenuItem::Submenu { items, .. } = item {
                    walk(items, &place, rows);
                }
            }
        }
        let mut rows = Vec::new();
        walk(&self.items, &[], &mut rows);
        rows
    }

    pub fn selected_item(&self) -> Option<&MenuItem> {
        item_at(&self.items, self.selected.as_deref()?)
    }

    pub fn selected_item_mut(&mut self) -> Option<&mut MenuItem> {
        let (&at, parent) = self.selected.as_deref()?.split_last()?;
        list_mut(&mut self.items, parent)?.get_mut(at)
    }

    /// Whether the selected item can move that way.
    pub fn can_move(&self, direction: Direction) -> bool {
        self.destination(direction).is_some()
    }

    /// Whether the selected item is right below a submenu and cannot move into it only because that would be too deep.
    pub fn is_too_deep_to_move_in(&self) -> bool {
        self.place_inside_above().is_some() && !self.can_move(Direction::In)
    }

    /// Moves the selected item, with all that is in it, and keeps it selected. Does nothing if it cannot move that way.
    pub fn move_selected(&mut self, direction: Direction) {
        let Some(to) = self.destination(direction) else { return };
        self.relocate(to);
    }

    /// Where the selected item goes if dropped on the row of the item at `onto`, or below all rows for `None`. `height` is how far down
    /// the row the pointer is, from 0 at its top to 1 at its bottom. The place is the one to insert at before the item is taken out.
    /// `None` if nothing would change or the item cannot go there: into itself, or deeper than it is and past [`MAX_SUBMENU_DEPTH`].
    pub fn place_to_drop(&self, onto: Option<&[usize]>, height: f32) -> Option<Vec<usize>> {
        let item = self.selected_item()?;
        let from = self.selected.as_deref()?;
        let place = match onto {
            None => vec![self.items.len()],
            Some(onto) => {
                let (&at, parent) = onto.split_last()?;
                let beside = |at| [parent, &[at]].concat();
                let inside = |at| [onto, &[at]].concat();
                match item_at(&self.items, onto)? {
                    MenuItem::Submenu { .. } if height < 0.25 => beside(at),
                    MenuItem::Submenu { items, .. } if height < 0.75 => inside(items.len()),
                    // (right below the row of a submenu with items is the start of those)
                    MenuItem::Submenu { items, .. } if !items.is_empty() => inside(0),
                    MenuItem::Submenu { .. } => beside(at + 1),
                    _ => beside(if height < 0.5 { at } else { at + 1 }),
                }
            }
        };
        let deeper = place.len() > from.len();
        if deeper && (place.starts_with(from) || !fits(place.len() - 1, submenu_levels(item))) {
            return None;
        }
        (after_taking(from, &place) != from).then_some(place)
    }

    /// Moves the selected item, with all that is in it, to a place from [`Draft::place_to_drop`], and keeps it selected.
    pub fn drop_selected(&mut self, place: &[usize]) {
        if self.selected_item().is_none() {
            return;
        }
        let Some(from) = self.selected.as_deref() else { return };
        self.relocate(after_taking(from, place));
    }

    /// Whether `item` can be added: a submenu cannot where it, or one in it, would be too deep.
    pub fn can_add(&self, item: &MenuItem) -> bool {
        self.place_to_add(item).is_some()
    }

    /// Adds `item` right after the selected one, or at the end of the outermost list if none is selected, and selects it. Does
    /// nothing if it cannot be added.
    pub fn add(&mut self, item: MenuItem) {
        let Some(place) = self.place_to_add(&item) else { return };
        insert(&mut self.items, &place, item);
        self.selected = Some(place);
    }

    /// Removes the selected item with all that is in it. Selects the next item in its list, the one before it if there is no next
    /// one, or the submenu it was in if that is now empty.
    pub fn remove_selected(&mut self) {
        if self.selected_item().is_none() {
            return;
        }
        let Some(mut place) = self.selected.take() else { return };
        take(&mut self.items, &place);
        let Some(at) = place.pop() else { return };
        let left = list(&self.items, &place).map_or(0, <[MenuItem]>::len);
        if left > 0 {
            place.push(at.min(left - 1));
        }
        self.selected = (!place.is_empty()).then_some(place);
    }

    /// How many items are in the selected submenu, those in its submenus included. 0 for any other item and for none.
    pub fn inside_selected(&self) -> usize {
        match self.selected_item() {
            Some(MenuItem::Submenu { items, .. }) => count(items),
            _ => 0,
        }
    }

    /// Takes the selected item out and puts it where it then is at `to`, still selected.
    fn relocate(&mut self, to: Vec<usize>) {
        let Some(from) = self.selected.take() else { return };
        let item = take(&mut self.items, &from);
        insert(&mut self.items, &to, item);
        self.selected = Some(to);
    }

    /// Where [`Draft::add`] puts `item`, or `None` if it cannot be added.
    fn place_to_add(&self, item: &MenuItem) -> Option<Vec<usize>> {
        let place = match self.selected.as_deref().filter(|place| item_at(&self.items, place).is_some()) {
            Some(selected) => {
                let (&at, parent) = selected.split_last()?;
                [parent, &[at + 1]].concat()
            }
            None => vec![self.items.len()],
        };
        fits(place.len() - 1, submenu_levels(item)).then_some(place)
    }

    /// The place the selected item has after a move that way, or `None` if it cannot move that way.
    fn destination(&self, direction: Direction) -> Option<Vec<usize>> {
        let (&at, parent) = self.selected.as_deref()?.split_last()?;
        let siblings = list(&self.items, parent)?;
        let item = siblings.get(at)?;
        let beside = |at| [parent, &[at]].concat();
        match direction {
            Direction::Up => Some(beside(at.checked_sub(1)?)),
            Direction::Down => (at + 1 < siblings.len()).then(|| beside(at + 1)),
            Direction::In => {
                let place = self.place_inside_above()?;
                fits(place.len() - 1, submenu_levels(item)).then_some(place)
            }
            Direction::Out => {
                let (&submenu, outer) = parent.split_last()?;
                Some([outer, &[submenu + 1]].concat())
            }
        }
    }

    /// The end of the submenu right above the selected item, however deep that is.
    fn place_inside_above(&self) -> Option<Vec<usize>> {
        self.selected_item()?;
        let (&at, parent) = self.selected.as_deref()?.split_last()?;
        let above = at.checked_sub(1)?;
        let MenuItem::Submenu { items, .. } = list(&self.items, parent)?.get(above)? else { return None };
        Some([parent, &[above, items.len()]].concat())
    }
}

/// The entries of the menu that can be added, each with the name it starts with.
pub fn new_items() -> [MenuItem; 5] {
    [
        MenuItem::Folder { name: "新しいフォルダー".into(), path: String::new() },
        MenuItem::Submenu { name: "新しいサブメニュー".into(), items: Vec::new() },
        MenuItem::Command { name: "新しいコマンド".into(), program: String::new(), args: String::new(), working_dir: String::new() },
        MenuItem::Separator,
        MenuItem::Settings { name: "設定".into() },
    ]
}

/// What the list shows an item as.
pub fn title(item: &MenuItem) -> &str {
    match item {
        MenuItem::Folder { name, .. } | MenuItem::Submenu { name, .. } | MenuItem::Command { name, .. } | MenuItem::Settings { name } => {
            if name.is_empty() {
                "（名前なし）"
            } else {
                name
            }
        }
        MenuItem::Separator => "──────────",
    }
}

pub fn kind_label(item: &MenuItem) -> &'static str {
    match item {
        MenuItem::Folder { .. } => "フォルダー",
        MenuItem::Submenu { .. } => "サブメニュー",
        MenuItem::Command { .. } => "コマンド",
        MenuItem::Separator => "区切り",
        MenuItem::Settings { .. } => "設定",
    }
}

/// Whether an item with `levels` of submenus may go into a list that is `depth` submenus deep. One without submenus adds no
/// level, so it may go into one that was nested deeper by hand.
fn fits(depth: usize, levels: usize) -> bool {
    levels == 0 || depth + levels <= MAX_SUBMENU_DEPTH
}

fn item_at<'a>(items: &'a [MenuItem], place: &[usize]) -> Option<&'a MenuItem> {
    let (&at, parent) = place.split_last()?;
    list(items, parent)?.get(at)
}

/// How many items there are, those in the submenus included.
fn count(items: &[MenuItem]) -> usize {
    items
        .iter()
        .map(|item| match item {
            MenuItem::Submenu { items, .. } => 1 + count(items),
            _ => 1,
        })
        .sum()
}

/// The items of the submenu at `place`, the outermost list for an empty one.
fn list<'a>(items: &'a [MenuItem], place: &[usize]) -> Option<&'a [MenuItem]> {
    place.iter().try_fold(items, |list, &at| match list.get(at)? {
        MenuItem::Submenu { items, .. } => Some(items.as_slice()),
        _ => None,
    })
}

/// [`list`] for changing it.
fn list_mut<'a>(items: &'a mut Vec<MenuItem>, place: &[usize]) -> Option<&'a mut Vec<MenuItem>> {
    place.iter().try_fold(items, |list, &at| match list.get_mut(at)? {
        MenuItem::Submenu { items, .. } => Some(items),
        _ => None,
    })
}

/// What `place` is once the item at `from` has been taken out, which moves up those after it in its list.
fn after_taking(from: &[usize], place: &[usize]) -> Vec<usize> {
    let mut after = place.to_vec();
    if let Some((&at, parent)) = from.split_last()
        && place.starts_with(parent)
        && let Some(number) = after.get_mut(parent.len())
        && *number > at
    {
        *number -= 1;
    }
    after
}

/// Takes the item at `place` out of its list. There has to be one.
fn take(items: &mut Vec<MenuItem>, place: &[usize]) -> MenuItem {
    let (&at, parent) = place.split_last().expect("the place of an item is not empty");
    list_mut(items, parent).expect("the place leads through submenus").remove(at)
}

/// Puts `item` where it then is at `place`. The list it goes into has to exist.
fn insert(items: &mut Vec<MenuItem>, place: &[usize], item: MenuItem) {
    let (&at, parent) = place.split_last().expect("the place of an item is not empty");
    list_mut(items, parent).expect("the place leads through submenus").insert(at, item);
}

/// How many levels of submenus `item` is: 0 if it is not a submenu, else 1 and those of the deepest one in it.
fn submenu_levels(item: &MenuItem) -> usize {
    match item {
        MenuItem::Submenu { items, .. } => 1 + items.iter().map(submenu_levels).max().unwrap_or(0),
        _ => 0,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Reads a draft from names with spaces between them. A name with parentheses is a submenu of what is in them, any other a
    /// folder, and `*` stands before the selected one.
    fn draft(text: &str) -> Draft {
        let mut selected = None;
        let items = read(&mut &*text, &[], &mut selected);
        Draft { items, selected }
    }

    /// Reads the items up to the end of the submenu at `parent`, and takes them off `rest`.
    fn read(rest: &mut &str, parent: &[usize], selected: &mut Option<Vec<usize>>) -> Vec<MenuItem> {
        let mut items = Vec::new();
        loop {
            *rest = rest.trim_start();
            if rest.is_empty() {
                return items;
            }
            if let Some(after) = rest.strip_prefix(')') {
                *rest = after;
                return items;
            }
            let place = [parent, &[items.len()]].concat();
            if let Some(after) = rest.strip_prefix('*') {
                *rest = after;
                *selected = Some(place.clone());
            }
            let (name, after) = rest.split_at(rest.find([' ', '(', ')']).unwrap_or(rest.len()));
            *rest = after;
            items.push(if let Some(inside) = after.strip_prefix('(') {
                *rest = inside;
                MenuItem::Submenu { name: name.into(), items: read(rest, &place, selected) }
            } else {
                MenuItem::Folder { name: name.into(), path: String::new() }
            });
        }
    }

    /// Writes items the way [`draft`] reads them.
    fn text(items: &[MenuItem], selected: Option<&[usize]>) -> String {
        let written: Vec<String> = items
            .iter()
            .enumerate()
            .map(|(i, item)| {
                let inside = selected.and_then(|place| place.strip_prefix(&[i]));
                let mark = if inside.is_some_and(<[usize]>::is_empty) { "*" } else { "" };
                match item {
                    MenuItem::Folder { name, .. } => format!("{mark}{name}"),
                    MenuItem::Submenu { name, items } => format!("{mark}{name}({})", text(items, inside)),
                    other => unreachable!("{other:?}"),
                }
            })
            .collect();
        written.join(" ")
    }

    /// Whether the selected item can move, and the draft after the move.
    fn moved(before: &str, direction: Direction) -> (bool, String) {
        let mut draft = draft(before);
        let can_move = try_to_move(&mut draft, direction);
        (can_move, text(&draft.items, draft.selected.as_deref()))
    }

    /// Moves the selected item; tells whether it could move.
    fn try_to_move(draft: &mut Draft, direction: Direction) -> bool {
        let can_move = draft.can_move(direction);
        draft.move_selected(direction);
        can_move
    }

    /// Where the selected item goes if dropped on the row with the name `onto`, or below all rows for `None`.
    fn place_to_drop(before: &str, onto: Option<&str>, height: f32) -> Option<Vec<usize>> {
        let draft = draft(before);
        let onto = onto.map(|name| draft.rows().into_iter().find(|(_, item)| title(item) == name).unwrap().0);
        draft.place_to_drop(onto.as_deref(), height)
    }

    /// Whether `item`, a single one, can be added, and the draft after adding it.
    fn added(before: &str, item: &str) -> (bool, String) {
        let mut before = draft(before);
        let [item] = draft(item).items.try_into().unwrap();
        let can_add = before.can_add(&item);
        before.add(item);
        (can_add, text(&before.items, before.selected.as_deref()))
    }

    /// `text` inside that many submenus, one in the other.
    fn within(levels: usize, text: &str) -> String {
        format!("{}{text}{}", "m(".repeat(levels), ")".repeat(levels))
    }

    #[test]
    fn the_selected_item_moves_where_the_direction_leads_and_stays_selected() {
        for (case, direction, before, after) in [
            ("up past a submenu", Direction::Up, "a s(b) *c", "a *c s(b)"),
            ("down past a submenu", Direction::Down, "*a s(b) c", "s(b) *a c"),
            ("up in a submenu", Direction::Up, "a s(b *c) d", "a s(*c b) d"),
            ("down in a submenu", Direction::Down, "a s(*b c) d", "a s(c *b) d"),
            ("into the submenu right above", Direction::In, "s(a b) *c d", "s(a b *c) d"),
            ("out of a submenu", Direction::Out, "a s(b *c d) e", "a s(b d) *c e"),
            ("a submenu with all that is in it", Direction::Up, "a *s(b t(c))", "*s(b t(c)) a"),
            ("an item into a submenu of the 8th level", Direction::In, &within(7, "s() *a"), &within(7, "s(*a)")),
            ("an item into a submenu below the 8th level", Direction::In, &within(8, "s() *a"), &within(8, "s(*a)")),
            ("a submenu that then reaches the 8th level", Direction::In, &within(5, "s() *t(u(a))"), &within(5, "s(*t(u(a)))")),
            ("up below the 8th level", Direction::Up, &within(8, "a *s(t())"), &within(8, "*s(t()) a")),
            ("down below the 8th level", Direction::Down, &within(8, "*s(t()) a"), &within(8, "a *s(t())")),
            ("out from below the 8th level", Direction::Out, &within(7, "s(a *t(u()) b)"), &within(7, "s(a b) *t(u())")),
        ] {
            assert_eq!(moved(before, direction), (true, after.into()), "{case}");
        }
    }

    #[test]
    fn nothing_changes_where_the_direction_leads_nowhere() {
        for (case, direction, before) in [
            ("up from the top", Direction::Up, "*a b"),
            ("down from the bottom", Direction::Down, "a *b"),
            ("up from the top of a submenu", Direction::Up, "a s(*b c)"),
            ("down from the bottom of a submenu", Direction::Down, "s(a *b) c"),
            ("in with nothing above", Direction::In, "s(*a)"),
            ("in with another item between it and a submenu", Direction::In, "s() a *b"),
            ("out of the outermost list", Direction::Out, "a *b"),
            ("a submenu that would be on the 9th level", Direction::In, &within(7, "s() *t()")),
            ("a submenu that would reach the 9th level", Direction::In, &within(5, "s() *t(u(v()) w())")),
            ("up with nothing selected", Direction::Up, "s(a) b"),
            ("down with nothing selected", Direction::Down, "s(a) b"),
            ("in with nothing selected", Direction::In, "s(a) b"),
            ("out with nothing selected", Direction::Out, "s(a) b"),
        ] {
            assert_eq!(moved(before, direction), (false, before.into()), "{case}");
        }
    }

    #[test]
    fn an_item_is_too_deep_to_move_in_only_if_the_submenu_right_above_would_take_it_but_for_the_depth() {
        for (case, before, expected) in [
            ("a submenu that would be on the 9th level", &within(7, "s() *t()"), true),
            ("a submenu that would be on the 8th level", &within(6, "s() *t()"), false),
            ("a submenu with no submenu right above", &within(7, "a *t()"), false),
            ("nothing selected", &within(7, "s() t()"), false),
        ] {
            assert_eq!(draft(before).is_too_deep_to_move_in(), expected, "{case}");
        }
    }

    #[test]
    fn the_part_of_the_row_under_the_pointer_decides_where_the_selected_item_is_dropped() {
        for (case, before, onto, height, expected) in [
            ("the end of the upper half of an item", "a b *c", Some("b"), 0.499, vec![1]),
            ("the start of the lower half of an item", "a b c *d", Some("b"), 0.5, vec![2]),
            ("the lower half of the last item in a submenu", "a s(b) *c", Some("b"), 0.5, vec![1, 1]),
            ("the end of the top quarter of a submenu", "a s(b c) *d", Some("s"), 0.249, vec![1]),
            ("the start of the middle of a submenu", "a s(b c) *d", Some("s"), 0.25, vec![1, 2]),
            ("the end of the middle of a submenu", "a s(b c) *d", Some("s"), 0.749, vec![1, 2]),
            ("the start of the bottom quarter of a submenu", "a s(b c) *d", Some("s"), 0.75, vec![1, 0]),
            ("the bottom quarter of an empty submenu", "s() a *b", Some("s"), 0.75, vec![1]),
            ("the middle of the submenu it is in", "s(a *b c)", Some("s"), 0.5, vec![0, 3]),
            ("below all rows", "s(a *b)", None, 0.0, vec![1]),
            ("a submenu that then is on the 8th level", &within(6, "s() *t()"), Some("s"), 0.5, vec![0; 8]),
            ("a submenu below the 8th level that gets no deeper", &within(8, "a *s()"), Some("a"), 0.0, vec![0; 9]),
        ] {
            assert_eq!(place_to_drop(before, onto, height), Some(expected), "{case}");
        }
    }

    #[test]
    fn there_is_no_place_to_drop_where_the_selected_item_cannot_go_or_nothing_would_change() {
        for (case, before, onto, height) in [
            ("nothing selected", "a b", Some("a"), 0.0),
            ("an item in the dragged submenu", "*s(a b) c", Some("b"), 0.0),
            ("the middle of the dragged submenu", "*s(a) b", Some("s"), 0.5),
            ("the bottom quarter of the dragged submenu", "*s(a) b", Some("s"), 0.75),
            ("right before itself", "a *b c", Some("a"), 0.5),
            ("right after itself", "a *b c", Some("c"), 0.0),
            ("the end of the list it is the last of", "a *b", None, 0.0),
            ("into a submenu where it would be on the 9th level", &within(7, "s() *t()"), Some("s"), 0.5),
            ("beside an item where it would be on the 9th level", &within(7, "s(a) *t()"), Some("a"), 0.0),
        ] {
            assert_eq!(place_to_drop(before, onto, height), None, "{case}");
        }
    }

    #[test]
    fn the_dropped_item_is_at_the_place_it_was_dropped_on_and_stays_selected() {
        for (case, before, place, after) in [
            ("further up in its list", "a b *c", vec![0], "*c a b"),
            ("further down in its list", "*a b c", vec![2], "b *a c"),
            ("into a submenu above", "s(a) *b", vec![0, 1], "s(a *b)"),
            ("into a submenu further down in its list", "*a s(b)", vec![1, 1], "s(b *a)"),
            ("from a submenu into one further down in it", "s(*a t(b)) c", vec![0, 1, 1], "s(t(b *a)) c"),
            ("into a submenu further down in another list", "s(*a b) t(c)", vec![1, 1], "s(b) t(c *a)"),
            ("out of a submenu", "s(*a b) c", vec![1], "s(b) *a c"),
            ("a submenu with all that is in it", "a *s(b t(c))", vec![0], "*s(b t(c)) a"),
        ] {
            let mut draft = draft(before);

            draft.drop_selected(&place);

            assert_eq!(text(&draft.items, draft.selected.as_deref()), after, "{case}");
        }
    }

    #[test]
    fn an_added_item_follows_the_selected_one_and_is_selected() {
        for (case, before, item, after) in [
            ("after an item in a submenu", "s(*a b) c", "n", "s(a *n b) c"),
            ("after a submenu and not in it", "*s(a) b", "n", "s(a) *n b"),
            ("with nothing selected", "a s(b)", "n", "a s(b) *n"),
            ("a submenu on the 8th level", &within(7, "*a"), "n()", &within(7, "a *n()")),
            ("an item in a submenu below the 8th level", &within(9, "*a"), "n", &within(9, "a *n")),
        ] {
            assert_eq!(added(before, item), (true, after.into()), "{case}");
        }
    }

    #[test]
    fn a_submenu_is_not_added_where_it_would_be_too_deep() {
        for (case, before, item) in
            [("on the 9th level", &within(8, "*a"), "n()"), ("with one in it that would be on the 9th level", &within(7, "*a"), "n(t())")]
        {
            assert_eq!(added(before, item), (false, before.clone()), "{case}");
        }
    }

    #[test]
    fn removing_the_selected_item_selects_the_nearest_one_left() {
        for (case, before, after) in [
            ("one with a next one", "s(a *b c) d", "s(a *c) d"),
            ("the last one of its list", "s(a *b) c", "s(*a) c"),
            ("the only one in a submenu", "a s(*b) c", "a *s() c"),
            ("the only one of all", "*a", ""),
            ("a submenu with all that is in it", "*s(a t(b)) c", "*c"),
            ("nothing selected", "s(a) b", "s(a) b"),
        ] {
            let mut draft = draft(before);

            draft.remove_selected();

            assert_eq!(text(&draft.items, draft.selected.as_deref()), after, "{case}");
        }
    }

    #[test]
    fn the_items_in_the_selected_submenu_are_counted_through_all_levels() {
        for (case, before, expected) in [
            ("a submenu", "s(a *t(b u(c)) d) e", 3),
            ("an empty submenu", "s(a *t() d) e", 0),
            ("an item that is no submenu", "s(a) *b", 0),
            ("nothing selected", "s(a) b", 0),
        ] {
            assert_eq!(draft(before).inside_selected(), expected, "{case}");
        }
    }

    #[test]
    fn a_selection_that_leads_to_no_item_counts_as_none() {
        /// Does something with the selected item; tells whether there was anything to do.
        type Operation = fn(&mut Draft) -> bool;
        let add: Operation = |draft| {
            let item = MenuItem::Folder { name: "n".into(), path: String::new() };
            let can_add = draft.can_add(&item);
            draft.add(item);
            can_add
        };
        let remove: Operation = |draft| {
            let can_remove = draft.selected_item().is_some();
            draft.remove_selected();
            can_remove
        };
        let drop: Operation = |draft| {
            let can_drop = draft.place_to_drop(None, 0.0).is_some();
            draft.drop_selected(&[0]);
            can_drop
        };
        let operations: [(&str, Operation, bool, &str); 9] = [
            ("move up", |draft| try_to_move(draft, Direction::Up), false, "s(t()) b"),
            ("move down", |draft| try_to_move(draft, Direction::Down), false, "s(t()) b"),
            ("move in", |draft| try_to_move(draft, Direction::In), false, "s(t()) b"),
            ("move out", |draft| try_to_move(draft, Direction::Out), false, "s(t()) b"),
            ("too deep to move in", |draft| draft.is_too_deep_to_move_in(), false, "s(t()) b"),
            ("drop", drop, false, "s(t()) b"),
            ("add", add, true, "s(t()) b *n"),
            ("remove", remove, false, "s(t()) b"),
            ("count what is in it", |draft| draft.inside_selected() > 0, false, "s(t()) b"),
        ];
        for (case, operation, expected, after) in operations {
            let mut draft = Draft { selected: Some(vec![0, 1]), ..draft("s(t()) b") };

            let done = operation(&mut draft);

            assert_eq!((done, text(&draft.items, draft.selected.as_deref())), (expected, after.into()), "{case}");
        }
    }

    /// A menu that is on, with the items [`draft`] reads.
    fn menu(text: &str) -> DesktopMenu {
        DesktopMenu { enabled: true, items: Some(draft(text).items) }
    }

    #[test]
    fn the_rows_are_all_items_with_their_places_and_those_in_a_submenu_right_after_it() {
        let draft = draft("a s(b t(c) d) e");

        let rows: Vec<_> = draft.rows().into_iter().map(|(place, item)| (place, text(std::slice::from_ref(item), None))).collect();

        let expected = [
            (vec![0], "a"),
            (vec![1], "s(b t(c) d)"),
            (vec![1, 0], "b"),
            (vec![1, 1], "t(c)"),
            (vec![1, 1, 0], "c"),
            (vec![1, 2], "d"),
            (vec![2], "e"),
        ];
        assert_eq!(rows, expected.map(|(place, item)| (place, item.to_owned())));
    }

    #[test]
    fn a_draft_nobody_has_edited_is_unchanged() {
        for (case, menu) in [("never listed", DesktopMenu::default()), ("listed", menu("s(a) b"))] {
            assert!(!Draft::of(&menu).is_changed(&menu), "{case}");
        }
    }

    #[test]
    fn an_edit_of_the_content_or_the_order_is_a_change() {
        let rename: fn(&mut Draft) = |draft| match draft.selected_item_mut() {
            Some(MenuItem::Folder { name, .. }) => *name = "c".into(),
            other => unreachable!("{other:?}"),
        };
        let reorder: fn(&mut Draft) = |draft| draft.move_selected(Direction::Up);
        for (case, edit, after) in [("content", rename, "s(a c)"), ("order", reorder, "s(b a)")] {
            let menu = menu("s(a b)");
            let mut draft = Draft { selected: Some(vec![0, 1]), ..Draft::of(&menu) };

            edit(&mut draft);

            assert_eq!((draft.is_changed(&menu), text(&draft.items, None)), (true, after.into()), "{case}");
        }
    }

    #[test]
    fn applied_items_are_saved_and_no_longer_a_change() {
        let mut config = Config { desktop_menu: menu("a b"), ..Default::default() };
        let draft = draft("b s(a)");
        let mut saved = None;

        let result = draft.apply(&mut config, |config| {
            saved = Some(config.clone());
            Ok(())
        });

        let expected = Config { desktop_menu: menu("b s(a)"), ..Default::default() };
        assert_eq!((result, &config, saved.as_ref()), (Ok(()), &expected, Some(&expected)));
        assert!(!draft.is_changed(&config.desktop_menu));
    }

    #[test]
    fn items_that_could_not_be_saved_are_not_applied_and_stay_a_change() {
        for (case, desktop_menu) in [("never listed", DesktopMenu::default()), ("listed", menu("a b"))] {
            let before = Config { desktop_menu, ..Default::default() };
            let mut config = before.clone();
            let draft = draft("b a");

            let result = draft.apply(&mut config, |_| Err("disk full".into()));

            assert_eq!((result, &config), (Err("disk full".into()), &before), "{case}");
            assert!(draft.is_changed(&config.desktop_menu), "{case}");
        }
    }

    #[test]
    fn reverting_brings_back_the_applied_items_and_keeps_a_selection_that_still_leads_to_one() {
        for (case, before, after) in [("still an item there", "b s(c *d) e", "a s(b *c)"), ("no item there", "b s(c d *e)", "a s(b c)")] {
            let menu = menu("a s(b c)");
            let mut draft = draft(before);

            draft.revert(&menu);

            assert_eq!(draft, self::draft(after), "{case}");
            assert!(!draft.is_changed(&menu), "{case}");
        }
    }

    #[test]
    fn turning_the_menu_on_for_the_first_time_brings_the_default_items_into_the_draft() {
        let mut menu = DesktopMenu::default();
        let mut draft = Draft::of(&menu);
        let mut turned_on = DesktopMenu::default();
        turned_on.enable();

        draft.turn(&mut menu, true);

        assert_eq!(menu, turned_on);
        assert_eq!(Some(&draft.items), turned_on.items.as_ref());
        assert!(!draft.is_changed(&menu));
    }

    #[test]
    fn turning_a_menu_with_a_list_on_or_off_keeps_the_unapplied_draft() {
        for on in [true, false] {
            let mut menu = DesktopMenu { enabled: !on, ..menu("a b") };
            let mut draft = draft("b s(*a)");

            draft.turn(&mut menu, on);

            assert_eq!(menu, DesktopMenu { enabled: on, ..self::menu("a b") }, "on: {on}");
            assert_eq!(text(&draft.items, draft.selected.as_deref()), "b s(*a)", "on: {on}");
        }
    }

    #[test]
    fn submenus_as_deep_as_they_can_be_made_are_loaded_once_saved() {
        let path = std::env::temp_dir().join(format!("kamoi-test-{}-menu-depth.toml", std::process::id()));
        let config = Config { desktop_menu: menu(&within(MAX_SUBMENU_DEPTH, "a")), ..Default::default() };

        config.save(&path).unwrap();

        assert_eq!(Config::load(&path), Ok(config));
    }
}
