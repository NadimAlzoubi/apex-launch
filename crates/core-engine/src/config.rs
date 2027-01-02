//! `%APPDATA%\RustyDash\config.toml`.

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::convert::CurrencyRates;

/// Written on first run. Kept as text so the file explains itself; a test
/// checks that it parses to `Config::default()`.
pub const DEFAULT_TOML: &str = include_str!("default-config.toml");

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Config {
    pub hotkey: String,
    pub startup: bool,
    pub max_results: usize,
    pub taskbar_button: bool,
    pub language: Language,
    pub preview: bool,
    pub speed_bar: bool,
    pub download_connections: Connections,
    pub phone_search: bool,
    pub phone_browse: bool,
    /// Only together with `phone_browse`.
    pub phone_change: bool,
    /// Connected phones may see and control this PC.
    pub phone_control: bool,
    pub search_history: bool,
    pub appearance: Appearance,
    pub index: IndexConfig,
    pub clipboard: ClipboardConfig,
    pub currency: CurrencyRates,
    pub tools: ToolsConfig,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Appearance {
    pub theme: ThemeChoice,
    pub accent: String,
    pub reduced_motion: ReducedMotion,
    pub opacity: f32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Language {
    /// As Windows itself.
    System,
    En,
    Ar,
}

/// For one download.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum Connections {
    /// As many as make it faster.
    #[serde(rename = "auto")]
    Auto,
    #[serde(rename = "6")]
    Six,
    #[serde(rename = "16")]
    Sixteen,
    #[serde(rename = "32")]
    ThirtyTwo,
}

impl Connections {
    pub fn fixed(self) -> Option<usize> {
        match self {
            Self::Auto => None,
            Self::Six => Some(6),
            Self::Sixteen => Some(16),
            Self::ThirtyTwo => Some(32),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ThemeChoice {
    System,
    Dark,
    Light,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ReducedMotion {
    System,
    On,
    Off,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct IndexConfig {
    pub roots: Vec<PathBuf>,
    pub ignore: Vec<String>,
    pub include_hidden: bool,
    pub use_usn_journal: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct ClipboardConfig {
    pub enabled: bool,
    pub max_items: usize,
    pub max_item_kb: usize,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct ToolsConfig {
    /// Where `note` writes; empty means next to config.toml.
    pub notes_file: String,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            hotkey: "Alt+Space".into(),
            startup: false,
            max_results: 40,
            taskbar_button: true,
            language: Language::System,
            preview: true,
            speed_bar: true,
            phone_search: false,
            phone_browse: false,
            phone_change: false,
            phone_control: false,
            download_connections: Connections::Auto,
            search_history: true,
            appearance: Appearance::default(),
            index: IndexConfig::default(),
            clipboard: ClipboardConfig::default(),
            currency: CurrencyRates { base: "USD".into(), ..CurrencyRates::default() },
            tools: ToolsConfig::default(),
        }
    }
}

impl Default for Appearance {
    fn default() -> Self {
        Self {
            theme: ThemeChoice::System,
            accent: "#7C8CFF".into(),
            reduced_motion: ReducedMotion::System,
            opacity: 0.96,
        }
    }
}

impl Default for IndexConfig {
    fn default() -> Self {
        Self {
            roots: Vec::new(),
            ignore: [
                "**/$RECYCLE.BIN",
                "**/System Volume Information",
                "**/Windows",
                "**/Windows.old",
                "**/node_modules",
                "**/.git",
                "**/.svn",
                "**/.cargo/registry",
                "**/.rustup",
                "**/__pycache__",
                "**/*.tmp",
                "**/~$*",
            ]
            .map(String::from)
            .to_vec(),
            include_hidden: false,
            use_usn_journal: true,
        }
    }
}

impl Default for ClipboardConfig {
    fn default() -> Self {
        Self { enabled: true, max_items: 500, max_item_kb: 256 }
    }
}

impl Config {
    pub fn parse(text: &str) -> Result<Self, String> {
        let mut config: Self = toml::from_str(text).map_err(|e| e.to_string())?;
        config.max_results = config.max_results.clamp(5, 200);
        config.appearance.opacity = config.appearance.opacity.clamp(0.6, 1.0);
        if parse_hex_color(&config.appearance.accent).is_none() {
            return Err(format!("appearance.accent: {:?} is not a #RRGGBB color", config.appearance.accent));
        }
        config.hotkey.parse::<Hotkey>().map_err(|e| format!("hotkey: {e}"))?;
        for pattern in &config.index.ignore {
            globset::Glob::new(pattern).map_err(|e| format!("index.ignore: {e}"))?;
        }
        Ok(config)
    }

    /// Load `path`, creating it with commented defaults on first run.
    pub fn load_or_create(path: &Path) -> Result<Self, String> {
        match std::fs::read_to_string(path) {
            // Notepad and PowerShell 5.1 may add a byte-order mark.
            Ok(text) => Self::parse(text.trim_start_matches('\u{FEFF}')),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                if let Some(parent) = path.parent() {
                    std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
                }
                std::fs::write(path, DEFAULT_TOML).map_err(|e| e.to_string())?;
                Ok(Self::default())
            }
            Err(e) => Err(e.to_string()),
        }
    }
}

/// The text of the file with the settings of `new`, keeping comments and layout
/// and whatever did not change. Fails rather than damage an unusual file.
pub fn edited(text: &str, new: &Config) -> Result<String, String> {
    let old = Config::parse(text)?;
    let (old, wanted) = (
        toml::Table::try_from(&old).map_err(|e| e.to_string())?,
        toml::Table::try_from(new).map_err(|e| e.to_string())?,
    );
    let mut text = text.to_owned();
    for (key, value) in &wanted {
        match (value, old.get(key)) {
            (toml::Value::Table(section), Some(toml::Value::Table(before))) => {
                for (name, value) in section.iter().filter(|(name, value)| before.get(*name) != Some(*value))
                {
                    text = with_value(&text, key, name, &written(value));
                }
            }
            (value, before) if before != Some(value) => {
                text = with_value(&text, "", key, &written(value));
            }
            _ => {}
        }
    }
    match Config::parse(&text) {
        Ok(result) if result == *new => Ok(text),
        _ => Err("config.toml has an unusual layout; please edit it by hand".into()),
    }
}

/// 0.8 rather than 0.800000011920929, which is what `f32` becomes as `f64`.
fn written(value: &toml::Value) -> String {
    match value {
        toml::Value::Float(f) if f64::from(*f as f32) == *f => format!("{:?}", *f as f32),
        value => value.to_string(),
    }
}

/// Set one value. `section` is empty for the settings at the top.
fn with_value(text: &str, section: &str, name: &str, value: &str) -> String {
    let line = format!("{name} = {value}");
    let mut lines: Vec<String> = Vec::new();
    let mut current = String::new();
    // Where the section begins, and whether the value is in place.
    let (mut head, mut done) = (section.is_empty().then_some(0), false);
    let mut originals = text.lines();
    while let Some(original) = originals.next() {
        let trimmed = original.trim();
        if trimmed.starts_with('[') {
            current = trimmed.split(']').next().unwrap_or_default().trim_matches(['[', ' ']).to_owned();
            if current == section {
                head = Some(lines.len() + 1);
            }
        }
        let is_it = original.split_once('=').is_some_and(|(key, _)| key.trim() == name);
        if done || current != section || !is_it {
            lines.push(original.to_owned());
            continue;
        }
        // A list may go on over several lines.
        let mut whole = original.to_owned();
        while toml::from_str::<toml::Table>(&whole).is_err() {
            let Some(next) = originals.next() else { break };
            whole = format!("{whole}\n{next}");
        }
        lines.push(line.clone());
        done = true;
    }
    if !done {
        match head {
            Some(at) => lines.insert(at, line),
            None => lines.extend([String::new(), format!("[{section}]"), line]),
        }
    }
    lines.join("\n") + "\n"
}

pub fn parse_hex_color(text: &str) -> Option<[u8; 3]> {
    let hex = text.strip_prefix('#')?;
    if hex.len() != 6 || !hex.is_ascii() {
        return None;
    }
    let value = u32::from_str_radix(hex, 16).ok()?;
    let [_, r, g, b] = value.to_be_bytes();
    Some([r, g, b])
}

/// A hotkey as Win32 `RegisterHotKey` wants it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Hotkey {
    pub modifiers: u32,
    pub key: u32,
}

impl std::str::FromStr for Hotkey {
    type Err = String;

    fn from_str(text: &str) -> Result<Self, String> {
        let (mut modifiers, mut key) = (0, None);
        for part in text.split('+').map(str::trim) {
            let lower = part.to_ascii_lowercase();
            let modifier = match lower.as_str() {
                "alt" => 1,
                "ctrl" | "control" => 2,
                "shift" => 4,
                "win" | "super" => 8,
                _ => 0,
            };
            if modifier != 0 {
                modifiers |= modifier;
                continue;
            }
            let code = match lower.as_bytes() {
                b"space" => 0x20,
                b"tab" => 0x09,
                b"enter" => 0x0D,
                b"insert" => 0x2D,
                b"home" => 0x24,
                b"`" => 0xC0,
                [c] if c.is_ascii_alphanumeric() => u32::from(c.to_ascii_uppercase()),
                [b'f', digits @ ..] => std::str::from_utf8(digits)
                    .ok()
                    .and_then(|d| d.parse::<u32>().ok())
                    .filter(|n| (1..=24).contains(n))
                    .map(|n| 0x6F + n)
                    .ok_or_else(|| format!("unknown key {part:?}"))?,
                _ => return Err(format!("unknown key {part:?}")),
            };
            if key.replace(code).is_some() {
                return Err("only one non-modifier key is allowed".into());
            }
        }
        let key = key.ok_or("a non-modifier key is required")?;
        if modifiers == 0 && !(0x70..=0x87).contains(&key) {
            return Err("at least one of Alt, Ctrl, Shift or Win is required".into());
        }
        Ok(Self { modifiers, key })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_file_matches_defaults() {
        assert_eq!(Config::parse(DEFAULT_TOML), Ok(Config::default()));
    }

    #[test]
    fn partial_files_keep_other_defaults() {
        let config = Config::parse("max_results = 1000\n[index]\nroots = ['D:\\work']").unwrap();
        assert_eq!(config.max_results, 200);
        assert_eq!(config.index.roots, [PathBuf::from(r"D:\work")]);
        assert_eq!(config.index.ignore, IndexConfig::default().ignore);
    }

    #[test]
    fn mistakes_are_reported() {
        assert!(Config::parse("hotkey = 'Space'").unwrap_err().contains("hotkey"));
        assert!(Config::parse("hotkye = 'Alt+Space'").is_err());
        assert!(Config::parse("[appearance]\naccent = 'blue'").unwrap_err().contains("accent"));
        assert!(Config::parse("[index]\nignore = ['a[']").unwrap_err().contains("ignore"));
    }

    #[test]
    fn hotkeys() {
        assert_eq!("Alt+Space".parse(), Ok(Hotkey { modifiers: 1, key: 0x20 }));
        assert_eq!("ctrl + shift + k".parse(), Ok(Hotkey { modifiers: 6, key: 0x4B }));
        assert_eq!("F12".parse(), Ok(Hotkey { modifiers: 0, key: 0x7B }));
        for bad in ["", "Alt", "Alt+A+B", "Alt+F99", "Alt+Nope"] {
            assert!(bad.parse::<Hotkey>().is_err(), "{bad}");
        }
    }

    #[test]
    fn startup_edit_preserves_the_rest() {
        let new = Config { startup: true, ..Config::default() };
        let text = edited(DEFAULT_TOML, &new).unwrap();
        assert_eq!(Config::parse(&text), Ok(new.clone()));
        assert_eq!(text.lines().count(), DEFAULT_TOML.lines().count());
        assert_eq!(edited("[index]\n", &new).unwrap(), "startup = true\n[index]\n");
    }

    #[test]
    fn every_setting_can_be_edited() {
        let mut new = Config { hotkey: "Ctrl+K".into(), max_results: 60, ..Config::default() };
        (new.language, new.preview, new.search_history) = (Language::Ar, false, false);
        new.appearance.theme = ThemeChoice::Light;
        new.appearance.opacity = 0.8;
        new.appearance.accent = "#112233".into();
        new.clipboard.enabled = false;
        new.index.include_hidden = true;
        new.index.roots = vec![r"D:\My [work]".into(), r"C:\it's".into()];
        let text = edited(DEFAULT_TOML, &new).unwrap();
        assert_eq!(Config::parse(&text), Ok(new.clone()));
        assert!(text.contains("# Global shortcut.") && text.contains("\nopacity = 0.8\n"));
        // A list over several lines, a missing section, and no change at all.
        let old = "startup = false # mine\n[index]\nroots = [\n  'C:\\a', # first\n  'C:\\b',\n]\ninclude_hidden = false\n";
        let text = edited(old, &new).unwrap();
        assert_eq!(Config::parse(&text), Ok(new));
        assert!(text.contains("startup = false # mine") && !text.contains("first"));
        assert_eq!(edited(old, &Config::parse(old).unwrap()).unwrap(), old);
    }

    /// installer/rustydash.iss replaces these lines in a new file.
    #[test]
    fn the_installer_finds_its_lines() {
        assert_eq!(DEFAULT_TOML.matches("hotkey = \"Alt+Space\"").count(), 1);
        assert_eq!(DEFAULT_TOML.matches("\nlanguage = \"system\"\n").count(), 1);
        assert_eq!(DEFAULT_TOML.matches("\nenabled = true").count(), 1);
        let edited = DEFAULT_TOML.replace("\nenabled = true", "\nenabled = false");
        assert!(!Config::parse(&edited).unwrap().clipboard.enabled);
    }

    #[test]
    fn load_or_create_round_trips() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("sub/config.toml");
        assert_eq!(Config::load_or_create(&path), Ok(Config::default()));
        std::fs::write(&path, "\u{FEFF}startup = true").unwrap();
        assert!(Config::load_or_create(&path).unwrap().startup);
    }
}
