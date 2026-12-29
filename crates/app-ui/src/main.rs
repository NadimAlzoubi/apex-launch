//! apex-launch: an offline launcher and instant search for Windows.
#![windows_subsystem = "windows"]

mod app;
mod edit;
mod folder;
mod menu;
mod search;
mod text;
mod theme;
mod view;
mod win;

use core_engine::config::{self, Config};
use core_engine::toolbox::Task;
use eframe::egui;

const HELP: &str = "\
apex-launch: offline launcher and instant search

  apex-launch                     start, or show the running instance
  apex-launch --hidden            start in the background
  apex-launch --quit              stop the running instance
  apex-launch --set-startup on    start with Windows (or: off)
  apex-launch --version";

fn main() {
    std::panic::set_hook(Box::new(|info| win::log(&format!("panic: {info}"))));
    let arguments: Vec<String> = std::env::args().skip(1).collect();
    let arguments: Vec<&str> = arguments.iter().map(String::as_str).collect();
    let show = match arguments.as_slice() {
        [] => true,
        ["--hidden"] => false,
        ["--quit"] => {
            win::host::quit_running();
            return;
        }
        ["--set-startup", state @ ("on" | "off")] => {
            if let Err(message) = set_startup(*state == "on") {
                exit_with(&message);
            }
            return;
        }
        // Started by the running instance, through the administrator prompt.
        ["--task", task @ ..] => std::process::exit(run_task(task)),
        ["--version"] => {
            win::attach_console();
            println!("apex-launch {}", env!("CARGO_PKG_VERSION"));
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
    if let Err(message) = run(show) {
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
    save_flag("startup", enabled)?;
    win::shell::set_startup(enabled)
}

/// Change an on/off setting in the config file.
pub fn save_flag(flag: &str, enabled: bool) -> Result<(), String> {
    let path = win::config_path();
    Config::load_or_create(&path)?;
    let text = std::fs::read_to_string(&path).map_err(|e| e.to_string())?;
    std::fs::write(&path, config::with_flag(text.trim_start_matches('\u{FEFF}'), flag, enabled))
        .map_err(|e| e.to_string())
}

fn run(show: bool) -> Result<(), String> {
    let (config, problem) = match Config::load_or_create(&win::config_path()) {
        Ok(config) => (config, None),
        // Keep working on defaults, and say what is wrong with the file.
        Err(e) => (Config::default(), Some(format!("config.toml was ignored: {e}"))),
    };
    let viewport = egui::ViewportBuilder::default()
        .with_title("apex-launch")
        .with_inner_size(theme::WINDOW)
        // eframe shows the window for its first frame; keep that off-screen.
        .with_position([-32000.0, -32000.0])
        .with_active(false)
        .with_decorations(false)
        .with_transparent(true)
        .with_resizable(false)
        .with_taskbar(false)
        .with_always_on_top()
        .with_drag_and_drop(false);
    let options = eframe::NativeOptions {
        viewport,
        renderer: eframe::Renderer::Glow,
        // The app handles Ctrl+C/X/V itself, as plain text.
        clipboard_shortcuts: false,
        ..Default::default()
    };
    eframe::run_native(
        "apex-launch",
        options,
        Box::new(move |context| Ok(Box::new(app::Launcher::new(context, config, problem, show)?))),
    )
    .map_err(|e| format!("The window could not be created. apex-launch needs OpenGL 2.0 or later.\n\n{e}"))
}
