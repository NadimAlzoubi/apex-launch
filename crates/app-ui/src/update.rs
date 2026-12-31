//! Newer versions of the program: looked for, downloaded and installed from the
//! settings page, and only when asked to. The installer ends this program and
//! starts the new one.

use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::sync::atomic::Ordering;
use std::time::Duration;

use core_engine::download::{Engine, Event as News, Options, Request, State};
use core_engine::os;
use core_engine::update::{Release, latest};
use eframe::egui;

use crate::app::Launcher;
use crate::settings::{Control, Entry, Field};
use crate::win::host::Event;
use crate::win::{self, shell};

/// This version, unless a test pretends to be another one.
const VERSION: &str = env!("CARGO_PKG_VERSION");
/// The installer goes on for a moment after it has started the new version.
const INSTALLER_ENDS: Duration = Duration::from_secs(20);

#[derive(Default)]
pub enum Update {
    #[default]
    Unknown,
    Asking,
    Newest,
    Found(Release),
    /// The number of the download.
    Loading(u64),
    Installing,
    Failed(String),
}

#[derive(Default)]
pub struct Updater {
    pub state: Update,
    engine: Option<Engine>,
}

fn folder() -> PathBuf {
    win::data_dir().join("update")
}

/// Whether the installer can replace this copy.
fn is_installed() -> bool {
    std::env::current_exe().is_ok_and(|exe| exe.with_file_name("unins000.exe").is_file())
}

/// After an update: what it needed is no longer of use.
pub fn clean_up() {
    std::thread::spawn(|| {
        std::thread::sleep(INSTALLER_ENDS);
        let _ = std::fs::remove_dir_all(folder());
    });
}

/// Runs until the installer ends. That is after this program, unless it failed.
fn install(setup: &Path) -> String {
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    let run = std::process::Command::new(setup)
        .args(["/VERYSILENT", "/SUPPRESSMSGBOXES", "/NORESTART", "/UPDATE"])
        .creation_flags(CREATE_NO_WINDOW)
        .status();
    match run {
        Ok(status) => format!("The update was not installed: {}", status.code().unwrap_or(-1)),
        Err(e) => format!("The update was not installed: {e}"),
    }
}

impl Launcher {
    pub(crate) fn update_entry(&self) -> Entry {
        let (label, button) = match &self.updater.state {
            Update::Unknown => ("Updates".into(), "Check for updates"),
            Update::Asking => ("Looking for a newer version…".into(), ""),
            Update::Newest => ("This is the newest version".into(), "Check again"),
            Update::Found(new) => (
                format!("Version {} is available ({})", new.version, os::size(new.size)),
                if is_installed() { "Update now" } else { "Open the page" },
            ),
            Update::Loading(id) => {
                let view = self.updater.engine.as_ref().and_then(|e| e.view(*id));
                let (done, size) = view.map_or((0, 0), |v| (v.done, v.size.unwrap_or(0)));
                (format!("Downloading the update: {}%", done * 100 / size.max(1)), "Stop")
            }
            Update::Installing => ("Installing. The window closes for a moment".into(), ""),
            Update::Failed(why) => (why.clone(), "Try again"),
        };
        let control = if button.is_empty() { Control::Nothing } else { Control::Button(button) };
        Entry { field: Field::Update, label: label.into(), control }
    }

    /// Whatever its button says.
    pub(crate) fn go_on_updating(&mut self, ctx: &egui::Context) {
        match std::mem::take(&mut self.updater.state) {
            Update::Unknown | Update::Newest | Update::Failed(_) => {
                self.updater.state = Update::Asking;
                let (reports, wake) = (self.reports.clone(), ctx.clone());
                std::thread::spawn(move || {
                    let _ = reports.send(Event::NewestVersion(latest()));
                    wake.request_repaint();
                });
            }
            Update::Found(new) if !is_installed() => {
                let page = new.page.clone();
                self.updater.state = Update::Found(new);
                self.in_background(move || shell::open_file(&page).run());
            }
            Update::Found(new) => self.load_update(ctx, new),
            Update::Loading(id) => {
                if let Some(engine) = &self.updater.engine {
                    engine.cancel(id);
                }
            }
            busy => self.updater.state = busy,
        }
    }

    fn load_update(&mut self, ctx: &egui::Context, new: Release) {
        let (reports, wake) = (self.reports.clone(), ctx.clone());
        let on_screen = self.shared.on_screen.clone();
        let engine = self.updater.engine.get_or_insert_with(|| {
            Engine::new(Options::default(), &folder().join("records"), move |id, news| {
                if news != News::Progress {
                    let _ = reports.send(Event::UpdateNews(id, news));
                } else if !on_screen.load(Ordering::Relaxed) {
                    return;
                }
                wake.request_repaint();
            })
        });
        let _ = std::fs::create_dir_all(folder());
        let request = Request { url: new.url, folder: folder(), sha256: Some(new.sha256) };
        self.updater.state = match engine.start(request) {
            Ok(id) => Update::Loading(id),
            Err(error) => Update::Failed(error.to_string()),
        };
    }

    pub(crate) fn newest_version(&mut self, answer: Result<Release, String>) {
        self.updater.state = match answer {
            Ok(new) if new.is_newer_than(VERSION) => Update::Found(new),
            Ok(_) => Update::Newest,
            Err(why) => Update::Failed(why),
        };
    }

    pub(crate) fn update_news(&mut self, ctx: &egui::Context, id: u64, news: News) {
        let News::State(state) = news else { return };
        if !matches!(self.updater.state, Update::Loading(current) if current == id) {
            return;
        }
        match state {
            State::Finished => {
                let view = self.updater.engine.as_ref().and_then(|e| e.view(id));
                let Some(setup) = view.and_then(|v| v.path) else { return };
                self.updater.state = Update::Installing;
                let (reports, wake) = (self.reports.clone(), ctx.clone());
                std::thread::spawn(move || {
                    let _ = reports.send(Event::UpdateFailed(install(&setup)));
                    wake.request_repaint();
                });
            }
            State::Failed(error) => {
                self.updater.state = Update::Failed(error.to_string());
                self.tell(error.to_string());
            }
            _ => {}
        }
    }

    pub(crate) fn update_failed(&mut self, why: String) {
        self.updater.state = Update::Failed(why.clone());
        self.tell(why);
    }
}
