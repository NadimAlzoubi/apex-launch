//! Launcher state: reacts to keys, host events and search results.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use core_engine::actions::Action;
use core_engine::config::{ClipboardConfig, Config, Hotkey, ReducedMotion};
use core_engine::convert::Registry;
use core_engine::filters::Kind;
use core_engine::index::service::Indexer;
use core_engine::index::{App, Hit};
use core_engine::router::{self, Route};
use core_engine::store::Store;
use crossbeam_channel::{Receiver, Sender, unbounded};
use eframe::egui::{self, Key, Modifiers, ViewportCommand};
use parking_lot::{Mutex, RwLock};
use raw_window_handle::{HasWindowHandle, RawWindowHandle};

use crate::edit::Edit;
use crate::menu::{Choice, Menu};
use crate::search::{self, Item, Request, Response, Row, Scope, Section, Shared};
use crate::text::{TextEngine, is_rtl_char};
use crate::theme::{self, Theme};
use crate::view::Motion;
use crate::win::host::{Callbacks, Event, Host};
use crate::win::icons::Icons;
use crate::win::{self, WindowId, clipboard, shell, switcher};

const CLIPBOARD_BUSY: &str = "The clipboard is in use by another program";
/// Clicking the taskbar button takes the focus first, which hides the window; the
/// click that arrives just after that meant "close", not "open again".
const SAME_CLICK: Duration = Duration::from_millis(500);
/// Look for newly installed apps when showing after this long.
const APPS_AGE: Duration = Duration::from_secs(600);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Mode {
    /// Enter
    Open,
    /// Ctrl+Enter
    Reveal,
    /// Shift+Enter
    CopyOnly,
    /// Ctrl+Shift+Enter
    Admin,
}

/// A destructive action waiting for an answer. Starts on "Cancel".
pub struct Confirm {
    pub action: Action,
    pub accept: bool,
}

pub struct Launcher {
    pub(crate) shared: Arc<Shared>,
    host: Host,
    events: Receiver<Event>,
    /// Lets background work report back like the host does.
    reports: Sender<Event>,
    requests: Sender<Request>,
    responses: Receiver<Response>,
    clipboard_config: Arc<Mutex<ClipboardConfig>>,
    config: Config,

    pub(crate) text: TextEngine,
    pub(crate) theme: Theme,
    pub(crate) motion: Motion,
    pub(crate) icons: Icons,

    pub(crate) edit: Edit,
    pub(crate) scope: Scope,
    pub(crate) sections: Vec<Section>,
    pub(crate) selected: usize,
    pub(crate) corrected: Option<String>,
    pub(crate) confirm: Option<Confirm>,
    pub(crate) menu: Option<Menu>,
    pub(crate) notice: Option<(String, Instant)>,
    generation: u64,

    window: WindowId,
    previous_window: WindowId,
    pub(crate) visible: bool,
    /// Take the foreground in the next frame, once the window is visible.
    needs_focus: bool,
    had_focus: bool,
    lost_focus: Option<Instant>,
    apps_loaded: Instant,
}

impl Launcher {
    pub fn new(
        context: &eframe::CreationContext<'_>,
        config: Config,
        problem: Option<String>,
        show: bool,
    ) -> Result<Self, String> {
        let ctx = &context.egui_ctx;
        ctx.set_fonts(theme::fonts());
        let window = match context.window_handle().map(|h| h.as_raw()) {
            Ok(RawWindowHandle::Win32(handle)) => handle.hwnd.get(),
            _ => return Err("no Win32 window".into()),
        };
        win::disable_system_corners(window);

        let data = win::data_dir();
        let store = Store::open(&data.join("apex.db")).or_else(|e| {
            win::log(&format!("database unavailable, using memory only: {e}"));
            Store::in_memory()
        });
        let changed = Arc::new(AtomicBool::new(false));
        let (wake, flag) = (ctx.clone(), changed.clone());
        let shared = Arc::new(Shared {
            indexer: Indexer::start(&config.index, data.join("index.bin"), move || {
                flag.store(true, Ordering::Relaxed);
                wake.request_repaint();
            }),
            store: Mutex::new(store.map_err(|e| e.to_string())?),
            converters: RwLock::new(Registry::with_defaults(&config.currency)),
            changed,
        });
        load_apps(&shared);

        let wake = ctx.clone();
        let (requests, responses) = search::start(shared.clone(), move || wake.request_repaint());
        let clipboard_config = Arc::new(Mutex::new(config.clipboard.clone()));
        let (sender, events) = unbounded();
        let reports = sender.clone();
        let host = Host::start(
            parse_hotkey(&config),
            config.taskbar_button,
            Callbacks {
                event: {
                    let wake = ctx.clone();
                    Box::new(move |event| {
                        let _ = sender.send(event);
                        wake.request_repaint();
                    })
                },
                clipboard_changed: {
                    let (shared, settings) = (shared.clone(), clipboard_config.clone());
                    Box::new(move |owner| record_clipboard(&shared, &settings, owner))
                },
            },
        )
        .ok_or("the tray window could not be created")?;

        if config.startup != shell::startup_enabled() || config.startup {
            // Re-registering also corrects the path after the .exe was moved.
            if let Err(e) = shell::set_startup(config.startup) {
                win::log(&e);
            }
        }
        if let Some(problem) = &problem {
            host.notify(problem);
        }
        let mut launcher = Self {
            shared,
            host,
            events,
            reports,
            requests,
            responses,
            clipboard_config,
            text: TextEngine::new(),
            theme: Theme::new(&config.appearance),
            motion: Motion::default(),
            icons: Icons::start(ctx.clone()),
            config,
            edit: Edit::default(),
            scope: Scope::All,
            sections: Vec::new(),
            selected: 0,
            corrected: None,
            confirm: None,
            menu: None,
            notice: problem.map(|p| (p, Instant::now())),
            generation: 0,
            window,
            previous_window: 0,
            visible: false,
            needs_focus: false,
            had_focus: false,
            lost_focus: None,
            apps_loaded: Instant::now(),
        };
        if show {
            launcher.show(ctx);
        }
        Ok(launcher)
    }

    fn show(&mut self, ctx: &egui::Context) {
        if !self.visible {
            self.previous_window = switcher::current();
            self.edit.set("");
            self.scope = Scope::All;
            self.confirm = None;
            self.menu = None;
            self.icons.trim();
            if self.apps_loaded.elapsed() > APPS_AGE {
                self.apps_loaded = Instant::now();
                load_apps(&self.shared);
            }
            self.had_focus = false;
            self.visible = true;
            let animate = match self.config.appearance.reduced_motion {
                ReducedMotion::System => win::animations_enabled(),
                ReducedMotion::On => false,
                ReducedMotion::Off => true,
            };
            self.motion.restart(animate);
            self.refresh();
            win::place_on_active_monitor(self.window);
        }
        ctx.send_viewport_cmd(ViewportCommand::Visible(true));
        self.needs_focus = true;
    }

    pub(crate) fn hide(&mut self, ctx: &egui::Context) {
        self.visible = false;
        ctx.send_viewport_cmd(ViewportCommand::Visible(false));
    }

    /// Search again for the current input.
    pub(crate) fn refresh(&mut self) {
        self.generation += 1;
        self.selected = 0;
        self.request();
    }

    fn request(&self) {
        let _ = self.requests.send(Request {
            generation: self.generation,
            input: self.edit.text().to_owned(),
            scope: self.scope,
            limit: self.config.max_results,
        });
    }

    pub(crate) fn set_notice(&mut self, text: impl Into<String>) {
        self.notice = Some((text.into(), Instant::now()));
    }

    pub(crate) fn rows(&self) -> impl Iterator<Item = &Row> {
        self.sections.iter().flat_map(|s| &s.rows)
    }

    pub(crate) fn selected_item(&self) -> Option<&Item> {
        self.rows().nth(self.selected).map(|r| &r.item)
    }

    fn handle_events(&mut self, ctx: &egui::Context) {
        while let Ok(event) = self.events.try_recv() {
            match event {
                Event::Toggle if self.visible => self.hide(ctx),
                Event::TaskbarButton if self.visible => self.hide(ctx),
                Event::TaskbarButton if self.lost_focus.take().is_some_and(|t| t.elapsed() < SAME_CLICK) => {}
                Event::Toggle | Event::Show | Event::TaskbarButton => self.show(ctx),
                Event::Launched if self.visible => self.hide(ctx),
                Event::Launched => {}
                Event::SetTaskbarButton(shown) => match crate::save_flag("taskbar_button", shown) {
                    Ok(()) => {
                        self.config.taskbar_button = shown;
                        self.host.set_taskbar_button(shown);
                    }
                    Err(e) => self.host.notify(&e),
                },
                Event::RebuildIndex => self.perform(ctx, Action::RebuildIndex),
                Event::EditConfig => self.perform(ctx, Action::EditConfig),
                Event::SetStartup(enabled) => match crate::set_startup(enabled) {
                    Ok(()) => self.config.startup = enabled,
                    Err(e) => self.host.notify(&e),
                },
                Event::Quit => self.perform(ctx, Action::Quit),
                Event::HotkeyUnavailable => {
                    let text = format!(
                        "{} is already used by another program. Choose another hotkey in config.toml, \
                         or click the tray icon to open apex-launch.",
                        self.config.hotkey
                    );
                    win::log(&text);
                    self.host.notify(&text);
                }
            }
        }
        if self.visible && self.shared.changed.swap(false, Ordering::Relaxed) {
            // Same query, same selection, newer index.
            self.request();
        }
        while let Ok(response) = self.responses.try_recv() {
            // Results for older input would flash on screen.
            if response.generation == self.generation {
                self.sections = response.sections;
                self.corrected = response.corrected;
                self.selected = self.selected.min(self.rows().count().saturating_sub(1));
            }
        }
    }

    pub(crate) fn run_selected(&mut self, ctx: &egui::Context, mode: Mode) {
        let Some(item) = self.selected_item().cloned() else { return };
        match item {
            Item::Answer(value) => {
                self.copy(&value, "Copied result");
                self.hide(ctx);
            }
            Item::Hit(hit) => {
                let app = self.app_of(&hit);
                // What the choice acts on: an app's program, or the file itself.
                let file = if hit.kind == Kind::App {
                    app.as_ref().and_then(|a| a.program.clone())
                } else {
                    Some(hit.path.clone())
                };
                let launch = match (mode, &app) {
                    (Mode::Admin, Some(app)) => shell::start_elevated(app),
                    (Mode::Admin, None) => shell::elevated(&hit.path, ""),
                    (_, Some(app)) => Some(shell::start(app)),
                    (_, None) => Some(shell::open_file(&hit.path)),
                };
                let Some(launch) = launch else {
                    return self.set_notice("Only programs can run as administrator");
                };
                if let Err(e) = self.shared.store.lock().record_use(&hit.path) {
                    win::log(&format!("usage not saved: {e}"));
                }
                if mode == Mode::Admin {
                    // Stay until the prompt is up: Windows only brings it to the
                    // front for the program the user is working in.
                    let launch = launch.elevate(self.window);
                    let (reports, wake) = (self.reports.clone(), ctx.clone());
                    return self.in_background(move || {
                        let result = launch.run();
                        let _ = reports.send(Event::Launched);
                        wake.request_repaint();
                        result
                    });
                }
                self.hide(ctx);
                self.in_background(move || match file {
                    Some(file) if mode == Mode::Reveal => shell::reveal(&file),
                    _ => launch.run(),
                });
            }
            Item::Window(window) => {
                switcher::activate(window.id);
                self.hide(ctx);
            }
            Item::Action(action) if action.info().confirm.is_some() => {
                self.confirm = Some(Confirm { action, accept: false });
            }
            Item::Action(action) => self.perform(ctx, action),
            Item::Clip(clip) => {
                let _ = self.shared.store.lock().touch_clip(clip.id);
                self.deliver(ctx, &clip.text, mode);
            }
            Item::Snippet(snippet) => self.deliver(ctx, &snippet.body, mode),
            Item::SaveSnippet { name, body } => {
                let saved = self.shared.store.lock().save_snippet(&name, &body);
                match saved {
                    Ok(()) => {
                        self.set_notice(format!("Saved snippet “{name}”"));
                        self.edit.set(&format!(";{name}"));
                        self.refresh();
                    }
                    Err(e) => self.set_notice(format!("Could not save: {e}")),
                }
            }
            Item::Hint { input, .. } => {
                self.edit.set(input);
                self.refresh();
            }
        }
    }

    fn app_of(&self, hit: &Hit) -> Option<App> {
        (hit.kind == Kind::App).then(|| self.shared.indexer.index().read().app(&hit.path).cloned()).flatten()
    }

    pub(crate) fn open_menu(&mut self) {
        let Some(row) = self.rows().nth(self.selected).cloned() else { return };
        let app = if let Item::Hit(hit) = &row.item { self.app_of(hit) } else { None };
        self.menu = Menu::of(&row, app.as_ref(), self.edit.text().is_empty());
    }

    pub(crate) fn choose(&mut self, ctx: &egui::Context, choice: Choice) {
        self.menu = None;
        match choice {
            Choice::Default => return self.run_selected(ctx, Mode::Open),
            Choice::CopyText => return self.run_selected(ctx, Mode::CopyOnly),
            Choice::Admin => return self.run_selected(ctx, Mode::Admin),
            Choice::Reveal => return self.run_selected(ctx, Mode::Reveal),
            Choice::Pin => return self.toggle_pin(),
            Choice::SaveAsSnippet => return self.snippet_from_clip(),
            Choice::Remove => return self.remove_selected(),
            _ => {}
        }
        match self.selected_item().cloned() {
            Some(Item::Window(window)) if choice == Choice::CloseWindow => {
                switcher::close(window.id);
                self.hide(ctx);
            }
            Some(Item::Hit(hit)) => {
                let file = self.app_of(&hit).map_or(Some(hit.path.clone()), |a| a.program);
                match (choice, file) {
                    (Choice::CopyName, _) => {
                        self.copy(&hit.name, "Copied name");
                    }
                    (Choice::CopyPath, Some(file)) => {
                        self.copy(&file, "Copied path");
                    }
                    (Choice::CopyFile, Some(file)) => {
                        let copied = clipboard::set_file(self.host.window(), &file);
                        self.set_notice(if copied { "Copied" } else { CLIPBOARD_BUSY });
                    }
                    (Choice::PowerShell, Some(file)) => {
                        let folder = match file.rfind('\\') {
                            Some(at) if hit.kind != Kind::Folder => format!("{}\\", &file[..at]),
                            _ => file,
                        };
                        self.hide(ctx);
                        self.in_background(move || shell::powershell_in(&folder).run());
                    }
                    (Choice::OpenWith, Some(file)) => {
                        self.hide(ctx);
                        self.in_background(move || shell::open_with(&file));
                    }
                    _ => {}
                }
            }
            _ => {}
        }
    }

    /// Paste plain text into the window that was active before, or just copy it.
    fn deliver(&mut self, ctx: &egui::Context, text: &str, mode: Mode) {
        let copied = self.copy(text, "Copied");
        self.hide(ctx);
        if copied && mode == Mode::Open && self.previous_window != 0 {
            clipboard::paste_into(self.previous_window);
        }
    }

    fn copy(&mut self, text: &str, message: &str) -> bool {
        let copied = clipboard::set_text(self.host.window(), text);
        self.set_notice(if copied { message } else { CLIPBOARD_BUSY });
        copied
    }

    fn in_background(&self, work: impl FnOnce() -> Result<(), String> + Send + 'static) {
        let host = self.host;
        shell::in_background(work, move |message| host.notify(message));
    }

    /// Carry out an action. Destructive ones have been confirmed by now.
    pub(crate) fn perform(&mut self, ctx: &egui::Context, action: Action) {
        self.confirm = None;
        match action {
            Action::RebuildIndex => {
                self.shared.indexer.rebuild();
                load_apps(&self.shared);
                self.set_notice("Rebuilding the index");
            }
            Action::ClearClipboardHistory => {
                let cleared = self.shared.store.lock().clear_clips();
                self.set_notice(match cleared {
                    Ok(count) => format!("Deleted {count} clips"),
                    Err(e) => format!("Could not clear the history: {e}"),
                });
                self.refresh();
            }
            Action::EditConfig => {
                self.hide(ctx);
                self.in_background(shell::edit_config);
            }
            Action::ReloadConfig => self.reload_config(),
            Action::Quit => {
                self.visible = false;
                self.host.close();
                ctx.send_viewport_cmd(ViewportCommand::Close);
            }
            system => {
                self.hide(ctx);
                self.in_background(move || shell::run(system));
            }
        }
    }

    fn reload_config(&mut self) {
        let config = match Config::load_or_create(&win::config_path()) {
            Ok(config) => config,
            Err(e) => {
                return self.set_notice(format!("Not applied: {}", e.lines().next().unwrap_or_default()));
            }
        };
        self.theme = Theme::new(&config.appearance);
        *self.shared.converters.write() = Registry::with_defaults(&config.currency);
        *self.clipboard_config.lock() = config.clipboard.clone();
        if config.hotkey != self.config.hotkey {
            self.host.set_hotkey(parse_hotkey(&config));
        }
        if config.index != self.config.index {
            self.shared.indexer.configure(config.index.clone());
        }
        if config.startup != self.config.startup
            && let Err(e) = shell::set_startup(config.startup)
        {
            win::log(&e);
        }
        if config.taskbar_button != self.config.taskbar_button {
            self.host.set_taskbar_button(config.taskbar_button);
        }
        self.config = config;
        self.set_notice("Configuration applied");
        self.refresh();
    }

    fn copy_selected(&mut self) {
        if !self.edit.selection().is_empty() {
            let text = self.edit.selected().to_owned();
            self.copy(&text, "Copied");
            return;
        }
        let (text, message) = match self.selected_item() {
            Some(Item::Hit(hit)) if hit.kind == Kind::App => (hit.name.clone(), "Copied name"),
            Some(Item::Hit(hit)) => (hit.path.clone(), "Copied path"),
            Some(Item::Window(window)) => (window.title.clone(), "Copied title"),
            Some(Item::Answer(value)) => (value.clone(), "Copied result"),
            Some(Item::Clip(clip)) => (clip.text.clone(), "Copied"),
            Some(Item::Snippet(snippet)) => (snippet.body.clone(), "Copied"),
            _ => return,
        };
        self.copy(&text, message);
    }

    fn toggle_pin(&mut self) {
        if let Some(Item::Clip(clip)) = self.selected_item().cloned() {
            let result = self.shared.store.lock().set_pinned(clip.id, !clip.pinned);
            self.set_notice(match result {
                Ok(()) if clip.pinned => "Unpinned".into(),
                Ok(()) => "Pinned".into(),
                Err(e) => format!("Could not pin: {e}"),
            });
            self.request();
        }
    }

    /// Prepare `;name=text` with "name" selected, ready to be typed over.
    fn snippet_from_clip(&mut self) {
        if let Some(Item::Clip(clip)) = self.selected_item() {
            let body = clip.text.replace('\\', r"\\").replace('\n', r"\n").replace('\t', r"\t");
            self.edit.set(&format!(";name={body}"));
            self.edit.move_to(1, false);
            self.edit.move_to(5, true);
            self.scope = Scope::All;
            self.refresh();
        }
    }

    /// Forget a clip, a snippet, or a recent entry. Never touches files.
    fn remove_selected(&mut self) {
        let store = self.shared.store.lock();
        let result = match self.selected_item() {
            Some(Item::Clip(clip)) => store.delete_clip(clip.id),
            Some(Item::Snippet(snippet)) => store.delete_snippet(snippet.id),
            Some(Item::Hit(hit)) if self.edit.text().is_empty() => store.forget_use(&hit.path),
            _ => return,
        };
        drop(store);
        self.set_notice(match result {
            Ok(()) => "Removed from the list".into(),
            Err(e) => format!("Could not remove: {e}"),
        });
        self.request();
    }

    fn handle_input(&mut self, ctx: &egui::Context) {
        for event in ctx.input(|i| i.events.clone()) {
            if !self.visible {
                return;
            }
            match event {
                egui::Event::Key { key, pressed: true, repeat, modifiers, .. } => {
                    if self.confirm.is_some() {
                        self.confirm_key(ctx, key, repeat);
                    } else if self.menu.is_some() {
                        self.menu_key(ctx, key, repeat, modifiers);
                    } else {
                        self.key(ctx, key, repeat, modifiers);
                    }
                }
                egui::Event::Text(text) | egui::Event::Ime(egui::ImeEvent::Commit(text))
                    if self.confirm.is_none() && self.menu.is_none() =>
                {
                    self.edit.insert(&text);
                    self.refresh();
                }
                _ => {}
            }
        }
    }

    fn confirm_key(&mut self, ctx: &egui::Context, key: Key, repeat: bool) {
        let Some(confirm) = &mut self.confirm else { return };
        match key {
            Key::ArrowLeft | Key::ArrowRight | Key::Tab => confirm.accept = !confirm.accept,
            Key::Escape => self.confirm = None,
            // A held Enter must not run straight through the question.
            Key::Enter if !repeat => {
                if confirm.accept {
                    let action = confirm.action;
                    self.perform(ctx, action);
                } else {
                    self.confirm = None;
                }
            }
            _ => {}
        }
    }

    fn menu_key(&mut self, ctx: &egui::Context, key: Key, repeat: bool, modifiers: Modifiers) {
        let Some(menu) = &mut self.menu else { return };
        let count = menu.entries.len();
        match key {
            Key::ArrowDown | Key::Tab if !modifiers.shift => menu.selected = (menu.selected + 1) % count,
            Key::ArrowUp | Key::Tab => menu.selected = (menu.selected + count - 1) % count,
            Key::Escape => self.menu = None,
            Key::K if modifiers.ctrl && !repeat => self.menu = None,
            Key::Enter if !repeat && modifiers.is_none() => {
                let choice = menu.entries[menu.selected].choice;
                self.choose(ctx, choice);
            }
            _ => {}
        }
    }

    /// While browsing, continue the typed path with the selected entry.
    fn complete_path(&mut self) -> bool {
        if !matches!(router::route(self.edit.text()), Route::Path(_)) || self.scope != Scope::All {
            return false;
        }
        if let Some(Item::Hit(hit)) = self.selected_item() {
            let end = if hit.kind == Kind::Folder && !hit.path.ends_with('\\') { "\\" } else { "" };
            let mut path = format!("{}{end}", hit.path);
            // The folder itself is listed first; its first entry is what is next.
            if path == self.edit.text()
                && let Some(Item::Hit(next)) = self.rows().nth(1).map(|r| &r.item)
            {
                path = format!("{}{}", next.path, if next.kind == Kind::Folder { "\\" } else { "" });
            }
            self.edit.set(&path);
            self.refresh();
        }
        true
    }

    fn key(&mut self, ctx: &egui::Context, key: Key, repeat: bool, modifiers: Modifiers) {
        let count = self.rows().count();
        let (ctrl, shift) = (modifiers.ctrl, modifiers.shift);
        let before = self.edit.text().len();
        // The arrow keys move visually, so they flip in right-to-left text.
        let rtl = self.edit.text().chars().find(|c| c.is_alphabetic()).is_some_and(is_rtl_char);
        match key {
            Key::Escape => self.hide(ctx),
            Key::ArrowDown if count > 0 => self.selected = (self.selected + 1) % count,
            Key::ArrowUp if count > 0 => self.selected = (self.selected + count - 1) % count,
            Key::PageDown => self.selected = (self.selected + 8).min(count.saturating_sub(1)),
            Key::PageUp => self.selected = self.selected.saturating_sub(8),
            Key::Enter if !repeat => self.run_selected(
                ctx,
                match (ctrl, shift) {
                    (true, true) => Mode::Admin,
                    (true, _) => Mode::Reveal,
                    (_, true) => Mode::CopyOnly,
                    _ => Mode::Open,
                },
            ),
            Key::Tab if !shift && self.complete_path() => {}
            Key::Tab => {
                self.scope = self.scope.next(shift);
                self.refresh();
            }
            Key::ArrowLeft => self.edit.step(rtl, ctrl, shift),
            Key::ArrowRight => self.edit.step(!rtl, ctrl, shift),
            Key::Home => self.edit.move_to(0, shift),
            Key::End => self.edit.move_to(usize::MAX, shift),
            Key::Backspace => self.edit.delete(false, ctrl),
            Key::Delete if shift => self.remove_selected(),
            Key::Delete => self.edit.delete(true, ctrl),
            Key::A if ctrl => self.edit.select_all(),
            Key::C if ctrl => self.copy_selected(),
            Key::X if ctrl => {
                let cut = self.edit.selected().to_owned();
                if !cut.is_empty() && self.copy(&cut, "Cut") {
                    self.edit.insert("");
                }
            }
            Key::V if ctrl => {
                if let Some(text) = clipboard::text(self.host.window()) {
                    // Far beyond any query; keeps a stray huge paste cheap.
                    self.edit.insert(&text[..text.floor_char_boundary(4000)]);
                    self.refresh();
                }
            }
            Key::K if ctrl && !repeat => self.open_menu(),
            Key::P if ctrl => self.toggle_pin(),
            Key::S if ctrl => self.snippet_from_clip(),
            _ if ctrl && !repeat => {
                const DIGITS: [Key; 9] = [
                    Key::Num1,
                    Key::Num2,
                    Key::Num3,
                    Key::Num4,
                    Key::Num5,
                    Key::Num6,
                    Key::Num7,
                    Key::Num8,
                    Key::Num9,
                ];
                if let Some(index) = DIGITS.iter().position(|d| *d == key).filter(|i| *i < count) {
                    self.selected = index;
                    self.run_selected(ctx, Mode::Open);
                }
            }
            _ => {}
        }
        if matches!(key, Key::Backspace | Key::Delete | Key::X) && self.edit.text().len() != before {
            self.refresh();
        }
    }
}

impl eframe::App for Launcher {
    fn logic(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        self.handle_events(ctx);
    }

    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        let ctx = ui.ctx().clone();
        if !self.visible {
            // Also covers the very first frame of a hidden start.
            ctx.send_viewport_cmd(ViewportCommand::Visible(false));
            return;
        }
        if std::mem::take(&mut self.needs_focus) {
            win::activate(self.window);
        }
        match ctx.input(|i| i.viewport().focused) {
            Some(true) => self.had_focus = true,
            Some(false) if self.had_focus => {
                self.lost_focus = Some(Instant::now());
                return self.hide(&ctx);
            }
            _ => {}
        }
        self.handle_input(&ctx);
        if self.visible {
            self.draw(ui);
        }
    }

    fn clear_color(&self, _visuals: &egui::Visuals) -> [f32; 4] {
        [0.0; 4]
    }
}

fn parse_hotkey(config: &Config) -> Hotkey {
    // Config::parse has validated it; the default covers a rejected file.
    config.hotkey.parse().unwrap_or(Hotkey { modifiers: 1, key: 0x20 })
}

/// Read the installed apps in the background; it takes a few hundred ms.
fn load_apps(shared: &Arc<Shared>) {
    let shared = shared.clone();
    std::thread::spawn(move || {
        let apps = win::apps::all();
        shared.indexer.index().write().set_apps(apps);
        shared.changed.store(true, Ordering::Relaxed);
    });
}

fn record_clipboard(shared: &Shared, settings: &Mutex<ClipboardConfig>, owner: WindowId) {
    let settings = settings.lock().clone();
    if !settings.enabled {
        return;
    }
    let max_bytes = settings.max_item_kb * 1024;
    if let Some(text) = clipboard::recordable_text(owner, max_bytes)
        && text.len() <= max_bytes
        && let Err(e) = shared.store.lock().add_clip(&text, settings.max_items)
    {
        win::log(&format!("clip not saved: {e}"));
    }
}
