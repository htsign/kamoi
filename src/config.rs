//! The settings and the file they live in.

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

pub const FILE_NAME: &str = "snapfade.toml";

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

    /// The path without what comes along when it is pasted: spaces, and the quotes of Explorer's "Copy as path".
    fn pattern(&self) -> &str {
        self.path.trim().trim_matches('"')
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

    /// Brings numbers written by hand back into range.
    fn clamped(mut self) -> Self {
        self.snap.distance = self.snap.distance.clamp(*DISTANCE.start(), *DISTANCE.end());
        self.dim.darkness = self.dim.darkness.clamp(*DARKNESS.start(), *DARKNESS.end());
        self.dim.fade_ms = self.dim.fade_ms.clamp(*FADE_MS.start(), *FADE_MS.end());
        self
    }

    /// Reads the file. A missing one gives the defaults; one that cannot be read is an error, so that it is not overwritten
    /// unseen.
    pub fn load(path: &Path) -> Result<Self, String> {
        match std::fs::read_to_string(path) {
            Ok(text) => toml::from_str::<Self>(&text).map(Self::clamped).map_err(|e| format!("{}: {e}", path.display())),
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
        let dir = std::env::temp_dir().join(format!("snapfade-test-{}-{name}", std::process::id()));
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
        c.save(&path).unwrap();
        assert_eq!(Config::load(&path).unwrap(), c);
    }

    #[test]
    fn a_missing_file_or_key_takes_the_default_and_a_broken_file_is_an_error() {
        let path = temp_dir("partial").join(FILE_NAME);
        assert_eq!(Config::load(&path).unwrap(), Config::default());
        std::fs::write(&path, "[snap]\ndistance = 30\n").unwrap();
        let c = Config::load(&path).unwrap();
        assert_eq!((c.snap.distance, c.snap.enabled, c.dim), (30, true, Dim::default()));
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
