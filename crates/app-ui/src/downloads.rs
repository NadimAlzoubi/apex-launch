//! The page with the downloads. The work is done by `core_engine::download`,
//! which goes on while this page or the whole window is closed.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, OnceLock};
use std::time::Instant;

use core_engine::download::{self, Engine, Options, Request, State, View, host_of};
use core_engine::os;
use core_engine::toolbox::Question;
use crossbeam_channel::Sender;
use eframe::egui::{self, Key, Modifiers, Rect, Sense, Ui, pos2, vec2};
use parking_lot::Mutex;

use crate::app::Launcher;
use crate::desk_view::Weight;
use crate::i18n::tr;
use crate::ink::{Ink, Side, Symbol};
use crate::text::{Font, Style, sanitize};
use crate::theme;
use crate::view::{as_shown, draw_scrollbar, wheel_over};
use crate::win::host::Event;
use crate::win::{self, clipboard, shell};

const ROW: f32 = 84.0;

/// The engine, which starts with the first download or a look at the list. Used
/// by the window and for phones.
pub struct Downloads {
    engine: OnceLock<Engine>,
    make: Box<dyn Fn(Option<usize>) -> Engine + Send + Sync>,
    connections: Mutex<Option<usize>>,
}

impl Downloads {
    pub fn new(
        ctx: &egui::Context,
        reports: &Sender<Event>,
        on_screen: &Arc<AtomicBool>,
        connections: Option<usize>,
    ) -> Self {
        let (reports, wake, on_screen) = (reports.clone(), ctx.clone(), on_screen.clone());
        let make = move |connections| {
            let (reports, wake, on_screen) = (reports.clone(), wake.clone(), on_screen.clone());
            let options = Options { connections, ..Options::default() };
            Engine::new(options, &win::data_dir().join("downloads"), move |id, event| {
                if event == download::Event::Progress {
                    // Nobody sees the numbers of a hidden window.
                    if on_screen.load(Ordering::Relaxed) {
                        wake.request_repaint();
                    }
                    return;
                }
                let _ = reports.send(Event::DownloadNews(id, event));
                wake.request_repaint();
            })
        };
        Self { engine: OnceLock::new(), make: Box::new(make), connections: Mutex::new(connections) }
    }

    pub fn engine(&self) -> &Engine {
        self.engine.get_or_init(|| (self.make)(*self.connections.lock()))
    }

    /// Only if there is something to do for it.
    pub fn running(&self) -> Option<&Engine> {
        self.engine.get()
    }

    pub fn set_connections(&self, connections: Option<usize>) {
        *self.connections.lock() = connections;
        if let Some(engine) = self.running() {
            engine.set_connections(connections);
        }
    }

    /// Into the Downloads folder.
    pub fn start(&self, url: String, sha256: Option<[u8; 32]>) -> Result<u64, String> {
        let folder = shell::downloads().ok_or("The Downloads folder was not found")?;
        self.engine().start(Request { url, folder, sha256 }).map_err(|e| e.to_string())
    }

    /// The newest first.
    pub fn views(&self) -> Vec<View> {
        let mut views = self.running().map(Engine::views).unwrap_or_default();
        views.retain(|v| v.state != State::Cancelled);
        views.reverse();
        views
    }
}

#[derive(Default)]
pub struct DownloadsPage {
    /// Counted from the newest, which is on top.
    selected: usize,
    scroll: f32,
}

#[derive(Clone, Copy)]
enum Act {
    Pause,
    Resume,
    Cancel,
    Open,
    Reveal,
    Forget,
}

fn time_left(seconds: u64) -> String {
    match seconds {
        0..60 => format!("{} s left", seconds.max(1)),
        60..3600 => format!("{} min left", seconds.div_ceil(60)),
        3600..360_000 => format!("{} h left", seconds.div_ceil(3600)),
        _ => "Very slow".into(),
    }
}

/// The line below the bar.
fn describe(view: &View) -> String {
    let amount = match view.size {
        Some(size) if view.state != State::Finished => {
            format!("{} / {}", os::size(view.done), os::size(size))
        }
        _ => os::size(view.done),
    };
    let mut parts = Vec::new();
    match &view.state {
        State::Looking => parts.push("Asking the server…".into()),
        State::Running => {
            parts.push(amount);
            if view.speed > 0 {
                parts.push(format!("{}/s", os::size(view.speed)));
                if let Some(size) = view.size {
                    parts.push(time_left((size - view.done.min(size)) / view.speed));
                }
            }
            parts.push(match view.connections {
                1 => "1 connection".into(),
                count => format!("{count} connections"),
            });
            if !view.has_ranges {
                parts.push("The server allows only one, without resuming".into());
            }
        }
        State::Waiting(until) => {
            let seconds = until.saturating_duration_since(Instant::now()).as_secs() + 1;
            parts.push(format!("Next try in {seconds} s"));
            parts.push(amount);
        }
        State::Verifying => parts.push("Checking the SHA-256…".into()),
        State::Paused => parts.extend(["Paused".into(), amount]),
        State::Failed(error) => parts.push(error.to_string()),
        State::Finished => parts.extend(["Finished".into(), amount]),
        State::Cancelled => parts.push("Cancelled".into()),
    }
    parts.push(host_of(&view.url).to_owned());
    parts.join(" · ")
}

/// What Enter does.
fn main_act(view: &View) -> (&'static str, Act) {
    match view.state {
        State::Finished => ("Open", Act::Open),
        State::Paused => ("Continue", Act::Resume),
        State::Failed(_) => ("Try again", Act::Resume),
        _ => ("Pause", Act::Pause),
    }
}

impl Launcher {
    pub(crate) fn open_downloads(&mut self, wanted: Option<(String, Option<[u8; 32]>)>) {
        self.menu = None;
        self.downloads.engine();
        self.downloads_page = Some(DownloadsPage::default());
        if let Some((url, sha256)) = wanted {
            self.add_download(url, sha256);
        }
    }

    fn add_download(&mut self, url: String, sha256: Option<[u8; 32]>) {
        match self.downloads.start(url, sha256) {
            Ok(id) => {
                let place = self.downloads.views().iter().position(|v| v.id == id);
                if let Some(page) = &mut self.downloads_page {
                    page.selected = place.unwrap_or(0);
                    page.scroll = page.selected as f32 * ROW;
                }
            }
            Err(error) => self.set_notice(error),
        }
    }

    pub(crate) fn download_news(&mut self, id: u64, event: &download::Event) {
        let Some(view) = self.downloads.running().and_then(|e| e.view(id)) else { return };
        match event {
            download::Event::State(State::Finished) => {
                self.tell(format!("Downloaded “{}”", download::title(&view)));
            }
            download::Event::State(State::Failed(error)) => self.tell(error.to_string()),
            download::Event::StartedOver => {
                self.tell("The download starts again: the file has changed, or cannot be continued".into());
            }
            _ => {}
        }
    }

    fn paste_download(&mut self) {
        let text = clipboard::text(self.host.window()).unwrap_or_default();
        let mut words = text.split_whitespace();
        match words.next().and_then(download::web_address) {
            Some(url) => self.add_download(url, words.next().and_then(download::parse_sha256)),
            None => self.set_notice("Copy the address of a file first"),
        }
    }

    fn selected_download(&self) -> Option<View> {
        let selected = self.downloads_page.as_ref()?.selected;
        self.downloads.views().into_iter().nth(selected)
    }

    pub(crate) fn cancel_download(&mut self, id: u64) {
        if let Some(engine) = self.downloads.running() {
            engine.cancel(id);
        }
    }

    fn act_on_download(&mut self, view: &View, act: Act) {
        let Some(engine) = self.downloads.running() else { return };
        match act {
            Act::Pause => engine.pause(view.id),
            Act::Resume => engine.resume(view.id),
            // There is something to lose.
            Act::Cancel if view.done > 0 => self.ask_to_cancel(
                view.id,
                Question {
                    ask: "Cancel this download?".into(),
                    detail: format!("{} that were already downloaded are deleted.", os::size(view.done)),
                    button: "Delete",
                },
            ),
            Act::Cancel => engine.cancel(view.id),
            Act::Forget => engine.forget(view.id),
            Act::Open | Act::Reveal => {
                if let Some(path) = &view.path {
                    self.open_output(path.clone(), matches!(act, Act::Reveal));
                }
            }
        }
    }

    pub(crate) fn downloads_key(
        &mut self,
        ctx: &egui::Context,
        key: Key,
        repeat: bool,
        modifiers: Modifiers,
    ) {
        let count = self.downloads.views().len();
        let Some(page) = &mut self.downloads_page else { return };
        match key {
            Key::Escape if !repeat => self.downloads_page = None,
            Key::V if modifiers.ctrl && !repeat => self.paste_download(),
            Key::ArrowDown | Key::ArrowUp => {
                let down = key == Key::ArrowDown;
                let next = if down { page.selected + 1 } else { page.selected.saturating_sub(1) };
                page.selected = next.min(count.saturating_sub(1));
                // The drawing keeps this within its limits.
                page.scroll = page.scroll.min(page.selected as f32 * ROW);
            }
            Key::Enter | Key::Space if !repeat => {
                if let Some(view) = self.selected_download() {
                    self.act_on_download(&view, main_act(&view).1);
                }
            }
            Key::Delete if !repeat => {
                if let Some(view) = self.selected_download() {
                    let is_over = view.state == State::Finished;
                    self.act_on_download(&view, if is_over { Act::Forget } else { Act::Cancel });
                }
            }
            _ => {}
        }
        ctx.request_repaint();
    }

    pub(crate) fn downloads_keys(&self) -> Vec<(&'static str, &'static str)> {
        let mut keys = Vec::new();
        if let Some(view) = self.selected_download() {
            keys.push(("Enter", main_act(&view).0));
        }
        keys.extend([("Ctrl V", "Paste an address"), ("Esc", "Back")]);
        keys
    }

    pub(crate) fn draw_downloads(&mut self, ui: &Ui, ink: &Ink, top: Rect, body: Rect) {
        let back = pos2(top.left() + theme::PADDING + 8.0, top.center().y);
        if self.symbol_button(ui, ink, back, Symbol::Back, false, "Back") {
            self.downloads_page = None;
            return;
        }
        let end = pos2(top.right() - theme::PADDING, back.y);
        let (left, paste) = self.button(ui, ink, end, "Paste an address", Weight::Main, "paste");
        let at = pos2(back.x + 26.0, back.y);
        let style = Style::new(18.0, self.theme.text).font(Font::Semibold);
        self.text.write(ink, at, Side::Start, &tr("Downloads"), style, left - at.x - 8.0, None);
        if paste {
            self.paste_download();
        }

        let views = self.downloads.views();
        let Some(page) = &mut self.downloads_page else { return };
        page.selected = page.selected.min(views.len().saturating_sub(1));
        page.scroll -= wheel_over(ui, ink.rect(body));
        let content = 16.0 + ROW * views.len() as f32;
        page.scroll = page.scroll.clamp(0.0, (content - body.height()).max(0.0));
        let (scroll, selected) = (page.scroll, page.selected);
        if views.is_empty() {
            let style = Style::new(16.0, self.theme.text);
            self.write_centered(ink, body, body.center().y - 14.0, &tr("No downloads yet"), style);
            let style = Style::new(13.0, self.theme.muted);
            let hint = tr("Copy the address of a file, then press Ctrl+V here");
            self.write_centered(ink, body, body.center().y + 12.0, &hint, style);
            return;
        }
        let clipped = ink.clip(body);
        let mut chosen = None;
        for (index, view) in views.iter().enumerate() {
            let y = body.top() + 8.0 - scroll + index as f32 * ROW;
            let row = Rect::from_min_size(pos2(body.left() + 8.0, y), vec2(body.width() - 16.0, ROW - 4.0));
            if !row.intersects(body) {
                continue;
            }
            let hit = row.intersect(body);
            let response =
                clipped.interact(ui, hit, ui.scope_id().with(("download", view.id)), Sense::click());
            if response.clicked()
                && let Some(page) = &mut self.downloads_page
            {
                page.selected = index;
            }
            if index == selected {
                clipped.fill(row, 9, self.theme.selected);
            } else if response.hovered() {
                clipped.fill(row, 9, self.theme.hover);
            }
            if let Some(act) = self.draw_download(ui, &clipped, row, view) {
                chosen = Some((view, act));
            }
        }
        draw_scrollbar(ink, body, scroll, content, self.theme.key_border);
        if let Some((view, act)) = chosen {
            self.act_on_download(view, act);
        }
    }

    fn draw_download(&mut self, ui: &Ui, ink: &Ink, row: Rect, view: &View) -> Option<Act> {
        let mut chosen = None;
        let (left, mut right) = (row.left() + 14.0, row.right() - 12.0);
        let middle = row.top() + 23.0;
        let is_over = view.state == State::Finished;
        if is_over {
            let at = pos2(right - 13.0, middle);
            if self.row_button(ui, ink, at, Symbol::Cross, "Take off the list", view.id as usize) {
                chosen = Some(Act::Forget);
            }
            right -= 34.0;
        }
        let (label, act) = main_act(view);
        let other = if is_over { ("Show in folder", Act::Reveal) } else { ("Cancel", Act::Cancel) };
        for (label, act) in [other, (label, act)] {
            let end = pos2(right, middle);
            let (start, clicked) = self.button(ui, ink, end, label, Weight::Plain, (label, view.id));
            if clicked {
                chosen = Some(act);
            }
            right = start - 8.0;
        }
        let (name, _) = as_shown(&sanitize(&download::title(view)), true, &[]);
        let style = Style::new(15.0, self.theme.text);
        self.text.write(ink, pos2(left, middle), Side::Start, &name, style, right - left - 6.0, None);

        let bar =
            Rect::from_min_max(pos2(left, row.top() + 44.0), pos2(row.right() - 14.0, row.top() + 50.0));
        self.draw_download_bar(ink, bar, view);
        let color = match view.state {
            State::Failed(_) => self.theme.danger,
            State::Waiting(_) => self.theme.warning,
            _ => self.theme.muted,
        };
        let at = pos2(left, row.bottom() - 13.0);
        let style = Style::new(12.0, color);
        self.text.write(ink, at, Side::Start, &tr(&describe(view)), style, bar.width(), None);
        chosen
    }

    /// Every connection fills its own part of the bar.
    fn draw_download_bar(&self, ink: &Ink, bar: Rect, view: &View) {
        ink.fill(bar, 3, self.theme.key_fill);
        let color = match view.state {
            State::Finished => self.theme.good,
            State::Failed(_) => self.theme.danger,
            State::Paused => self.theme.muted,
            _ => self.theme.accent,
        };
        let Some(size) = view.size.filter(|s| *s > 0) else {
            if view.state == State::Finished {
                ink.fill(bar, 3, color);
            }
            return;
        };
        let x = |byte: u64| bar.left() + (byte as f64 / size as f64) as f32 * bar.width();
        let fill = |from: u64, to: u64, color| {
            if to > from {
                let part = Rect::from_min_max(pos2(x(from), bar.top()), pos2(x(to), bar.bottom()));
                ink.fill(part, 2, color);
            }
        };
        if view.state == State::Verifying {
            fill(0, size, color.gamma_multiply(0.35));
            return fill(0, view.checked, color);
        }
        if view.segments.is_empty() || view.state == State::Finished {
            return fill(0, view.done, color);
        }
        // Between the parts lies what was there before.
        let mut there = 0;
        for segment in &view.segments {
            fill(there, segment.start, color);
            if segment.busy {
                fill(segment.done, segment.end, color.gamma_multiply(0.22));
            }
            fill(segment.start, segment.done, color);
            there = segment.end;
        }
        fill(there, size, color);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn times() {
        assert_eq!([0, 59, 61, 7300].map(time_left), ["1 s left", "59 s left", "2 min left", "3 h left"]);
    }
}
