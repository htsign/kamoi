//! The settings and the file they live in.

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

pub const FILE_NAME: &str = "kamoi.toml";

pub const DISTANCE: std::ops::RangeInclusive<i32> = 1..=100;
pub const DARKNESS: std::ops::RangeInclusive<u8> = 5..=95;
pub const FADE_MS: std::ops::RangeInclusive<u32> = 0..=1000;

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Config {
    pub snap: Snap,
    pub size_tip: SizeTip,
    pub dim: Dim,
    pub exclude: Vec<Exclusion>,
    pub desktop_menu: DesktopMenu,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Snap {
    pub enabled: bool,
    /// In physical pixels.
    pub distance: i32,
    /// While it is held, nothing snaps.
    pub suspend_key: SuspendKey,
    /// Whether the edge dragged in a resize snaps too.
    pub on_resize: bool,
}

impl Default for Snap {
    fn default() -> Self {
        Self { enabled: true, distance: 15, suspend_key: SuspendKey::Shift, on_resize: false }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum SuspendKey {
    Shift,
    Ctrl,
    Alt,
    Win,
    None,
}

impl SuspendKey {
    pub const ALL: [SuspendKey; 5] = [Self::Shift, Self::Ctrl, Self::Alt, Self::Win, Self::None];

    pub fn label(self) -> &'static str {
        match self {
            Self::Shift => "Shift",
            Self::Ctrl => "Ctrl",
            Self::Alt => "Alt",
            Self::Win => "Win",
            Self::None => "使わない",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct SizeTip {
    pub enabled: bool,
}

impl Default for SizeTip {
    fn default() -> Self {
        Self { enabled: true }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Dim {
    pub enabled: bool,
    /// Percent: 0 leaves the display as it is, 100 is black.
    pub darkness: u8,
    /// How long the change takes; 0 is at once.
    pub fade_ms: u32,
}

impl Default for Dim {
    fn default() -> Self {
        Self { enabled: true, darkness: 50, fade_ms: 200 }
    }
}

/// An application whose windows are neither snapped nor measured.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Exclusion {
    /// The program's path, in which `*` stands for any characters, folders included, and `?` for any one. Without a folder it is
    /// compared with the file name.
    pub path: String,
    /// Compare the file name only, for programs whose folder changes with each update.
    #[serde(default)]
    pub name_only: bool,
}

impl Exclusion {
    pub fn new(path: String) -> Self {
        let name_only = has_versioned_folder(&path);
        Self { path, name_only }
    }

    pub fn file_name(&self) -> &str {
        file_name(self.pattern())
    }

    fn pattern(&self) -> &str {
        unquoted(&self.path)
    }

    pub fn matches(&self, exe: &str) -> bool {
        let pattern = self.pattern();
        if self.name_only || !pattern.contains(['\\', '/']) {
            wildcard_match(file_name(pattern), file_name(exe))
        } else {
            wildcard_match(pattern, exe)
        }
    }
}

/// A path without what comes along when it is pasted: spaces, and the quotes of Explorer's "Copy as path".
pub fn unquoted(path: &str) -> &str {
    path.trim().trim_matches('"')
}

/// The menu opened by a double click on an empty place of the desktop.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct DesktopMenu {
    pub enabled: bool,
    /// `None` while there has never been a list. An empty one is the user's doing and stays empty.
    pub items: Option<Vec<MenuItem>>,
}

impl DesktopMenu {
    /// Turns the menu on, with the default items if there has never been a list.
    pub fn enable(&mut self) {
        self.enabled = true;
        self.items.get_or_insert_with(default_menu_items);
    }
}

/// An entry of the desktop menu, told apart in the file by its `type`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "lowercase")]
pub enum MenuItem {
    Folder {
        name: String,
        /// A path, a `shell:` name or `::{CLSID}`.
        path: String,
    },
    Submenu {
        name: String,
        #[serde(default)]
        items: Vec<MenuItem>,
    },
    Command {
        name: String,
        /// The file to run.
        program: String,
        /// All of them in one line, as they follow the program on a command line.
        #[serde(default)]
        args: String,
        /// Empty when none is set.
        #[serde(default)]
        working_dir: String,
    },
    Separator,
    /// Opens the settings window.
    Settings {
        name: String,
    },
}

fn default_menu_items() -> Vec<MenuItem> {
    let folder = |name: &str, path: &str| MenuItem::Folder { name: name.into(), path: path.into() };
    vec![
        folder("クイックアクセス", "::{679f85cb-0220-4080-b29b-5540cc05aab6}"),
        folder("PC", "::{20d04fe0-3aea-1069-a2d8-08002b30309d}"),
        folder("ドキュメント", "::{450d8fba-ad25-11d0-98a8-0800361b1103}"),
        MenuItem::Separator,
        MenuItem::Settings { name: "設定".into() },
    ]
}

/// Whether `text` fits a pattern with `*` (any characters, or none) and `?` (exactly one). As in Windows' file names, case does not
/// count and neither does the kind of slash. Neither wildcard can be part of a file name, so there is nothing to escape.
fn wildcard_match(pattern: &str, text: &str) -> bool {
    let chars = |s: &str| -> Vec<char> { s.to_lowercase().replace('/', "\\").chars().collect() };
    let (pattern, text) = (chars(pattern), chars(text));
    let (mut p, mut t) = (0, 0);
    // The last `*`, and how far into the text it reaches: where to go on when what follows it does not fit. Only the last one is
    // ever worth another try, so this takes at most pattern × text steps.
    let mut star: Option<(usize, usize)> = None;
    while t < text.len() {
        if pattern.get(p) == Some(&'*') {
            star = Some((p, t));
            p += 1;
        } else if pattern.get(p).is_some_and(|&c| c == '?' || c == text[t]) {
            p += 1;
            t += 1;
        } else if let Some((at, reach)) = star {
            star = Some((at, reach + 1));
            p = at + 1;
            t = reach + 1;
        } else {
            return false;
        }
    }
    pattern[p..].iter().all(|&c| c == '*')
}

pub fn file_name(path: &str) -> &str {
    path.rsplit(['\\', '/']).next().unwrap_or(path)
}

/// Whether a folder of the path carries a version such as `app-1.0.9180` or `Microsoft.WindowsCalculator_11.2502.2.0_x64__…`.
fn has_versioned_folder(path: &str) -> bool {
    let mut folders = path.split(['\\', '/']);
    folders.next_back();
    folders.any(|f| f.split(|c: char| !(c.is_ascii_digit() || c == '.')).any(|run| run.split('.').filter(|n| !n.is_empty()).count() >= 3))
}

impl Config {
    pub fn excludes(&self, exe: &str) -> bool {
        self.exclude.iter().any(|e| e.matches(exe))
    }

    /// Adds an application unless an entry covers it already. Tells whether it was added.
    pub fn add_exclusion(&mut self, path: String) -> bool {
        if self.excludes(&path) {
            return false;
        }
        self.exclude.push(Exclusion::new(path));
        true
    }

    /// Makes good what was written by hand: numbers out of range, and a menu turned on without a list.
    fn repaired(mut self) -> Self {
        self.snap.distance = self.snap.distance.clamp(*DISTANCE.start(), *DISTANCE.end());
        self.dim.darkness = self.dim.darkness.clamp(*DARKNESS.start(), *DARKNESS.end());
        self.dim.fade_ms = self.dim.fade_ms.clamp(*FADE_MS.start(), *FADE_MS.end());
        if self.desktop_menu.enabled {
            self.desktop_menu.enable();
        }
        self
    }

    /// Reads the file. A missing one gives the defaults; one that cannot be read is an error, so that it is not overwritten
    /// unseen.
    pub fn load(path: &Path) -> Result<Self, String> {
        match std::fs::read_to_string(path) {
            Ok(text) => toml::from_str::<Self>(&text).map(Self::repaired).map_err(|e| format!("{}: {e}", path.display())),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Self::default()),
            Err(e) => Err(format!("{}: {e}", path.display())),
        }
    }

    /// Writes beside the file and renames, so that a reader never sees half of it.
    pub fn save(&self, path: &Path) -> Result<(), String> {
        let text = toml::to_string_pretty(self).map_err(|e| e.to_string())?;
        let temp = path.with_extension("toml.tmp");
        std::fs::write(&temp, text).and_then(|()| std::fs::rename(&temp, path)).map_err(|e| format!("{}: {e}", path.display()))
    }
}

/// The settings file for a program in `exe_dir`: beside it, so that the two travel together.
///
/// rustyfiles keeps an add-on in `<id>\<version>\` next to `<id>\installed.json` and deletes the old version's folder on an
/// update; there the file goes one folder up.
pub fn path_for(exe_dir: &Path) -> PathBuf {
    match exe_dir.parent() {
        Some(parent) if parent.join("installed.json").is_file() => parent.join(FILE_NAME),
        _ => exe_dir.join(FILE_NAME),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_dir(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("kamoi-test-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn what_is_saved_is_loaded() {
        let path = temp_dir("roundtrip").join(FILE_NAME);
        let mut c = Config::default();
        c.snap.suspend_key = SuspendKey::Alt;
        c.dim.darkness = 70;
        c.add_exclusion(r"C:\Games\ゲーム.exe".into());
        let every_kind = vec![
            MenuItem::Submenu {
                name: "作業".into(),
                items: vec![
                    MenuItem::Submenu { name: "空".into(), items: vec![] },
                    MenuItem::Command {
                        name: "編集".into(),
                        program: r"C:\Tools\edit.exe".into(),
                        args: r#"--open "C:\a b.txt""#.into(),
                        working_dir: r"C:\Work".into(),
                    },
                ],
            },
            MenuItem::Folder { name: "R&D".into(), path: "shell:Downloads".into() },
            MenuItem::Separator,
            MenuItem::Settings { name: "設定".into() },
        ];
        for (case, desktop_menu) in [
            ("never listed", DesktopMenu { enabled: false, items: None }),
            ("emptied", DesktopMenu { enabled: true, items: Some(vec![]) }),
            ("every kind", DesktopMenu { enabled: true, items: Some(every_kind) }),
        ] {
            c.desktop_menu = desktop_menu;
            c.save(&path).unwrap();
            assert_eq!(Config::load(&path).unwrap(), c, "{case}");
        }
    }

    #[test]
    fn a_missing_file_or_key_takes_the_default_and_a_broken_file_is_an_error() {
        let path = temp_dir("partial").join(FILE_NAME);
        assert_eq!(Config::load(&path).unwrap(), Config::default());
        std::fs::write(&path, "[snap]\ndistance = 30\n").unwrap();
        let c = Config::load(&path).unwrap();
        assert_eq!((c.snap.distance, c.snap.enabled, c.dim), (30, true, Dim::default()));
        assert_eq!(c.desktop_menu, DesktopMenu { enabled: false, items: None });
        std::fs::write(&path, "[snap\n").unwrap();
        assert!(Config::load(&path).is_err());
    }

    #[test]
    fn numbers_out_of_range_are_brought_back() {
        let path = temp_dir("clamp").join(FILE_NAME);
        std::fs::write(&path, "[snap]\ndistance = -5\n[dim]\ndarkness = 100\nfade_ms = 99999\n").unwrap();
        let c = Config::load(&path).unwrap();
        assert_eq!((c.snap.distance, c.dim.darkness, c.dim.fade_ms), (1, 95, 1000));
    }

    #[test]
    fn a_menu_turned_on_for_the_first_time_gets_the_default_items() {
        let mut menu = DesktopMenu { enabled: false, items: None };

        menu.enable();

        let folder = |name: &str, path: &str| MenuItem::Folder { name: name.into(), path: path.into() };
        let items = vec![
            folder("クイックアクセス", "::{679f85cb-0220-4080-b29b-5540cc05aab6}"),
            folder("PC", "::{20d04fe0-3aea-1069-a2d8-08002b30309d}"),
            folder("ドキュメント", "::{450d8fba-ad25-11d0-98a8-0800361b1103}"),
            MenuItem::Separator,
            MenuItem::Settings { name: "設定".into() },
        ];
        assert_eq!(menu, DesktopMenu { enabled: true, items: Some(items) });
    }

    #[test]
    fn a_menu_the_user_has_emptied_stays_empty_when_turned_on() {
        let mut menu = DesktopMenu { enabled: false, items: Some(vec![]) };

        menu.enable();

        assert_eq!(menu, DesktopMenu { enabled: true, items: Some(vec![]) });
    }

    #[test]
    fn a_menu_turned_on_by_hand_without_a_list_gets_the_default_items() {
        let path = temp_dir("menu-by-hand").join(FILE_NAME);
        std::fs::write(&path, "[desktop_menu]\nenabled = true\n").unwrap();
        let mut turned_on = DesktopMenu::default();
        turned_on.enable();

        let c = Config::load(&path).unwrap();

        assert_eq!(c.desktop_menu, turned_on);
    }

    #[test]
    fn menu_items_written_by_hand_are_read_by_type_and_may_leave_out_what_is_optional() {
        let path = temp_dir("menu-items").join(FILE_NAME);
        let text = r#"
            [desktop_menu]
            items = [
                { type = "folder", name = "f", path = 'C:\f' },
                { type = "submenu", name = "s", items = [{ type = "separator" }] },
                { type = "submenu", name = "s2" },
                { type = "command", name = "c", program = "c.exe", args = "-a -b", working_dir = 'C:\w' },
                { type = "command", name = "c2", program = "c2.exe" },
                { type = "settings", name = "k" },
            ]
        "#;
        std::fs::write(&path, text).unwrap();

        let c = Config::load(&path).unwrap();

        let command = |name: &str, program: &str, args: &str, working_dir: &str| MenuItem::Command {
            name: name.into(),
            program: program.into(),
            args: args.into(),
            working_dir: working_dir.into(),
        };
        let items = vec![
            MenuItem::Folder { name: "f".into(), path: r"C:\f".into() },
            MenuItem::Submenu { name: "s".into(), items: vec![MenuItem::Separator] },
            MenuItem::Submenu { name: "s2".into(), items: vec![] },
            command("c", "c.exe", "-a -b", r"C:\w"),
            command("c2", "c2.exe", "", ""),
            MenuItem::Settings { name: "k".into() },
        ];
        assert_eq!(c.desktop_menu.items, Some(items));
    }

    #[test]
    fn exclusions_compare_without_case_by_path_or_by_name() {
        let by_path = Exclusion { path: r"C:\Apps\Foo.exe".into(), name_only: false };
        assert!(by_path.matches(r"c:\apps\FOO.EXE"));
        assert!(!by_path.matches(r"D:\Apps\Foo.exe"));
        let by_name = Exclusion { name_only: true, ..by_path };
        assert!(by_name.matches(r"D:\Other\foo.exe"));
        assert!(!by_name.matches(r"D:\Other\foo2.exe"));
    }

    #[test]
    fn wildcards() {
        for (pattern, text, fits) in [
            ("", "", true),
            ("", "a", false),
            ("*", "", true),
            ("*", "anything", true),
            ("?", "", false),
            ("?", "あ", true),
            ("a?c", "abc", true),
            ("a?c", "ac", false),
            ("a*c", "ac", true),
            ("a*c", "abcbc", true),
            ("a*c", "abcb", false),
            ("*ab*ab", "abxabab", true),
            ("*.exe", "FOO.EXE", true),
            ("abc**", "abc", true),
            ("abc", "abcd", false),
        ] {
            assert_eq!(wildcard_match(pattern, text), fits, "{pattern:?} on {text:?}");
        }
    }

    #[test]
    fn exclusions_take_wildcards() {
        let matches = |path: &str, name_only, exe: &str| Exclusion { path: path.into(), name_only }.matches(exe);
        // across folders
        assert!(matches(r"C:\Games\*", false, r"c:\games\Foo\bin\foo.exe"));
        assert!(!matches(r"C:\Games\*", false, r"C:\Games2\foo.exe"));
        assert!(matches(r"*\Discord\app-*\Discord.exe", false, r"C:\Users\a\AppData\Local\Discord\app-1.0.9180\Discord.exe"));
        assert!(matches("C:/Tools/tool?.exe", false, r"C:\Tools\tool7.exe"));
        // a name without a folder, and the box "by name only"
        assert!(matches("note*.exe", false, r"C:\Windows\notepad.exe"));
        assert!(matches(r"D:\old\note*.exe", true, r"C:\Windows\notepad.exe"));
        assert!(!matches(r"D:\old\note*.exe", false, r"C:\Windows\notepad.exe"));
        // pasted from Explorer
        assert!(matches(" \"C:\\a b\\c.exe\" ", false, r"C:\a b\c.exe"));
        // a line the user has emptied stands for nothing
        assert!(!matches("", false, r"C:\a.exe"));
        assert!(!matches("", true, r"C:\a.exe"));
    }

    #[test]
    fn an_application_covered_by_a_pattern_is_not_listed_again() {
        let mut c = Config { exclude: vec![Exclusion { path: r"C:\Games\*".into(), name_only: false }], ..Default::default() };
        assert!(!c.add_exclusion(r"C:\Games\a\a.exe".into()));
        assert!(c.add_exclusion(r"D:\a.exe".into()));
    }

    #[test]
    fn a_versioned_folder_turns_on_comparison_by_name() {
        assert!(Exclusion::new(r"C:\Users\a\AppData\Local\Discord\app-1.0.9180\Discord.exe".into()).name_only);
        assert!(
            Exclusion::new(
                r"C:\Program Files\WindowsApps\Microsoft.WindowsCalculator_11.2502.2.0_x64__8wekyb3d8bbwe\CalculatorApp.exe".into()
            )
            .name_only
        );
        assert!(!Exclusion::new(r"C:\Program Files\Mozilla Firefox\firefox.exe".into()).name_only);
        assert!(!Exclusion::new(r"C:\Tools\tool-1.2.3.exe".into()).name_only);
    }

    #[test]
    fn an_application_is_listed_once() {
        let mut c = Config::default();
        assert!(c.add_exclusion(r"C:\a.exe".into()));
        assert!(!c.add_exclusion(r"c:\A.EXE".into()));
        assert_eq!(c.exclude.len(), 1);
    }

    #[test]
    fn the_file_is_beside_the_program_or_above_the_version_folder_of_an_add_on() {
        let dir = temp_dir("addon");
        let version = dir.join("0.1.0");
        assert_eq!(path_for(&version), version.join(FILE_NAME));
        std::fs::write(dir.join("installed.json"), "{}").unwrap();
        assert_eq!(path_for(&version), dir.join(FILE_NAME));
    }
}
