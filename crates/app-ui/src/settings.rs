//! The settings page: what it lists, and what a click or key changes. Drawing
//! is in `view.rs`; saving goes through config.toml, whose comments stay.

use std::borrow::Cow;
use std::path::PathBuf;

#[cfg(feature = "tool-download")]
use core_engine::config::Connections;
use core_engine::config::{Config, Hotkey, Language, ThemeChoice, parse_hex_color};
use eframe::egui::{Key, Modifiers};

pub const ACCENTS: [&str; 8] =
    ["#7C8CFF", "#4C9EFF", "#2FB8AC", "#4CC38A", "#E2A336", "#F2784B", "#EC6A9C", "#B07CF2"];
const LANGUAGES: [(&str, Language); 3] =
    [("As Windows", Language::System), ("English", Language::En), ("العربية", Language::Ar)];
const THEMES: [(&str, ThemeChoice); 3] =
    [("As Windows", ThemeChoice::System), ("Dark", ThemeChoice::Dark), ("Light", ThemeChoice::Light)];

#[cfg(feature = "tool-download")]
const CONNECTIONS: [(&str, Connections); 4] = [
    ("Automatic", Connections::Auto),
    ("6", Connections::Six),
    ("16", Connections::Sixteen),
    ("32", Connections::ThirtyTwo),
];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Field {
    Language,
    Theme,
    Accent,
    Opacity,
    Hotkey,
    Startup,
    Taskbar,
    Preview,
    #[cfg(feature = "tool-net-live")]
    Speed,
    #[cfg(feature = "tool-download")]
    Connections,
    #[cfg(feature = "tool-phone")]
    PhoneSearch,
    #[cfg(feature = "tool-phone")]
    PhoneBrowse,
    #[cfg(feature = "tool-phone")]
    PhoneChange,
    #[cfg(feature = "tool-phone")]
    PhoneControl,
    History,
    Clipboard,
    Results,
    Hidden,
    Folder(usize),
    AddFolder,
    File,
    /// Added by `update.rs`.
    #[cfg(feature = "tool-download")]
    Update,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Control {
    /// One of a few; `None` when the file holds something else.
    Choice(Vec<&'static str>, Option<usize>),
    Colors(Option<usize>),
    /// Less, the value, more.
    Steps(String),
    Switch(bool),
    Button(&'static str),
    /// Only the label.
    #[cfg(feature = "tool-download")]
    Nothing,
    /// The shortcut, shown like a key.
    Keys(String),
}

pub struct Entry {
    pub field: Field,
    pub label: Cow<'static, str>,
    pub control: Control,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Change {
    /// Right, Enter or a click.
    Next,
    Previous,
    Pick(usize),
}

#[derive(Default)]
pub struct Page {
    pub selected: usize,
    pub scroll: f32,
    /// The entry that was last scrolled into view.
    pub followed: Option<usize>,
    /// The next keys pressed become the shortcut.
    pub captures: bool,
}

pub fn entries(config: &Config) -> Vec<Entry> {
    let of = |field, label: &'static str, control| Entry { field, label: label.into(), control };
    let look = &config.appearance;
    let accent = ACCENTS.iter().position(|a| parse_hex_color(a) == parse_hex_color(&look.accent));
    let language = LANGUAGES.iter().position(|(_, l)| *l == config.language);
    let theme = THEMES.iter().position(|(_, t)| *t == look.theme);
    let mut entries = vec![
        of(Field::Language, "Language", Control::Choice(LANGUAGES.map(|l| l.0).into(), language)),
        of(Field::Theme, "Theme", Control::Choice(THEMES.map(|t| t.0).into(), theme)),
        of(Field::Accent, "Accent color", Control::Colors(accent)),
        of(Field::Opacity, "Opacity", Control::Steps(format!("{}%", percent(look.opacity)))),
        of(Field::Hotkey, "Shortcut", Control::Keys(config.hotkey.clone())),
        of(Field::Startup, "Start with Windows", Control::Switch(config.startup)),
        of(Field::Taskbar, "Search button on the taskbar", Control::Switch(config.taskbar_button)),
        of(Field::Preview, "Preview next to the results", Control::Switch(config.preview)),
        #[cfg(feature = "tool-net-live")]
        of(Field::Speed, "Network speed at the top", Control::Switch(config.speed_bar)),
        #[cfg(feature = "tool-download")]
        of(
            Field::Connections,
            "Connections for a download",
            Control::Choice(
                CONNECTIONS.map(|c| c.0).into(),
                CONNECTIONS.iter().position(|c| c.1 == config.download_connections),
            ),
        ),
        #[cfg(feature = "tool-phone")]
        of(Field::PhoneSearch, "Find files of this PC from the phone", Control::Switch(config.phone_search)),
        #[cfg(feature = "tool-phone")]
        of(
            Field::PhoneBrowse,
            "Show all drives and folders on the phone",
            Control::Switch(config.phone_browse),
        ),
        #[cfg(feature = "tool-phone")]
        of(Field::PhoneChange, "Change files from the phone", Control::Switch(config.phone_change)),
        #[cfg(feature = "tool-phone")]
        of(
            Field::PhoneControl,
            "See and control this PC from the phone",
            Control::Switch(config.phone_control),
        ),
        of(Field::History, "Remember searches", Control::Switch(config.search_history)),
        of(Field::Clipboard, "Remember copied text", Control::Switch(config.clipboard.enabled)),
        of(Field::Results, "Most results shown", Control::Steps(config.max_results.to_string())),
        of(Field::Hidden, "Find hidden files", Control::Switch(config.index.include_hidden)),
    ];
    for (at, root) in config.index.roots.iter().enumerate() {
        let label = root.to_string_lossy().into_owned().into();
        entries.push(Entry { field: Field::Folder(at), label, control: Control::Button("Remove") });
    }
    let add = if config.index.roots.is_empty() { "Search only in chosen folders" } else { "Add a folder" };
    entries.push(of(Field::AddFolder, add, Control::Button("Add…")));
    entries.push(of(Field::File, "Everything else, in config.toml", Control::Button("Open")));
    entries
}

fn percent(opacity: f32) -> i32 {
    (opacity * 100.0).round() as i32
}

/// Change one setting. The shortcut, the folder to add and the file need more
/// than a click and are left alone.
pub fn change(config: &mut Config, field: Field, change: Change) {
    let step = |at: Option<usize>, count: usize| match change {
        Change::Pick(at) => at.min(count - 1),
        Change::Next => at.map_or(0, |at| (at + 1) % count),
        Change::Previous => at.map_or(0, |at| (at + count - 1) % count),
    };
    // Of the two buttons, the first means less.
    let more = matches!(change, Change::Next | Change::Pick(1..));
    let look = &mut config.appearance;
    match field {
        Field::Language => {
            config.language = LANGUAGES[step(LANGUAGES.iter().position(|l| l.1 == config.language), 3)].1;
        }
        Field::Theme => look.theme = THEMES[step(THEMES.iter().position(|t| t.1 == look.theme), 3)].1,
        Field::Accent => {
            let at = ACCENTS.iter().position(|a| a.eq_ignore_ascii_case(&look.accent));
            look.accent = ACCENTS[step(at, ACCENTS.len())].into();
        }
        Field::Opacity => {
            let percent = percent(look.opacity) + if more { 2 } else { -2 };
            look.opacity = percent.clamp(60, 100) as f32 / 100.0;
        }
        Field::Startup => config.startup = !config.startup,
        Field::Taskbar => config.taskbar_button = !config.taskbar_button,
        Field::Preview => config.preview = !config.preview,
        #[cfg(feature = "tool-net-live")]
        Field::Speed => config.speed_bar = !config.speed_bar,
        #[cfg(feature = "tool-download")]
        Field::Connections => {
            let at = CONNECTIONS.iter().position(|c| c.1 == config.download_connections);
            config.download_connections = CONNECTIONS[step(at, CONNECTIONS.len())].1;
        }
        #[cfg(feature = "tool-phone")]
        Field::PhoneSearch => config.phone_search = !config.phone_search,
        #[cfg(feature = "tool-phone")]
        Field::PhoneBrowse => {
            config.phone_browse = !config.phone_browse;
            // Without the folders there is nothing to change.
            config.phone_change &= config.phone_browse;
        }
        #[cfg(feature = "tool-phone")]
        Field::PhoneChange => {
            config.phone_change = !config.phone_change;
            config.phone_browse |= config.phone_change;
        }
        #[cfg(feature = "tool-phone")]
        Field::PhoneControl => config.phone_control = !config.phone_control,
        Field::History => config.search_history = !config.search_history,
        Field::Clipboard => config.clipboard.enabled = !config.clipboard.enabled,
        Field::Results => {
            let results = if more { config.max_results + 10 } else { config.max_results.saturating_sub(10) };
            config.max_results = results.clamp(10, 200);
        }
        Field::Hidden => config.index.include_hidden = !config.index.include_hidden,
        Field::Folder(at) => {
            if at < config.index.roots.len() {
                config.index.roots.remove(at);
            }
        }
        Field::Hotkey | Field::AddFolder | Field::File => {}
        #[cfg(feature = "tool-download")]
        Field::Update => {}
    }
}

pub fn add_folder(config: &mut Config, folder: &str) {
    let folder = PathBuf::from(folder);
    if !config.index.roots.contains(&folder) {
        config.index.roots.push(folder);
    }
}

/// The pressed keys as config.toml names them, if Windows can use them.
pub fn hotkey(key: Key, modifiers: Modifiers) -> Option<String> {
    let name = match key {
        Key::Backtick => "`",
        key => key.name(),
    };
    let mut parts = Vec::new();
    for (is_down, name) in [(modifiers.ctrl, "Ctrl"), (modifiers.alt, "Alt"), (modifiers.shift, "Shift")] {
        if is_down {
            parts.push(name);
        }
    }
    // Shift alone would take a letter away from every program.
    let only_shift = parts == ["Shift"];
    parts.push(name);
    let text = parts.join("+");
    let parsed: Hotkey = text.parse().ok()?;
    let is_function_key = (0x70..=0x87).contains(&parsed.key);
    (!only_shift || is_function_key).then_some(text)
}

#[cfg(test)]
mod tests {
    use super::*;
    use core_engine::config::{DEFAULT_TOML, edited};

    #[test]
    fn every_change_can_be_saved() {
        let mut config = Config::default();
        add_folder(&mut config, r"D:\Work");
        add_folder(&mut config, r"D:\Work");
        assert_eq!(config.index.roots.len(), 1);
        for direction in [Change::Next, Change::Previous, Change::Pick(0), Change::Pick(1)] {
            for entry in entries(&config) {
                let mut new = config.clone();
                change(&mut new, entry.field, direction);
                let text = edited(DEFAULT_TOML, &new).unwrap();
                assert_eq!(Config::parse(&text), Ok(new), "{:?}", entry.field);
            }
        }
    }

    #[test]
    fn choices_go_around_and_steps_stop() {
        let mut config = Config::default();
        change(&mut config, Field::Theme, Change::Previous);
        assert_eq!(config.appearance.theme, ThemeChoice::Light);
        change(&mut config, Field::Theme, Change::Next);
        assert_eq!(config.appearance.theme, ThemeChoice::System);
        for _ in 0..50 {
            change(&mut config, Field::Opacity, Change::Next);
            change(&mut config, Field::Results, Change::Pick(0));
        }
        assert_eq!((config.appearance.opacity, config.max_results), (1.0, 10));
        change(&mut config, Field::Folder(3), Change::Next);
        // Another color than those offered is kept until one is chosen.
        config.appearance.accent = "#123456".into();
        assert!(entries(&config).iter().any(|e| e.control == Control::Colors(None)));
    }

    #[test]
    fn shortcuts_are_named_as_in_the_file() {
        let ctrl_shift = Modifiers { ctrl: true, shift: true, ..Modifiers::NONE };
        assert_eq!(hotkey(Key::Space, ctrl_shift).as_deref(), Some("Ctrl+Shift+Space"));
        assert_eq!(hotkey(Key::Num5, Modifiers::ALT).as_deref(), Some("Alt+5"));
        assert_eq!(hotkey(Key::F9, Modifiers::NONE).as_deref(), Some("F9"));
        assert_eq!(hotkey(Key::A, Modifiers::NONE), None);
        assert_eq!(hotkey(Key::A, Modifiers::SHIFT), None);
        assert_eq!(hotkey(Key::ArrowUp, Modifiers::ALT), None);
    }
}
