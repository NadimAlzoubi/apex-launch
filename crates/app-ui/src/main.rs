//! RustyDash: an offline launcher and instant search for Windows.
#![windows_subsystem = "windows"]

mod app;
mod database;
mod database_view;
mod desk;
mod desk_view;
#[cfg(feature = "tool-download")]
mod downloads;
mod edit;
mod folder;
mod i18n;
mod ink;
mod lines;
mod menu;
#[cfg(feature = "tool-pdf")]
mod pages;
mod panes;
#[cfg(feature = "tool-phone")]
mod phone;
#[cfg(feature = "tool-phone")]
mod phone_host;
mod preview;
mod search;
mod settings;
#[cfg(feature = "tool-net-live")]
mod speed;
mod text;
mod theme;
#[cfg(feature = "tool-download")]
mod update;
mod view;
mod win;

use core_engine::config::{self, Config};
use core_engine::toolbox::Task;
use eframe::egui;

const HELP: &str = "\
RustyDash: offline launcher and instant search

  rustydash                     start, or show the running instance
  rustydash --hidden            start in the background
  rustydash --quit              stop the running instance
  rustydash --set-startup on    start with Windows (or: off)
  rustydash --version";

fn main() {
    std::panic::set_hook(Box::new(|info| win::log(&format!("panic: {info}"))));
    let arguments: Vec<String> = std::env::args().skip(1).collect();
    let arguments: Vec<&str> = arguments.iter().map(String::as_str).collect();
    let show = match arguments.as_slice() {
        [] => true,
        ["--hidden"] => false,
        // Started by the installer of an update.
        ["--updated" | "--update-failed"] => true,
        ["--quit"] => {
            win::host::quit_running();
            return;
        }
        ["--set-startup", state @ ("on" | "off")] => {
            win::adopt_old_folders();
            if let Err(message) = set_startup(*state == "on") {
                exit_with(&message);
            }
            return;
        }
        // Started by the running instance, through the administrator prompt.
        ["--task", task @ ..] => std::process::exit(run_task(task)),
        ["--version"] => {
            win::attach_console();
            println!("RustyDash {}", env!("CARGO_PKG_VERSION"));
            return;
        }
        other => {
            win::attach_console();
            println!("{HELP}");
            std::process::exit(i32::from(other != ["--help"]) * 2);
        }
    };
    if !win::claim_single_instance() {
        if show {
            win::host::show_running();
        }
        return;
    }
    win::adopt_old_folders();
    let news = match arguments.as_slice() {
        ["--updated"] => Some(concat!("Updated to version ", env!("CARGO_PKG_VERSION"))),
        ["--update-failed"] => Some("The update was not installed. The version you had is still there"),
        _ => None,
    };
    #[cfg(feature = "tool-download")]
    if news.is_some() {
        update::clean_up();
    }
    if let Err(message) = run(show, news) {
        win::log(&message);
        win::error_box(&message);
        std::process::exit(1);
    }
}

/// One of the fixed tasks of the toolbox; anything else is refused.
fn run_task(arguments: &[&str]) -> i32 {
    match Task::from_arguments(arguments).map(|task| task.execute()) {
        Some(Ok(_)) => 0,
        Some(Err(failure)) => {
            win::log(&format!("task {}: {}", arguments.join(" "), failure.message));
            // 1 would read as "incorrect function"; it stands for "no code".
            if failure.code == 0 { 1 } else { failure.code as i32 }
        }
        None => 2,
    }
}

fn exit_with(message: &str) -> ! {
    win::attach_console();
    eprintln!("{message}");
    std::process::exit(1);
}

/// Change both the config file and the registry entry, so that they agree.
pub fn set_startup(enabled: bool) -> Result<(), String> {
    change_config(|config| config.startup = enabled)?;
    win::shell::set_startup(enabled)
}

/// Change settings in the config file, as it is now: it may have been edited.
pub fn change_config(change: impl FnOnce(&mut Config)) -> Result<Config, String> {
    let path = win::config_path();
    let mut config = Config::load_or_create(&path)?;
    let text = std::fs::read_to_string(&path).map_err(|e| e.to_string())?;
    change(&mut config);
    let text = config::edited(text.trim_start_matches('\u{FEFF}'), &config)?;
    // Written in full before it takes the place of the old one.
    let new = path.with_extension("toml.new");
    std::fs::write(&new, text).and_then(|()| std::fs::rename(&new, &path)).map_err(|e| e.to_string())?;
    Ok(config)
}

fn run(show: bool, news: Option<&str>) -> Result<(), String> {
    let (config, problem) = match Config::load_or_create(&win::config_path()) {
        Ok(config) => (config, None),
        // Keep working on defaults, and say what is wrong with the file.
        Err(e) => (Config::default(), Some(format!("config.toml was ignored: {e}"))),
    };
    i18n::set_language(config.language);
    let news = news.map(str::to_owned);
    let viewport = egui::ViewportBuilder::default()
        .with_title("RustyDash")
        .with_inner_size(theme::WINDOW)
        .with_min_inner_size(theme::MIN_WINDOW)
        // Not egui's own icon; `win::set_icon` sets ours.
        .with_icon(egui::IconData::default())
        // eframe shows the window for its first frame; keep that off-screen.
        .with_position([-32000.0, -32000.0])
        .with_active(false)
        .with_transparent(true)
        .with_taskbar(false)
        .with_always_on_top();
    let options = eframe::NativeOptions {
        viewport,
        renderer: eframe::Renderer::Glow,
        // The app handles Ctrl+C/X/V itself, as plain text.
        clipboard_shortcuts: false,
        ..Default::default()
    };
    eframe::run_native(
        "RustyDash",
        options,
        Box::new(move |context| Ok(Box::new(app::Launcher::new(context, config, problem, show, news)?))),
    )
    .map_err(|e| format!("The window could not be created. RustyDash needs OpenGL 2.0 or later.\n\n{e}"))
}
