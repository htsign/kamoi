//! What starting an item of the desktop menu takes.

use crate::config::{MenuItem, unquoted};

/// What the shell is asked to start.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Launch {
    /// A file, folder, URL, name the shell can find, `shell:` name or `::{CLSID}`.
    pub file: String,
    /// All of them in one line; empty for none.
    pub args: String,
    /// The folder to start in; `None` to leave it unsaid.
    pub dir: Option<String>,
}

/// What opening a folder item or running a command item starts; `None` for the other items. The location, the program and the
/// working folder lose the quotes around them, and `expand` then replaces their environment variables (`%NAME%`); the arguments
/// stay as written. A command without a working folder starts in that of its program, if the program is given as a path from a
/// drive or a share.
pub fn of(item: &MenuItem, expand: impl Fn(&str) -> String) -> Option<Launch> {
    let expand = |text: &str| expand(unquoted(text));
    match item {
        MenuItem::Folder { path, .. } => Some(Launch { file: expand(path), args: String::new(), dir: None }),
        MenuItem::Command { program, args, working_dir, .. } => {
            let file = expand(program);
            let dir = if unquoted(working_dir).is_empty() { folder_of(&file) } else { Some(expand(working_dir)) };
            Some(Launch { file, args: args.clone(), dir })
        }
        _ => None,
    }
}

/// Why there is nothing to start: the location or the program of the item is not set.
pub fn unset(item: &MenuItem, launch: &Launch) -> Option<&'static str> {
    launch.file.is_empty().then_some(match item {
        MenuItem::Folder { .. } => "場所が設定されていません。",
        _ => "実行するファイルが設定されていません。",
    })
}

fn on_drive(path: &str) -> bool {
    matches!(path.as_bytes(), [letter, b':', b'\\' | b'/', ..] if letter.is_ascii_alphabetic())
}

/// The folder that a path from a drive or a share is in; `None` for other text. By hand, as `std::path` follows the system it is built
/// for, and the tests run on others.
fn folder_of(path: &str) -> Option<String> {
    let slash = ['\\', '/'];
    let unc = path.starts_with(r"\\") || path.starts_with("//");
    if !on_drive(path) && !unc {
        return None;
    }
    let at = path.rfind(slash)?;
    // (`C:` alone is the current folder of the drive, not its root)
    let end = if path[..at].ends_with(':') { at + 1 } else { at };
    Some(path[..end].into())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Knows one variable, `%ROOT%`.
    fn expand(text: &str) -> String {
        text.replace("%ROOT%", r"C:\root")
    }

    fn folder(path: &str) -> MenuItem {
        MenuItem::Folder { name: "f".into(), path: path.into() }
    }

    fn command(program: &str, args: &str, working_dir: &str) -> MenuItem {
        MenuItem::Command { name: "c".into(), program: program.into(), args: args.into(), working_dir: working_dir.into() }
    }

    #[test]
    fn a_folder_opens_at_its_expanded_location_and_takes_nothing_else() {
        let launch = of(&folder(r"%ROOT%\f"), expand);

        assert_eq!(launch, Some(Launch { file: r"C:\root\f".into(), args: String::new(), dir: None }));
    }

    #[test]
    fn a_command_runs_with_all_but_its_arguments_expanded() {
        let item = command(r"%ROOT%\bin\a.exe", r#"/x "%ROOT%\b""#, r"%ROOT%\work");

        let launch = of(&item, expand);

        let expected = Launch { file: r"C:\root\bin\a.exe".into(), args: r#"/x "%ROOT%\b""#.into(), dir: Some(r"C:\root\work".into()) };
        assert_eq!(launch, Some(expected));
    }

    #[test]
    fn paths_lose_the_quotes_around_them_before_expansion_and_arguments_keep_theirs() {
        let expand = |text: &str| format!("<{text}>");

        let opened = of(&folder(r#""C:\a b""#), expand);
        let run = of(&command(r#""C:\a b\c.exe""#, r#""C:\d e""#, r#""C:\f g""#), expand);

        assert_eq!(opened, Some(Launch { file: r"<C:\a b>".into(), args: String::new(), dir: None }));
        assert_eq!(run, Some(Launch { file: r"<C:\a b\c.exe>".into(), args: r#""C:\d e""#.into(), dir: Some(r"<C:\f g>".into()) }));
    }

    #[test]
    fn a_command_without_a_working_folder_starts_in_that_of_its_program_only_if_the_program_is_a_path_from_a_drive_or_a_share() {
        for (case, program, working_dir, expected) in [
            ("on a drive, once expanded", r"%ROOT%\bin\a.exe", "", Some(r"C:\root\bin")),
            ("right under a drive", r"C:\a.exe", "", Some(r"C:\")),
            ("on a network share", r"\\server\share\bin\a.exe", "", Some(r"\\server\share\bin")),
            ("in quotes", r#""C:\a b\c.exe""#, "", Some(r"C:\a b")),
            ("nothing but quotes for a working folder", r"C:\bin\a.exe", r#""""#, Some(r"C:\bin")),
            ("relative path", r"bin\a.exe", "", None),
            ("URL", "https://example.com/a", "", None),
        ] {
            let launch = of(&command(program, "", working_dir), expand).unwrap();

            assert_eq!(launch.dir.as_deref(), expected, "{case}");
        }
    }

    #[test]
    fn an_item_that_is_neither_a_folder_nor_a_command_starts_nothing() {
        let item = MenuItem::Settings { name: "k".into() };

        assert_eq!(of(&item, expand), None);
    }

    #[test]
    fn only_an_item_without_a_location_or_a_program_is_told_which_it_lacks() {
        for (case, item, expected) in [
            ("folder without a location", folder(""), Some("場所が設定されていません。")),
            ("command without a program", command("", "/x", r"C:\work"), Some("実行するファイルが設定されていません。")),
            ("folder with a location", folder(r"C:\f"), None),
            ("command with nothing but a program", command("a.exe", "", ""), None),
        ] {
            let launch = of(&item, expand).unwrap();

            assert_eq!(unset(&item, &launch), expected, "{case}");
        }
    }
}
