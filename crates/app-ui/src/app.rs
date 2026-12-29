//! Launcher state: reacts to keys, host events and search results.

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use core_engine::actions::{self, Action};
use core_engine::config::{ClipboardConfig, Config, Hotkey, ReducedMotion};
use core_engine::convert::Registry;
use core_engine::filters::{Filter, Kind};
use core_engine::index::service::Indexer;
use core_engine::index::{App, Hit};
use core_engine::router::{self, Route};
use core_engine::store::Store;
use core_engine::toolbox::{self, Done, Effect, Environment, Output, Question, Reply, Spec, Task, Toolbox};
use core_engine::{browse, keyboard, os, snippets};
use crossbeam_channel::{Receiver, Sender, unbounded};
use eframe::egui::{self, Key, Modifiers, ViewportCommand};
use parking_lot::{Mutex, RwLock};
use raw_window_handle::{HasWindowHandle, RawWindowHandle};

use crate::edit::Edit;
use crate::folder::{self, FolderTab, News, Setting};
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

/// Something destructive waiting for an answer. Starts on "Cancel".
pub struct Confirm {
    pub question: Question,
    pub accept: bool,
    pending: Pending,
}

#[derive(Clone)]
enum Pending {
    Action(Action),
    Task(Task),
    Command { file: String, arguments: String, mode: Mode },
}

/// The tool that the input calls.
pub(crate) struct Running {
    pub spec: &'static Spec,
    /// `None` until it has something to show.
    pub output: Option<Output>,
    query: String,
    started: bool,
    /// Read with the other keyboard layout, so it may be a wrong guess.
    guessed: Option<String>,
}

pub struct Launcher {
    pub(crate) shared: Arc<Shared>,
    host: Host,
    events: Receiver<Event>,
    /// Lets background work report back like the host does.
    reports: Sender<Event>,
    requests: Sender<Request>,
    responses: Receiver<Response>,
    toolbox: Toolbox,
    replies: Receiver<Reply>,
    clipboard_config: Arc<Mutex<ClipboardConfig>>,
    config: Config,

    pub(crate) text: TextEngine,
    pub(crate) theme: Theme,
    pub(crate) motion: Motion,
    pub(crate) icons: Icons,

    pub(crate) edit: Edit,
    pub(crate) folder: FolderTab,
    pub(crate) scope: Scope,
    pub(crate) sections: Vec<Section>,
    /// What the search found, without the tool.
    results: Vec<Section>,
    pub(crate) tool: Option<Running>,
    /// Enter was pressed before the tool had anything to show.
    enter_early: bool,
    /// Hidden frames left in which the window may still be about to appear.
    first_frames: u8,
    pub(crate) selected: usize,
    /// The list belongs to the current input.
    answered: bool,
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
        let on_screen = Arc::new(AtomicBool::new(false));
        let (wake, flag, seen) = (ctx.clone(), changed.clone(), on_screen.clone());
        let shared = Arc::new(Shared {
            indexer: Indexer::start(&config.index, data.join("index.bin"), move || {
                flag.store(true, Ordering::Relaxed);
                // Files change all the time; a hidden window does not care.
                if seen.load(Ordering::Relaxed) {
                    wake.request_repaint();
                }
            }),
            store: Mutex::new(store.map_err(|e| e.to_string())?),
            converters: RwLock::new(Registry::with_defaults(&config.currency)),
            changed,
            on_screen,
        });
        shared.indexer.set_active(false);
        load_apps(&shared);

        let wake = ctx.clone();
        let (requests, responses) = search::start(shared.clone(), move || wake.request_repaint());
        let (sender, replies) = unbounded();
        let wake = ctx.clone();
        let toolbox = Toolbox::new(environment(&shared, &config), move |reply| {
            let _ = sender.send(reply);
            wake.request_repaint();
        });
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
            toolbox,
            replies,
            clipboard_config,
            text: TextEngine::new(),
            theme: Theme::new(&config.appearance),
            motion: Motion::default(),
            icons: Icons::start(ctx.clone()),
            config,
            edit: Edit::default(),
            folder: FolderTab::new(data.join("folders.txt"), {
                let wake = ctx.clone();
                move || wake.request_repaint()
            }),
            scope: Scope::All,
            sections: Vec::new(),
            results: Vec::new(),
            tool: None,
            enter_early: false,
            first_frames: 3,
            selected: 0,
            answered: false,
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
            self.shared.on_screen.store(true, Ordering::Relaxed);
            self.shared.indexer.set_active(true);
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
        // Nothing keeps running or measuring behind a hidden window.
        self.toolbox.close();
        self.folder.rest();
        if self.tool.take().is_some() {
            self.sections.clear();
            self.confirm = None;
            self.menu = None;
        }
        self.visible = false;
        self.shared.on_screen.store(false, Ordering::Relaxed);
        self.shared.indexer.set_active(false);
        ctx.send_viewport_cmd(ViewportCommand::Visible(false));
    }

    /// Search again for the current input.
    pub(crate) fn refresh(&mut self) {
        self.generation += 1;
        self.selected = 0;
        self.answered = false;
        if self.scope == Scope::Folder {
            self.search_folder(false);
        } else {
            self.folder.rest();
            self.request();
        }
        self.call_tool(false);
    }

    fn search_folder(&mut self, reload: bool) {
        // A path typed or pasted into the wrong field.
        if !self.folder.on_path && folder::is_path(self.edit.text()) {
            self.folder.path.set(self.edit.text());
            self.folder.on_path = true;
            self.edit.set("");
        }
        self.folder.on_path |= self.folder.root.is_none();
        if self.folder.on_path {
            self.folder.rest();
            self.request();
        } else {
            self.folder.ask(self.generation, self.edit.text(), reload);
        }
    }

    pub(crate) fn set_scope(&mut self, scope: Scope) {
        if (self.scope == Scope::Folder) != (scope == Scope::Folder) {
            // Nothing of the old list means anything there.
            self.results.clear();
            self.sections.clear();
            self.corrected = None;
            self.folder.leave_path();
        }
        self.scope = scope;
        self.refresh();
    }

    /// The field that typing goes to.
    pub(crate) fn field(&mut self) -> &mut Edit {
        if self.scope == Scope::Folder && self.folder.on_path {
            &mut self.folder.path
        } else {
            &mut self.edit
        }
    }

    /// Type a path; the old one is selected, ready to be replaced.
    pub(crate) fn edit_path(&mut self) {
        self.folder.on_path = true;
        self.folder.path.select_all();
        self.show_folders();
    }

    /// Suggest folders, whatever is in the path field.
    fn show_folders(&mut self) {
        self.results.clear();
        self.sections.clear();
        self.corrected = None;
        self.refresh();
    }

    /// Search in the folder that was typed or selected.
    fn pick_folder(&mut self) {
        let typed = core_engine::folder::root(self.folder.path.text());
        let selected = match self.selected_item() {
            Some(Item::Hit(hit)) if self.answered => Some(hit.path.clone()),
            _ => None,
        };
        // Whatever was typed in full counts, unless another row was selected.
        let is_listed = typed.as_ref().is_some_and(|t| {
            self.rows().any(|r| matches!(&r.item, Item::Hit(h) if h.path.eq_ignore_ascii_case(t)))
        });
        let path = if self.selected == 0 && is_listed { typed } else { selected.or(typed) };
        match path {
            Some(path) => self.search_in(&path),
            None => self.set_notice("Type a full path, such as D:\\Work or \\\\server\\share"),
        }
    }

    fn search_in(&mut self, path: &str) {
        if self.folder.choose(path) {
            self.results.clear();
            self.sections.clear();
            self.set_scope(Scope::Folder);
        }
    }

    /// Back to the search text, with the folder that was typed if it is a path.
    pub(crate) fn leave_path(&mut self) {
        match core_engine::folder::root(self.folder.path.text()) {
            Some(path) => self.search_in(&path),
            None if self.folder.root.is_some() => {
                self.folder.leave_path();
                self.show_folders();
            }
            None => {}
        }
    }

    pub(crate) fn set_filter(&mut self, setting: Setting) {
        if let Setting::Ask(group) = setting {
            self.menu = Some(self.folder.menu(Some(group), self.edit.text()));
            return;
        }
        if let Some(text) = self.folder.apply(setting, self.edit.text()) {
            self.edit.set(&text);
        }
        self.refresh();
    }

    fn receive_folder(&mut self) {
        while let Some(news) = self.folder.receive(self.generation) {
            let News::Hits(hits, corrected) = news else { continue };
            // Rows move while results come in; the chosen one stays chosen.
            let chosen = match self.selected_item() {
                Some(Item::Hit(hit)) if self.selected > 0 && self.answered => Some(hit.path.clone()),
                _ => None,
            };
            let at = chosen.and_then(|path| hits.iter().position(|h| h.path == path));
            let title = if self.folder.searches_contents() { "Inside files" } else { "Results" };
            let rows: Vec<Row> = hits.into_iter().map(search::found_row).collect();
            self.results = if rows.is_empty() { Vec::new() } else { vec![Section { title, rows }] };
            self.corrected = corrected;
            self.selected = at.unwrap_or(if self.answered { self.selected } else { 0 });
            self.answered = true;
            self.arrange();
        }
    }

    /// Run the tool named by the input, if there is one. `started` allows its
    /// slow part.
    fn call_tool(&mut self, started: bool) {
        self.enter_early = false;
        let input = self.edit.text().trim();
        let guess = || {
            let readings = keyboard::other_layout(input);
            readings.into_iter().find(|i| i.is_ascii() && toolbox::parse(i).is_some())
        };
        let guessed = if toolbox::parse(input).is_none() { guess() } else { None };
        let call = toolbox::parse(guessed.as_deref().unwrap_or(input)).filter(|_| self.scope == Scope::All);
        let Some((spec, query)) = call else {
            if self.tool.take().is_some() {
                self.toolbox.cancel();
            }
            return;
        };
        let query = query.to_owned();
        self.toolbox.ask(self.generation, spec, &query, started);
        self.tool = Some(Running { spec, output: None, query, started, guessed });
    }

    /// Run the current tool again, keeping what it shows until it answers.
    fn repeat_tool(&mut self) {
        if let Some(tool) = &self.tool {
            self.toolbox.ask(self.generation, tool.spec, &tool.query, tool.started);
        }
    }

    /// Put the tool and the search results together.
    fn arrange(&mut self) {
        self.sections = match &self.tool {
            None => self.results.clone(),
            // Keep the old list for the few milliseconds until it answers.
            Some(Running { output: None, .. }) => return,
            Some(Running { spec, output: Some(output), guessed, .. }) => {
                let tool = search::tool_section(spec, output);
                let mut sections = if output.picture.is_some() { Vec::new() } else { self.results.clone() };
                let last = output.hint || (guessed.is_some() && !sections.is_empty());
                if guessed.is_some() && sections.is_empty() {
                    self.corrected.clone_from(guessed);
                }
                if !tool.rows.is_empty() {
                    sections.insert(if last { sections.len() } else { 0 }, tool);
                }
                sections
            }
        };
        self.selected = self.selected.min(self.rows().count().saturating_sub(1));
    }

    fn request(&mut self) {
        let of_folder = self.scope == Scope::Folder;
        if of_folder && !self.folder.on_path {
            return; // answered by the folder search
        }
        let input = self.field().text().to_owned();
        let recent_folders = if of_folder { self.folder.recent().to_vec() } else { Vec::new() };
        let _ = self.requests.send(Request {
            generation: self.generation,
            input,
            scope: self.scope,
            limit: self.config.max_results,
            recent_folders,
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
                Event::TaskDone(task, result) => self.task_done(ctx, &task, result),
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
                self.results = response.sections;
                self.corrected = response.corrected;
                self.answered = true;
                self.arrange();
            }
        }
        self.receive_folder();
        while let Ok(reply) = self.replies.try_recv() {
            let current = reply.generation == self.generation && self.visible;
            if let Some(tool) = self.tool.as_mut().filter(|_| current) {
                tool.output = Some(reply.output);
                self.arrange();
                if std::mem::take(&mut self.enter_early) {
                    self.run_selected(ctx, Mode::Open);
                }
            }
        }
    }

    pub(crate) fn run_selected(&mut self, ctx: &egui::Context, mode: Mode) {
        if self.tool.as_ref().is_some_and(|t| t.output.is_none()) {
            // The list still belongs to earlier input.
            self.enter_early = true;
            return;
        }
        if self.scope == Scope::Folder {
            if self.folder.on_path && mode == Mode::Open {
                return self.pick_folder();
            }
            if !self.answered {
                return; // the list still belongs to earlier input
            }
        }
        let Some(item) = self.selected_item().cloned() else { return };
        match item {
            Item::Tool { row, .. } => self.apply(ctx, row.effect.clone()),
            Item::Run { file, arguments } => match actions::command_risk(&file) {
                Some((ask, button)) => {
                    let detail = format!("{file} {arguments}");
                    let question = Question { ask: ask.into(), detail, button };
                    let pending = Pending::Command { file, arguments, mode };
                    self.confirm = Some(Confirm { question, accept: false, pending });
                }
                None => self.run_command(ctx, &file, &arguments, mode),
            },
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
                    return self.launch_elevated(ctx, launch);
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
                let info = action.info();
                let question = Question {
                    ask: info.confirm.unwrap_or_default().into(),
                    detail: String::new(),
                    button: info.title,
                };
                self.confirm = Some(Confirm { question, accept: false, pending: Pending::Action(action) });
            }
            Item::Action(action) => self.perform(ctx, action),
            Item::Clip(clip) => {
                let _ = self.shared.store.lock().touch_clip(clip.id);
                self.deliver(ctx, &clip.text, mode);
            }
            Item::Snippet(snippet) => {
                let text = self.expand_snippet(&snippet.body);
                self.deliver(ctx, &text, mode);
            }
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
            Item::Hint { input } => {
                self.edit.set(&input);
                self.refresh();
            }
        }
    }

    fn run_command(&mut self, ctx: &egui::Context, file: &str, arguments: &str, mode: Mode) {
        let launch = shell::start_with(file, arguments);
        if mode == Mode::Admin {
            return self.launch_elevated(ctx, launch);
        }
        self.hide(ctx);
        self.in_background(move || launch.run());
    }

    /// Start with an administrator prompt.
    fn launch_elevated(&self, ctx: &egui::Context, launch: shell::Launch) {
        // Stay until the prompt is up: Windows only brings it to the front for
        // the program the user is working in.
        let launch = launch.elevate(self.window);
        let (reports, wake) = (self.reports.clone(), ctx.clone());
        self.in_background(move || {
            let result = launch.run();
            let _ = reports.send(Event::Launched);
            wake.request_repaint();
            result
        });
    }

    fn expand_snippet(&self, body: &str) -> String {
        let clipboard =
            snippets::wants_clipboard(body).then(|| clipboard::text(self.host.window())).flatten();
        snippets::expand(body, &os::Moment::now(), &clipboard.unwrap_or_default())
    }

    /// Carry out what a tool offers.
    fn apply(&mut self, ctx: &egui::Context, effect: Effect) {
        match effect {
            Effect::Nothing => {}
            Effect::Copy(text) => {
                self.copy(&text, "Copied");
                self.hide(ctx);
            }
            Effect::CopySecret(text) => {
                let copied = clipboard::set_secret(self.host.window(), &text);
                self.set_notice(if copied { "Copied" } else { CLIPBOARD_BUSY });
                self.hide(ctx);
            }
            Effect::CopyPicture(picture) => {
                let copied = clipboard::set_picture(self.host.window(), &picture);
                self.set_notice(if copied { "Copied" } else { CLIPBOARD_BUSY });
                self.hide(ctx);
            }
            Effect::Open(target) => {
                self.hide(ctx);
                self.in_background(move || shell::open_file(&target).run());
            }
            Effect::Reveal(path) => {
                self.hide(ctx);
                self.in_background(move || shell::reveal(&path));
            }
            Effect::Input(text) => {
                self.edit.set(&text);
                self.refresh();
                // "disk D:\x" continues at once; "disk " waits for a folder.
                if !text.ends_with(' ') {
                    self.call_tool(true);
                }
            }
            Effect::Start => {
                self.selected = 0;
                self.call_tool(true);
            }
            Effect::Program { file, arguments, admin } => {
                let launch = shell::program(&file, &arguments);
                if admin {
                    return self.launch_elevated(ctx, launch);
                }
                self.hide(ctx);
                self.in_background(move || launch.run());
            }
            Effect::Do(task) => match task.question() {
                Some(question) => {
                    self.confirm = Some(Confirm { question, accept: false, pending: Pending::Task(task) });
                }
                None => self.start_task(ctx, task),
            },
        }
    }

    /// Run a task in the background; as administrator when Windows wants that.
    fn start_task(&mut self, ctx: &egui::Context, task: Task) {
        self.set_notice("Working…");
        let (reports, wake, window) = (self.reports.clone(), ctx.clone(), self.window);
        self.in_background(move || {
            let result = match task.execute() {
                Ok(done) => Ok(done),
                Err(failure) => {
                    match task.arguments().filter(|_| failure.is_denied() && !os::is_elevated()) {
                        Some(arguments) => shell::run_task_elevated(&arguments, window)
                            .map(|()| Done { message: "Done, as administrator".into(), then: None }),
                        None => Err(failure.message),
                    }
                }
            };
            let _ = reports.send(Event::TaskDone(task, result));
            wake.request_repaint();
            Ok(())
        });
    }

    fn task_done(&mut self, ctx: &egui::Context, task: &Task, result: Result<Done, String>) {
        let (message, then) = match &result {
            Ok(done) => (&done.message, done.then.clone()),
            Err(message) => (message, None),
        };
        if self.visible {
            self.set_notice(message.clone());
        } else if result.is_ok() {
            self.host.inform(message);
        } else {
            self.host.notify(message);
        }
        if let Some(effect) = then {
            return self.apply(ctx, effect);
        }
        if result.is_err() || !self.visible {
            return;
        }
        match task {
            // Saving the same note twice would be the next Enter.
            Task::SaveNote { .. } => {
                self.edit.set("note ");
                self.refresh();
            }
            Task::DeleteEmpty { .. } => self.repeat_tool(),
            // A long search is not repeated for one change.
            _ => match self.tool.as_mut().filter(|t| t.started) {
                Some(Running { output: Some(output), .. }) => {
                    let done = Effect::Do(task.clone());
                    output.rows.retain(|r| r.effect != done && r.more.iter().all(|c| c.effect != done));
                    self.arrange();
                }
                _ => self.repeat_tool(),
            },
        }
    }

    pub(crate) fn accept_confirm(&mut self, ctx: &egui::Context) {
        match self.confirm.take().map(|c| c.pending) {
            Some(Pending::Action(action)) => self.perform(ctx, action),
            Some(Pending::Task(task)) => self.start_task(ctx, task),
            Some(Pending::Command { file, arguments, mode }) => {
                self.run_command(ctx, &file, &arguments, mode)
            }
            None => {}
        }
    }

    fn app_of(&self, hit: &Hit) -> Option<App> {
        (hit.kind == Kind::App).then(|| self.shared.indexer.index().read().app(&hit.path).cloned()).flatten()
    }

    pub(crate) fn open_menu(&mut self) {
        let Some(row) = self.rows().nth(self.selected).cloned() else { return };
        let app = if let Item::Hit(hit) = &row.item { self.app_of(hit) } else { None };
        self.menu = Menu::of(&row, app.as_ref(), self.edit.text().is_empty() && self.scope == Scope::All);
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
            Choice::Folder(setting) => return self.set_filter(setting),
            _ => {}
        }
        match self.selected_item().cloned() {
            Some(Item::Window(window)) if choice == Choice::CloseWindow => {
                switcher::close(window.id);
                self.hide(ctx);
            }
            Some(Item::Tool { row, .. }) => {
                if let Choice::Tool(at) = choice
                    && let Some(more) = row.more.get(at)
                {
                    self.apply(ctx, more.effect.clone());
                }
            }
            Some(Item::Hit(hit)) => {
                let file = self.app_of(&hit).map_or(Some(hit.path.clone()), |a| a.program);
                match (choice, file) {
                    (Choice::SearchHere, _) => {
                        self.edit.set("");
                        self.search_in(&hit.path);
                    }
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
        *self.toolbox.environment().notes.lock() = notes_file(&config);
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
        if !self.field().selection().is_empty() {
            let text = self.field().selected().to_owned();
            self.copy(&text, "Copied");
            return;
        }
        let (text, message) = match self.selected_item() {
            Some(Item::Hit(hit)) if hit.kind == Kind::App => (hit.name.clone(), "Copied name"),
            Some(Item::Hit(hit)) => (hit.path.clone(), "Copied path"),
            Some(Item::Window(window)) => (window.title.clone(), "Copied title"),
            Some(Item::Answer(value)) => (value.clone(), "Copied result"),
            Some(Item::Clip(clip)) => (clip.text.clone(), "Copied"),
            Some(Item::Snippet(snippet)) => (self.expand_snippet(&snippet.body), "Copied"),
            Some(Item::Run { file, arguments }) => (format!("{file} {arguments}"), "Copied command"),
            Some(Item::Tool { row, .. }) => match &row.effect {
                Effect::CopySecret(text) => {
                    let copied = clipboard::set_secret(self.host.window(), text);
                    return self.set_notice(if copied { "Copied" } else { CLIPBOARD_BUSY });
                }
                Effect::Copy(text) => (text.clone(), "Copied"),
                _ => (row.title.clone(), "Copied"),
            },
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
            self.set_scope(Scope::All);
        }
    }

    /// Forget a clip, a snippet, or a recent entry. Never touches files.
    fn remove_selected(&mut self) {
        if self.scope == Scope::Folder {
            if let Some(Item::Hit(hit)) = self.selected_item().cloned()
                && self.folder.on_path
                && self.folder.path.text().is_empty()
            {
                self.folder.forget(&hit.path);
                self.refresh();
            }
            return;
        }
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
                    self.field().insert(&text);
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
                    self.accept_confirm(ctx);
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

    fn tool_has_options(&self) -> bool {
        matches!(self.selected_item(), Some(Item::Tool { row, .. }) if !row.more.is_empty())
    }

    /// While browsing, continue the typed path with the selected entry.
    fn complete_path(&mut self) -> bool {
        if self.scope == Scope::Folder && self.folder.on_path {
            // The first row of a listed folder is that folder itself.
            let typed = self.folder.path.text().trim_end_matches('\\').to_owned();
            let next = self.rows().skip(self.selected).find_map(|row| match &row.item {
                Item::Hit(hit) if !hit.path.trim_end_matches('\\').eq_ignore_ascii_case(&typed) => {
                    Some(hit.path.trim_end_matches('\\').to_owned() + "\\")
                }
                _ => None,
            });
            if let Some(path) = next.filter(|_| self.answered) {
                self.folder.path.set(&path);
                self.refresh();
            }
            return true;
        }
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
        let in_folder = self.scope == Scope::Folder;
        let before = self.field().text().len();
        // The arrow keys move visually, so they flip in right-to-left text.
        let rtl = self.field().text().chars().find(|c| c.is_alphabetic()).is_some_and(is_rtl_char);
        match key {
            Key::Escape if in_folder && self.folder.on_path && self.folder.root.is_some() => {
                self.folder.leave_path();
                self.show_folders();
            }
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
            Key::Tab if !shift && self.tool_has_options() => self.open_menu(),
            Key::Tab => {
                self.set_scope(self.scope.next(shift));
            }
            Key::ArrowLeft => self.field().step(rtl, ctrl, shift),
            Key::ArrowRight => self.field().step(!rtl, ctrl, shift),
            Key::Home => self.field().move_to(0, shift),
            Key::End => self.field().move_to(usize::MAX, shift),
            Key::Backspace => self.field().delete(false, ctrl),
            Key::Delete if shift => self.remove_selected(),
            Key::Delete => self.field().delete(true, ctrl),
            Key::A if ctrl => self.field().select_all(),
            Key::C if ctrl => self.copy_selected(),
            Key::X if ctrl => {
                let cut = self.field().selected().to_owned();
                if !cut.is_empty() && self.copy(&cut, "Cut") {
                    self.field().insert("");
                }
            }
            Key::V if ctrl => {
                if let Some(text) = clipboard::text(self.host.window()) {
                    // Far beyond any query; keeps a stray huge paste cheap.
                    self.field().insert(&text[..text.floor_char_boundary(4000)]);
                    self.refresh();
                }
            }
            Key::K if ctrl && !repeat => self.open_menu(),
            Key::F if ctrl && !repeat => {
                if !in_folder {
                    self.set_scope(Scope::Folder);
                } else if !self.folder.on_path {
                    self.menu = Some(self.folder.menu(None, self.edit.text()));
                }
            }
            Key::L if ctrl && in_folder => self.edit_path(),
            Key::F5 if in_folder && !self.folder.on_path && !repeat => {
                self.generation += 1;
                self.search_folder(true);
            }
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
        if matches!(key, Key::Backspace | Key::Delete | Key::X) && self.field().text().len() != before {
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
            // eframe shows the window after its first frame, so ask again until
            // it is gone, and then stop: every command causes another frame.
            if self.first_frames > 0 || win::is_shown(self.window) {
                self.first_frames = self.first_frames.saturating_sub(1);
                ctx.send_viewport_cmd(ViewportCommand::Visible(false));
            }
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

fn notes_file(config: &Config) -> PathBuf {
    let beside = || win::config_path().with_file_name("notes.txt");
    browse::expand(&config.tools.notes_file, |n| std::env::var(n).ok()).map_or_else(beside, PathBuf::from)
}

fn environment(shared: &Arc<Shared>, config: &Config) -> Environment {
    let shared = shared.clone();
    let find = move |name: &str| {
        let hits = shared.indexer.index().read().search(name, &Filter::default(), 30, &HashMap::new());
        hits.into_iter().filter(|h| h.kind != Kind::App).take(6).map(|h| h.path).collect()
    };
    Environment { find: Box::new(find), notes: Mutex::new(notes_file(config)) }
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
