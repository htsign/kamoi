//! What the renderer with the Windows standard menu puts into each of its menus, and how it tells which line was chosen. Apart
//! from it, so that this can be tested on every system.

use crate::menu::{Choice, Item, Kind};

/// A line of a standard menu. The labels are written the way Windows reads them.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Entry {
    Separator,
    Choosable {
        label: String,
        choice: Choice,
    },
    /// Its lines are those of `of`.
    Submenu {
        label: String,
        of: Item,
    },
    /// Greyed out.
    Unavailable {
        label: String,
    },
}

/// The choices of the lines of one menu and its submenus, each under the command id of its line. Ids count from 1, as 0 means
/// that nothing was chosen.
#[derive(Default)]
pub struct Commands(Vec<Choice>);

impl Commands {
    /// Takes in the choice of a line and returns the id to give that line.
    pub fn add(&mut self, choice: Choice) -> usize {
        self.0.push(choice);
        self.0.len()
    }

    /// What was chosen, from the id the menu returned.
    pub fn choice(&self, id: i32) -> Option<Choice> {
        let at = usize::try_from(id).ok()?.checked_sub(1)?;
        self.0.get(at).copied()
    }
}

/// The lines of the menu that holds `items`: the submenu of `parent`, or the menu itself for `None`.
pub fn entries(parent: Option<&Item>, items: Vec<Item>) -> Vec<Entry> {
    let mut entries = Vec::with_capacity(items.len() + 1);
    // (a standard menu cannot choose an item that has a submenu, so the choice is put inside)
    if let Some(parent) = parent
        && let Some(action) = parent.action
    {
        entries.push(Entry::Choosable { label: "開く".into(), choice: Choice { item: parent.id, action } });
    }
    for item in items {
        entries.push(if item.kind == Kind::Separator {
            Entry::Separator
        } else if item.expands {
            Entry::Submenu { label: label(&item.name), of: item }
        } else if let Some(action) = item.action {
            Entry::Choosable { label: label(&item.name), choice: Choice { item: item.id, action } }
        } else {
            Entry::Unavailable { label: label(&item.name) }
        });
    }
    // (a menu without a line is a blank sliver that does not say why)
    if entries.is_empty() {
        entries.push(Entry::Unavailable { label: "（項目がありません）".into() });
    }
    entries
}

/// A name as a label that shows it as it is: in a menu `&` marks the next letter as an access key, and what follows a tab is set
/// apart as a shortcut.
fn label(name: &str) -> String {
    name.replace('\t', " ").replace('&', "&&")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::MenuItem;
    use crate::menu::{Action, Content, Menu};

    /// Two items that can be chosen, one that only expands, one that does both, a separator, and one that does nothing.
    struct Items {
        settings: Item,
        command: Item,
        submenu: Item,
        folder: Item,
        separator: Item,
        notice: Item,
    }

    /// The items, all but the separator under `name`.
    fn items(name: &str) -> Items {
        let sources = [
            MenuItem::Settings { name: name.into() },
            MenuItem::Command { name: name.into(), program: String::new(), args: String::new(), working_dir: String::new() },
            MenuItem::Submenu { name: name.into(), items: vec![] },
            MenuItem::Folder { name: name.into(), path: String::new() },
            MenuItem::Separator,
        ];
        let [settings, command, submenu, folder, separator] = Menu::new(&sources).children(None).try_into().unwrap();
        let notice = Item { kind: Kind::Notice, action: None, expands: false, ..settings.clone() };
        Items { settings, command, submenu, folder: Item { expands: true, ..folder }, separator, notice }
    }

    fn choosable(label: &str, item: &Item, action: Action) -> Entry {
        Entry::Choosable { label: label.into(), choice: Choice { item: item.id, action } }
    }

    #[test]
    fn a_submenu_of_an_item_that_can_be_opened_begins_with_opening_it() {
        let Items { folder, settings, .. } = items("a");

        let entries = entries(Some(&folder), vec![settings.clone()]);

        assert_eq!(entries, [choosable("開く", &folder, Action::Open), choosable("a", &settings, Action::Open)]);
    }

    #[test]
    fn a_submenu_of_an_item_that_cannot_be_chosen_holds_its_items_only() {
        let Items { submenu, settings, .. } = items("a");

        let entries = entries(Some(&submenu), vec![settings.clone()]);

        assert_eq!(entries, [choosable("a", &settings, Action::Open)]);
    }

    #[test]
    fn every_item_becomes_a_line_of_its_sort_in_the_same_order() {
        let Items { settings, command, submenu, folder, separator, notice } = items("a");

        let entries = entries(None, vec![notice, submenu.clone(), separator, folder.clone(), command.clone(), settings.clone()]);

        assert_eq!(
            entries,
            [
                Entry::Unavailable { label: "a".into() },
                Entry::Submenu { label: "a".into(), of: submenu },
                Entry::Separator,
                Entry::Submenu { label: "a".into(), of: folder },
                choosable("a", &command, Action::Run),
                choosable("a", &settings, Action::Open),
            ]
        );
    }

    #[test]
    fn an_empty_submenu_has_one_line_that_cannot_be_chosen() {
        let entries = entries(Some(&items("a").submenu), vec![]);

        assert!(matches!(entries[..], [Entry::Unavailable { .. }]), "{entries:?}");
    }

    #[test]
    fn an_empty_submenu_that_can_be_opened_has_the_line_for_opening_only() {
        let folder = items("a").folder;

        let entries = entries(Some(&folder), vec![]);

        assert_eq!(entries, [choosable("開く", &folder, Action::Open)]);
    }

    #[test]
    fn a_name_is_shown_as_it_is_but_for_tabs_which_become_spaces() {
        let Items { submenu, settings, .. } = items("R&D\t1");

        let entries = entries(None, vec![submenu.clone(), settings.clone()]);

        assert_eq!(entries, [Entry::Submenu { label: "R&&D 1".into(), of: submenu }, choosable("R&&D 1", &settings, Action::Open)]);
    }

    #[test]
    fn an_id_leads_to_the_choice_it_was_given_for_and_any_other_to_none() {
        let Items { settings, command, .. } = items("a");
        let first = Choice { item: settings.id, action: Action::Open };
        let second = Choice { item: command.id, action: Action::Run };
        let mut commands = Commands::default();

        let ids = [commands.add(first), commands.add(second)];

        assert_eq!(ids, [1, 2]);
        assert_eq!([0, 1, 2, 3].map(|id| commands.choice(id)), [None, Some(first), Some(second), None]);
    }
}
