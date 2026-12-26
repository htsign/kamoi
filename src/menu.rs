//! What the desktop menu holds, and the boundary to whatever draws it.

use std::cell::RefCell;
use std::rc::Rc;

use crate::config::MenuItem;

/// A place on the screen in physical pixels.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Point {
    pub x: i32,
    pub y: i32,
}

/// Reads where to open the menu from what follows its argument on the command line: `x` and `y`, and nothing else.
pub fn position(args: &[String]) -> Option<Point> {
    let [x, y] = args else { return None };
    Some(Point { x: x.parse().ok()?, y: y.parse().ok()? })
}

/// Tells an item of one [`Menu`] from the others.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ItemId(usize);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Folder,
    Submenu,
    Command,
    Separator,
    Settings,
    /// A line that only says something.
    Notice,
}

/// What choosing an item asks for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Action {
    Open,
    Run,
}

/// An item as a renderer sees it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Item {
    pub id: ItemId,
    pub kind: Kind,
    /// Not yet escaped for any toolkit; empty for a separator.
    pub name: String,
    /// `None` for an item that cannot itself be chosen.
    pub action: Option<Action>,
    /// Whether it has items of its own, to be asked for with [`Content::children`]. An item may both have an action and expand.
    pub expands: bool,
}

/// What a renderer returns: the item the user chose and what to do with it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Choice {
    pub item: ItemId,
    pub action: Action,
}

struct Node {
    item: Item,
    /// What a choice of the item is carried out with, in the form of an entry of the settings. `None` for an item that cannot be
    /// chosen and is no entry either.
    source: Option<MenuItem>,
    children: Vec<ItemId>,
}

/// The content of the menu: a tree that is handed out one level at a time.
#[derive(Default)]
pub struct Menu {
    nodes: Vec<Node>,
    top: Vec<ItemId>,
}

impl Menu {
    /// The menu of the items in the settings.
    pub fn new(items: &[MenuItem]) -> Self {
        let mut menu = Self::default();
        menu.top = menu.add(items);
        menu
    }

    /// The menu for when the settings cannot be read: it says so, and leads to the settings window.
    pub fn unreadable() -> Self {
        let mut menu = Self::default();
        let notice = menu.push(Kind::Notice, "設定ファイルを読めません", None, None, Vec::new());
        let settings = menu.add(&[MenuItem::Settings { name: "設定".into() }]);
        menu.top = std::iter::once(notice).chain(settings).collect();
        menu
    }

    /// The entry of the settings an item comes from, which says how to carry out a choice. `None` for an item with no entry.
    pub fn source(&self, id: ItemId) -> Option<&MenuItem> {
        self.nodes[id.0].source.as_ref()
    }

    fn add(&mut self, items: &[MenuItem]) -> Vec<ItemId> {
        let mut ids = Vec::with_capacity(items.len());
        for source in items {
            let (kind, name, action) = match source {
                MenuItem::Folder { name, .. } => (Kind::Folder, name.as_str(), Some(Action::Open)),
                MenuItem::Submenu { name, .. } => (Kind::Submenu, name.as_str(), None),
                MenuItem::Command { name, .. } => (Kind::Command, name.as_str(), Some(Action::Run)),
                MenuItem::Separator => (Kind::Separator, "", None),
                MenuItem::Settings { name } => (Kind::Settings, name.as_str(), Some(Action::Open)),
            };
            let children = match source {
                MenuItem::Submenu { items, .. } => self.add(items),
                _ => Vec::new(),
            };
            ids.push(self.push(kind, name, action, Some(source.clone()), children));
        }
        ids
    }

    fn push(&mut self, kind: Kind, name: &str, action: Option<Action>, source: Option<MenuItem>, children: Vec<ItemId>) -> ItemId {
        let id = ItemId(self.nodes.len());
        let item = Item { id, kind, name: name.into(), action, expands: kind == Kind::Submenu };
        self.nodes.push(Node { item, source, children });
        id
    }
}

/// The content as a renderer gets it: the items to show, and nothing of where they come from.
pub trait Content {
    /// The items inside `of`, or those of the menu itself for `None`, from the top down. To be called when they are about to be
    /// shown.
    fn children(&mut self, of: Option<ItemId>) -> Vec<Item>;
}

impl Content for Menu {
    fn children(&mut self, of: Option<ItemId>) -> Vec<Item> {
        let ids = match of {
            Some(id) => &self.nodes[id.0].children,
            None => &self.top,
        };
        ids.iter().map(|id| self.nodes[id.0].item.clone()).collect()
    }
}

/// Draws the menu and lets the user choose.
///
/// The Windows standard menu does it now. It may be replaced by drawing of our own, so the parts stay apart:
///
/// - The content ([`Menu`]) knows the kinds, names, identifiers and order of the items and what is inside each, and nothing about
///   how they are shown.
/// - A renderer takes the content (as [`Content`]) and a place, shows it and returns what was chosen. It knows nothing about the
///   settings file, how folders are looked into or how a choice is carried out, and no type of the toolkit it draws with (such as
///   `HMENU`) leaves it.
/// - Whoever carries out the choice knows nothing about how it was shown.
///
/// How an item that can both be opened and expanded offers the two is the renderer's business.
pub trait Renderer {
    /// Shows the menu at `at` and waits until it is closed. `None` if it was closed without a choice.
    fn show(&mut self, content: Rc<RefCell<dyn Content>>, at: Point) -> Result<Option<Choice>, String>;
}

#[cfg(test)]
mod tests {
    use super::*;

    fn folder(name: &str) -> MenuItem {
        MenuItem::Folder { name: name.into(), path: r"C:\f".into() }
    }

    fn submenu(name: &str, items: Vec<MenuItem>) -> MenuItem {
        MenuItem::Submenu { name: name.into(), items }
    }

    fn command(name: &str, program: &str) -> MenuItem {
        MenuItem::Command { name: name.into(), program: program.into(), args: String::new(), working_dir: String::new() }
    }

    fn names(items: &[Item]) -> Vec<&str> {
        items.iter().map(|item| item.name.as_str()).collect()
    }

    /// Chooses the item reached by these places, one for each level from the top.
    struct Chooser(Vec<usize>);

    impl Renderer for Chooser {
        fn show(&mut self, content: Rc<RefCell<dyn Content>>, _at: Point) -> Result<Option<Choice>, String> {
            let mut chosen: Option<Item> = None;
            for &place in &self.0 {
                chosen = Some(content.borrow_mut().children(chosen.map(|item| item.id)).swap_remove(place));
            }
            Ok(chosen.and_then(|item| Some(Choice { item: item.id, action: item.action? })))
        }
    }

    #[test]
    fn the_items_of_the_settings_keep_their_order_and_say_what_can_be_done_with_them() {
        let settings = MenuItem::Settings { name: "k".into() };
        let mut menu = Menu::new(&[command("c", "c.exe"), folder("f"), MenuItem::Separator, submenu("s", vec![]), settings]);

        let items = menu.children(None);

        let seen: Vec<_> = items.iter().map(|item| (item.kind, item.name.as_str(), item.action)).collect();
        assert_eq!(
            seen,
            [
                (Kind::Command, "c", Some(Action::Run)),
                (Kind::Folder, "f", Some(Action::Open)),
                (Kind::Separator, "", None),
                (Kind::Submenu, "s", None),
                (Kind::Settings, "k", Some(Action::Open)),
            ]
        );
        // (folders are meant to expand as well, so they are not held to staying shut)
        let expanding: Vec<_> = items.iter().filter(|item| item.expands && item.kind != Kind::Folder).map(|item| item.kind).collect();
        assert_eq!(expanding, [Kind::Submenu]);
    }

    #[test]
    fn unreadable_settings_leave_a_line_that_cannot_be_chosen_and_the_way_to_the_settings_window() {
        let mut menu = Menu::unreadable();

        let [notice, settings] = menu.children(None).try_into().unwrap();

        assert_eq!((notice.kind, notice.action, notice.expands), (Kind::Notice, None, false));
        assert_eq!(
            (settings.kind, settings.name.as_str(), settings.action, settings.expands),
            (Kind::Settings, "設定", Some(Action::Open), false)
        );
        assert_eq!(menu.source(settings.id), Some(&MenuItem::Settings { name: "設定".into() }));
    }

    #[test]
    fn each_submenu_holds_its_own_items_even_when_names_are_shared() {
        let inner = submenu("same", vec![folder("3"), folder("4")]);
        let mut menu = Menu::new(&[submenu("same", vec![folder("1"), inner, folder("2")]), submenu("same", vec![folder("5")])]);

        let top = menu.children(None);
        let first = menu.children(Some(top[0].id));
        let nested = menu.children(Some(first[1].id));
        let second = menu.children(Some(top[1].id));

        assert_eq!(names(&first), ["1", "same", "2"]);
        assert_eq!(names(&nested), ["3", "4"]);
        assert_eq!(names(&second), ["5"]);
    }

    #[test]
    fn a_choice_made_in_any_renderer_leads_back_to_its_entry_in_the_settings() {
        let items = [command("same", "outer.exe"), submenu("s", vec![folder("f"), command("same", "inner.exe")])];
        let menu = Rc::new(RefCell::new(Menu::new(&items)));

        let choice = Chooser(vec![1, 1]).show(menu.clone(), Point { x: 0, y: 0 }).unwrap().unwrap();

        assert_eq!(menu.borrow().source(choice.item), Some(&command("same", "inner.exe")));
    }

    #[test]
    fn a_position_is_two_whole_numbers_and_nothing_else() {
        for (case, args, expected) in [
            ("two numbers, one negative", &["-1920", "40"][..], Some(Point { x: -1920, y: 40 })),
            ("too few", &["1"], None),
            ("too many", &["1", "2", "3"], None),
            ("not a number", &["1", "a"], None),
        ] {
            let args: Vec<String> = args.iter().map(|&arg| arg.into()).collect();
            assert_eq!(position(&args), expected, "{case}");
        }
    }
}
