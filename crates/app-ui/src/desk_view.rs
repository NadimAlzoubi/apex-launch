//! Drawing the page for work on files.

use std::path::{Path, PathBuf};
use std::sync::atomic::Ordering;

use core_engine::desk::rename::PATTERNS;
use core_engine::desk::{Control, Job, kind_of, name_of};
use core_engine::filters::Kind;
use eframe::egui::{Color32, Pos2, Rect, Sense, Stroke, Ui, pos2, vec2};

use crate::app::Launcher;
#[cfg(feature = "tool-pdf")]
use crate::desk::Seal;
use crate::desk::{Desk, Page, Purpose, State};
use crate::i18n::tr;
use crate::ink::{Ink, Side, Symbol};
use crate::panes::draw_switch;
use crate::text::{Font, Style, sanitize};
use crate::theme;
use crate::view::{Look, as_shown, draw_scrollbar, grouped, text_field, wheel_over};

const OPTION: f32 = 40.0;
const FILE: f32 = 34.0;
const BAND: f32 = 50.0;
#[cfg(feature = "tool-pdf")]
const CELL: eframe::egui::Vec2 = vec2(140.0, 184.0);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Weight {
    Main,
    Plain,
}

/// What a click asks for; done once the page is drawn.
enum Act {
    Close,
    Add,
    Pick(&'static str),
    Start,
    Cancel,
    Back,
    Open(PathBuf),
    Reveal(PathBuf),
    #[cfg(feature = "tool-phone")]
    Send(Vec<PathBuf>),
    Undo,
}

impl Launcher {
    /// The desk or phone page. True while something is moving.
    pub(crate) fn draw_page(&mut self, ui: &Ui, ink: &Ink, top: Rect, body: Rect) -> bool {
        if self.confirm.is_some() {
            self.draw_confirm(ui, ink, body);
            return false;
        }
        #[cfg(feature = "tool-net-live")]
        if self.page() == Page::Speed {
            self.draw_speed(ui, ink, top, body);
            return false;
        }
        #[cfg(feature = "tool-download")]
        if self.page() == Page::Downloads {
            self.draw_downloads(ui, ink, top, body);
            return false;
        }
        #[cfg(feature = "tool-phone")]
        if self.page() == Page::Phone {
            self.draw_phone(ui, ink, top, body);
            return false;
        }
        if self.page() == Page::Database {
            self.draw_database(ui, ink, top, body);
            return false;
        }
        debug_assert!(self.page() == Page::Desk);
        // Taken out while it is drawn, so that everything else stays usable.
        let Some(mut desk) = self.desk.take() else { return false };
        let mut act = self.draw_desk_top(ui, ink, top, &desk);
        let is_done = matches!(desk.state, State::Done(_));
        let mut area = body;
        if !matches!(desk.state, State::Ready) {
            let band = Rect::from_min_size(body.min, vec2(body.width(), BAND));
            act = self.draw_band(ui, ink, band, &desk).or(act);
            area.min.y += BAND;
        }
        let clipped = ink.clip(area);
        desk.scroll -= wheel_over(ui, ink.rect(area));
        let start = area.top() + 8.0 - desk.scroll;
        let end = if is_done {
            self.draw_outputs(ui, &clipped, area, start, &desk, &mut act)
        } else {
            let y = self.draw_options(ui, &clipped, area, start, &mut desk, &mut act);
            self.draw_content(ui, &clipped, area, y, &mut desk, &mut act)
        };
        let content = end - start + 16.0;
        let furthest = (content - area.height()).max(0.0);
        // Dragging near an edge scrolls.
        let mut moving = false;
        if desk.dragged.is_some()
            && let Some(pointer) = ui.input(|i| i.pointer.latest_pos())
        {
            let speed =
                (pointer.y - (area.bottom() - 36.0)).max(0.0) - (area.top() + 36.0 - pointer.y).max(0.0);
            desk.scroll += speed.clamp(-36.0, 36.0) * 0.4;
            moving = speed != 0.0;
        }
        desk.scroll = desk.scroll.clamp(0.0, furthest);
        draw_scrollbar(ink, area, desk.scroll, content, self.theme.key_border);
        if ui.input(|i| i.pointer.any_released()) {
            desk.dragged = None;
        }
        self.desk = Some(desk);
        if let Some(act) = act {
            self.act(ui, act);
        }
        moving
    }

    fn act(&mut self, ui: &Ui, act: Act) {
        let ctx = ui.ctx();
        ctx.request_repaint();
        match act {
            Act::Close => self.close_desk(),
            Act::Add => self.choose_files(ctx, Purpose::Desk),
            Act::Pick(key) => self.choose_files(ctx, Purpose::Field(key)),
            Act::Start => self.start_desk(ctx),
            Act::Cancel => {
                if let Some(Desk { state: State::Running(progress), .. }) = &self.desk {
                    progress.cancelled.store(true, Ordering::Relaxed);
                }
            }
            Act::Back => {
                if let Some(desk) = &mut self.desk {
                    desk.changed();
                }
            }
            Act::Open(path) => self.open_output(path, false),
            Act::Reveal(path) => self.open_output(path, true),
            #[cfg(feature = "tool-phone")]
            Act::Send(files) => self.open_phone(ctx, files),
            Act::Undo => self.undo_rename(ctx),
        }
    }

    /// A button whose end is at `end`. Returns where it begins, and whether it
    /// was clicked.
    pub(crate) fn button(
        &mut self,
        ui: &Ui,
        ink: &Ink,
        end: Pos2,
        label: &str,
        weight: Weight,
        id: impl std::hash::Hash + std::fmt::Debug,
    ) -> (f32, bool) {
        let is_main = weight == Weight::Main;
        let color = if is_main { self.theme.accent } else { self.theme.text };
        let style = Style::new(13.0, color).font(if is_main { Font::Semibold } else { Font::Regular });
        let label = tr(label);
        let width = self.text.width(&ink.painter, &label, style, 220.0) + 26.0;
        let place = Rect::from_min_size(pos2(end.x - width, end.y - 14.0), vec2(width, 28.0));
        let hit = place.intersect(ink.rect(ink.painter.clip_rect()));
        let response = ink.interact(ui, hit, ui.scope_id().with(("button", id)), Sense::click());
        let (fill, border) = match (is_main, response.hovered()) {
            (true, false) => (self.theme.accent.gamma_multiply(0.16), self.theme.accent.gamma_multiply(0.7)),
            (true, true) => (self.theme.accent.gamma_multiply(0.28), self.theme.accent),
            (false, false) => (self.theme.key_fill, self.theme.key_border),
            (false, true) => (self.theme.selected, self.theme.key_border),
        };
        ink.frame(place, 8, fill, border);
        self.text.write(ink, place.center(), Side::Middle, &label, style, 220.0, None);
        (place.left(), response.clicked())
    }

    fn draw_desk_top(&mut self, ui: &Ui, ink: &Ink, top: Rect, desk: &Desk) -> Option<Act> {
        let mut act = None;
        let back = pos2(top.left() + theme::PADDING + 8.0, top.center().y);
        if self.symbol_button(ui, ink, back, Symbol::Back, false, "Back") {
            act = Some(Act::Close);
        }
        let mut right = top.right() - theme::PADDING;
        if !desk.is_running() && !matches!(desk.state, State::Done(_)) {
            if !desk.form.files.is_empty() {
                let end = pos2(right, back.y);
                let (left, clicked) = self.button(ui, ink, end, desk.form.job.verb(), Weight::Main, "start");
                right = left - 8.0;
                if clicked {
                    act = Some(Act::Start);
                }
            }
            let label = if desk.form.job.is_single() { "Choose a file…" } else { "Add files…" };
            let (left, clicked) = self.button(ui, ink, pos2(right, back.y), label, Weight::Plain, "add");
            right = left - 8.0;
            if clicked {
                act = Some(Act::Add);
            }
        }
        let at = pos2(back.x + 26.0, back.y);
        let style = Style::new(18.0, self.theme.text).font(Font::Semibold);
        self.text.write(ink, at, Side::Start, &tr(desk.form.job.title()), style, right - at.x - 8.0, None);
        act
    }

    /// Progress, the result, or what went wrong.
    fn draw_band(&mut self, ui: &Ui, ink: &Ink, band: Rect, desk: &Desk) -> Option<Act> {
        let mut act = None;
        let middle = band.center().y;
        let (left, mut right) = (band.left() + theme::PADDING, band.right() - theme::PADDING);
        let color = match &desk.state {
            State::Failed(_) => self.theme.danger,
            State::Done(_) => self.theme.good,
            _ => self.theme.accent,
        };
        ink.fill(band, 0, color.gamma_multiply(0.08));
        let text = match &desk.state {
            State::Ready => return None,
            State::Running(progress) => {
                let (done, all) =
                    (progress.done.load(Ordering::Relaxed), progress.all.load(Ordering::Relaxed));
                let (start, clicked) =
                    self.button(ui, ink, pos2(right, middle), "Cancel", Weight::Plain, "cancel");
                right = start;
                if clicked {
                    act = Some(Act::Cancel);
                }
                let track =
                    Rect::from_min_size(pos2(band.left(), band.bottom() - 3.0), vec2(band.width(), 3.0));
                ink.fill(track, 0, self.theme.key_fill);
                if all > 0 {
                    let part = (done as f32 / all as f32).clamp(0.0, 1.0);
                    let bar = Rect::from_min_size(track.min, vec2(track.width() * part, 3.0));
                    ink.fill(bar, 0, self.theme.accent);
                }
                if all > 1 {
                    format!("Working, {} of {}", grouped(done + 1), grouped(all))
                } else {
                    "Working…".into()
                }
            }
            State::Failed(problem) => problem.clone(),
            State::Done(done) => {
                let mut offer = |this: &mut Self, label, weight, make: Act| {
                    let (start, clicked) = this.button(ui, ink, pos2(right, middle), label, weight, label);
                    right = start - 8.0;
                    if clicked {
                        act = Some(make);
                    }
                };
                if let Some(first) = done.outputs.first() {
                    if done.outputs.len() == 1 {
                        offer(self, "Open", Weight::Main, Act::Open(first.clone()));
                        offer(self, "Show in folder", Weight::Plain, Act::Reveal(first.clone()));
                    } else {
                        offer(self, "Show in folder", Weight::Main, Act::Reveal(first.clone()));
                    }
                    #[cfg(feature = "tool-phone")]
                    if desk.form.job != Job::Rename {
                        offer(self, "Send to phone", Weight::Plain, Act::Send(done.outputs.clone()));
                    }
                }
                if desk.form.job == Job::Rename {
                    offer(self, "Undo", Weight::Plain, Act::Undo);
                }
                offer(self, "Change", Weight::Plain, Act::Back);
                done.message.clone()
            }
        };
        let style =
            Style::new(14.0, if matches!(desk.state, State::Failed(_)) { color } else { self.theme.text });
        self.text.write(
            ink,
            pos2(left, middle),
            Side::Start,
            &sanitize(&tr(&text)),
            style,
            right - left - 10.0,
            None,
        );
        act
    }

    /// Every option in its row. Returns where the next thing goes.
    fn draw_options(
        &mut self,
        ui: &Ui,
        ink: &Ink,
        area: Rect,
        mut y: f32,
        desk: &mut Desk,
        act: &mut Option<Act>,
    ) -> f32 {
        let is_running = desk.is_running();
        let mut chosen = None;
        for index in 0..desk.form.fields.len() {
            let field = desk.form.fields[index].clone();
            if !desk.form.is_shown(&field) {
                continue;
            }
            let row = Rect::from_min_size(pos2(area.left() + 8.0, y), vec2(area.width() - 16.0, OPTION));
            y += OPTION;
            let shown = row.intersect(area);
            if shown.height() <= 0.0 {
                continue;
            }
            let id = ui.scope_id().with(("option", field.key));
            let response = ink.interact(ui, shown, id, Sense::click());
            if index == desk.selected {
                ink.fill(row.shrink2(vec2(0.0, 1.0)), 9, self.theme.selected);
            }
            if response.clicked() {
                desk.selected = index;
            }
            let middle = row.center().y;
            let mut right = row.right() - 12.0;
            match &field.control {
                Control::Choice(names, current) => {
                    // A pattern that was typed is none of the presets.
                    let current = match field.key {
                        "preset" => PATTERNS.iter().position(|p| *p == desk.form.text("pattern")),
                        _ => Some(*current),
                    };
                    let style = Style::new(13.0, self.theme.text);
                    let widths: Vec<f32> = names
                        .iter()
                        .map(|name| self.text.width(&ink.painter, &tr(name), style, 220.0) + 22.0)
                        .collect();
                    let fits = widths.iter().sum::<f32>() + names.len() as f32 * 4.0 < row.width() - 130.0;
                    for (at, name) in names.iter().enumerate().rev() {
                        let is_current = current == Some(at);
                        // Too narrow for all of them: show one, a click brings the next.
                        if !fits && !(is_current || current.is_none() && at == 0) {
                            continue;
                        }
                        let chip = Rect::from_min_size(
                            pos2(right - widths[at], middle - 13.0),
                            vec2(widths[at], 26.0),
                        );
                        let hit = ink.interact(ui, chip.intersect(area), id.with(at), Sense::click());
                        if hit.clicked() {
                            chosen = Some((index, if fits { at } else { (at + 1) % names.len() }));
                        }
                        if is_current {
                            ink.frame(chip, 7, self.theme.key_fill, self.theme.accent.gamma_multiply(0.6));
                        } else if hit.hovered() || !fits {
                            ink.fill(chip, 7, self.theme.key_fill);
                        }
                        let color = if is_current { self.theme.text } else { self.theme.muted };
                        self.text.write(
                            ink,
                            chip.center(),
                            Side::Middle,
                            &tr(name),
                            Style::new(13.0, color),
                            220.0,
                            None,
                        );
                        right -= widths[at] + 4.0;
                    }
                }
                Control::Switch(is_on) => {
                    draw_switch(ink, &self.theme, pos2(right, middle), *is_on);
                    right -= 36.0;
                    if response.clicked() {
                        chosen = Some((index, 0));
                    }
                }
                Control::File(file) => {
                    let (left, clicked) =
                        self.button(ui, ink, pos2(right, middle), "Choose…", Weight::Plain, field.key);
                    right = left - 10.0;
                    if clicked && !is_running {
                        *act = Some(Act::Pick(field.key));
                    }
                    if let Some(file) = file {
                        let (name, _) = as_shown(&name_of(file), true, &[]);
                        let style = Style::new(13.0, self.theme.muted);
                        right -=
                            self.text.write(ink, pos2(right, middle), Side::End, &name, style, 260.0, None);
                    }
                }
                Control::Text(..) | Control::Secret(_) => {
                    let width = (row.width() - 170.0).min(400.0);
                    let frame = Rect::from_min_size(pos2(right - width, middle - 15.0), vec2(width, 30.0));
                    let focused = index == desk.selected && !is_running;
                    let border =
                        if focused { self.theme.accent.gamma_multiply(0.7) } else { self.theme.key_border };
                    ink.frame(frame, 7, self.theme.hover, border);
                    let inner = frame.shrink2(vec2(9.0, 1.0));
                    let hint = if let Control::Text(_, hint) = field.control { hint } else { "" };
                    let secret = matches!(field.control, Control::Secret(_));
                    let id = id.with("text");
                    let look =
                        Look { size: 14.0, color: self.theme.text, hint, focused, secret, code: false, id };
                    if text_field(&mut self.text, &self.theme, ui, ink, inner, &mut desk.edits[index], &look)
                    {
                        desk.selected = index;
                    }
                    right -= width;
                }
            }
            let at = pos2(row.left() + 14.0, middle);
            let style = Style::new(14.0, self.theme.text);
            self.text.write(ink, at, Side::Start, &tr(field.label), style, right - at.x - 12.0, None);
        }
        if let Some((index, at)) = chosen.filter(|_| !is_running) {
            desk.selected = index;
            desk.choose(index, |_, _| at);
        }
        y + 8.0
    }

    fn draw_heading(&mut self, ink: &Ink, area: Rect, y: f32, text: &str) -> f32 {
        let style = Style::new(12.0, self.theme.faint).font(Font::Semibold);
        let at = pos2(area.left() + theme::PADDING, y + 12.0);
        self.text.write(ink, at, Side::Start, &tr(text), style, area.width() - 2.0 * theme::PADDING, None);
        y + 28.0
    }

    /// The files or pages this is about.
    fn draw_content(
        &mut self,
        ui: &Ui,
        ink: &Ink,
        area: Rect,
        y: f32,
        desk: &mut Desk,
        act: &mut Option<Act>,
    ) -> f32 {
        if desk.form.files.is_empty() {
            return self.draw_drop_zone(ui, ink, area, y, desk, act);
        }
        #[cfg(feature = "tool-pdf")]
        if let Job::Pdf(op) = desk.form.job
            && op.shows_pages()
        {
            return self.draw_pages(ui, ink, area, y, desk, op);
        }
        if desk.form.job == Job::Rename {
            return self.draw_plan(ui, ink, area, y, desk);
        }
        self.draw_files(ui, ink, area, y, desk)
    }

    /// Where files can be dropped, when there are none yet.
    fn draw_drop_zone(
        &mut self,
        ui: &Ui,
        ink: &Ink,
        area: Rect,
        y: f32,
        desk: &Desk,
        act: &mut Option<Act>,
    ) -> f32 {
        let height = (area.bottom() - y - 16.0).clamp(130.0, 260.0);
        let zone = Rect::from_min_size(
            pos2(area.left() + theme::PADDING, y),
            vec2(area.width() - 2.0 * theme::PADDING, height),
        );
        let is_over = ui.input(|i| !i.raw.hovered_files.is_empty());
        let hit = ink.interact(ui, zone.intersect(area), ui.scope_id().with("drop zone"), Sense::click());
        let color = if is_over || hit.hovered() { self.theme.accent } else { self.theme.muted };
        ink.fill(zone, 12, color.gamma_multiply(if is_over { 0.14 } else { 0.05 }));
        let real = ink.rect(zone).shrink(0.5);
        let corners =
            [real.left_top(), real.right_top(), real.right_bottom(), real.left_bottom(), real.left_top()];
        let stroke = Stroke::new(1.0, color.gamma_multiply(0.6));
        ink.painter.extend(eframe::egui::Shape::dashed_line(&corners, stroke, 6.0, 5.0));
        ink.symbol(Symbol::Plus, zone.center() - vec2(0.0, 30.0), color);
        let title =
            if desk.form.job.is_single() { "Drop a file here" } else { "Drop files or a folder here" };
        self.write_centered(ink, zone, 0.0, title, Style::new(15.0, self.theme.text).font(Font::Semibold));
        let more = "or click to choose; Ctrl+V adds what was copied in Explorer";
        self.write_centered(ink, zone, 24.0, more, Style::new(13.0, self.theme.muted));
        if hit.clicked() {
            *act = Some(Act::Add);
        }
        y + height
    }

    /// A mark for the kind of file, in its usual color.
    fn draw_kind(&mut self, ink: &Ink, at: Pos2, path: &Path) {
        let color = match kind_of(path) {
            Kind::Pdf => Color32::from_rgb(244, 112, 104),
            Kind::Image => Color32::from_rgb(214, 134, 240),
            Kind::Document => Color32::from_rgb(104, 160, 246),
            _ => self.theme.muted,
        };
        ink.painter.circle_filled(ink.at(at), 4.0, self.theme.readable(color));
    }

    /// One line of a list; returns whether it was clicked.
    pub(crate) fn draw_file(
        &mut self,
        ui: &Ui,
        ink: &Ink,
        row: Rect,
        path: &Path,
        space: f32,
        at: usize,
    ) -> bool {
        let hit = row.intersect(ink.rect(ink.painter.clip_rect()));
        let id = ui.scope_id().with(("file", at));
        let response = ink.interact(ui, hit, id, Sense::click());
        if response.hovered() {
            ink.fill(row.shrink2(vec2(0.0, 1.0)), 8, self.theme.hover);
        }
        let middle = row.center().y;
        self.draw_kind(ink, pos2(row.left() + 16.0, middle), path);
        let left = row.left() + 32.0;
        let (name, _) = as_shown(&name_of(path), true, &[]);
        let style = Style::new(14.0, self.theme.text);
        let used = self.text.write(ink, pos2(left, middle), Side::Start, &name, style, space * 0.65, None);
        if let Some(folder) = path.parent() {
            let (folder, _) = as_shown(&folder.to_string_lossy(), true, &[]);
            let style = Style::new(12.0, self.theme.faint);
            let at = pos2(left + used + 12.0, middle + 0.5);
            self.text.write(ink, at, Side::Start, &folder, style, space - used - 50.0, None);
        }
        response.clicked()
    }

    fn draw_files(&mut self, ui: &Ui, ink: &Ink, area: Rect, y: f32, desk: &mut Desk) -> f32 {
        let is_ordered = desk.form.job.is_ordered() && desk.form.files.len() > 1;
        let title = if is_ordered { "Files, in this order; drag to change it" } else { "Files" };
        let mut y = self.draw_heading(ink, area, y, title);
        let start = y;
        let (mut remove, mut swap) = (None, None);
        for (index, file) in desk.form.files.clone().iter().enumerate() {
            let row = Rect::from_min_size(pos2(area.left() + 8.0, y), vec2(area.width() - 16.0, FILE));
            y += FILE;
            if !row.intersects(area) {
                continue;
            }
            let hit = row.intersect(area);
            if is_ordered {
                // Below the buttons, but it still gets the drag.
                let id = ui.scope_id().with(("drag file", index));
                if ink.interact(ui, hit, id, Sense::drag()).drag_started() && !desk.is_running() {
                    desk.dragged = Some(index);
                }
            }
            if desk.dragged == Some(index) {
                ink.fill(row.shrink2(vec2(0.0, 1.0)), 8, self.theme.selected);
            }
            self.draw_file(ui, ink, row, file, row.width() - 130.0, index);
            let button = |n: f32| pos2(row.right() - 18.0 - n * 28.0, row.center().y);
            if area.contains(button(0.0)) {
                if self.row_button(ui, ink, button(0.0), Symbol::Cross, "Remove from the list", index) {
                    remove = Some(index);
                }
                if is_ordered && self.row_button(ui, ink, button(1.0), Symbol::Down, "Move down", index) {
                    swap = Some((index, index + 1));
                }
                if is_ordered && self.row_button(ui, ink, button(2.0), Symbol::Up, "Move up", index) {
                    swap = Some((index, index.wrapping_sub(1)));
                }
            }
        }
        if let Some(dragged) = desk.dragged
            && let Some(pointer) = ui.input(|i| i.pointer.latest_pos())
        {
            ui.ctx().set_cursor_icon(eframe::egui::CursorIcon::Grabbing);
            let to = ((pointer.y - start) / FILE).max(0.0) as usize;
            let to = to.min(desk.form.files.len() - 1);
            if to != dragged {
                let file = desk.form.files.remove(dragged);
                desk.form.files.insert(to, file);
                desk.dragged = Some(to);
                desk.changed();
            }
        }
        if desk.is_running() {
            return y;
        }
        if let Some((from, to)) = swap.filter(|(_, to)| *to < desk.form.files.len()) {
            desk.form.files.swap(from, to);
            desk.changed();
        }
        if let Some(index) = remove {
            desk.form.files.remove(index);
            desk.changed();
        }
        y
    }

    /// A [`Self::symbol_button`] that exists once per row.
    pub(crate) fn row_button(
        &mut self,
        ui: &Ui,
        ink: &Ink,
        at: Pos2,
        symbol: Symbol,
        tip: &'static str,
        row: usize,
    ) -> bool {
        let area = Rect::from_center_size(at, vec2(26.0, 26.0));
        let response = ink.interact(ui, area, ui.scope_id().with((tip, row)), Sense::click());
        if response.hovered() {
            self.tip = Some(tip);
            ink.fill(area, 7, self.theme.key_fill);
        }
        let color = if response.hovered() { self.theme.text } else { self.theme.faint };
        ink.symbol(symbol, at, color);
        response.clicked()
    }

    /// Old and new names side by side.
    fn draw_plan(&mut self, ui: &Ui, ink: &Ink, area: Rect, y: f32, desk: &mut Desk) -> f32 {
        let changes = desk.plan.iter().filter(|s| s.is_change()).count();
        let problems = desk.plan.iter().filter(|s| s.problem.is_some()).count();
        let title = match (problems, changes) {
            (0, 0) => "No name changes yet".into(),
            (0, _) => format!("{changes} of {} names change", desk.plan.len()),
            _ => format!("{problems} names have a problem, so nothing can be renamed yet"),
        };
        let mut y = self.draw_heading(ink, area, y, &title);
        let mut remove = None;
        let arrow = if ink.is_mirrored() { "←" } else { "→" };
        for (index, step) in desk.plan.iter().enumerate() {
            let row = Rect::from_min_size(pos2(area.left() + 8.0, y), vec2(area.width() - 16.0, FILE));
            y += FILE;
            if !row.intersects(area) {
                continue;
            }
            let middle = row.center().y;
            let half = (row.width() - 90.0) / 2.0;
            let (old, _) = as_shown(&name_of(&step.from), true, &[]);
            let style = Style::new(13.5, self.theme.muted);
            self.text.write(ink, pos2(row.left() + 14.0, middle), Side::Start, &old, style, half, None);
            let center = row.left() + 14.0 + half + 18.0;
            if step.is_change() || step.problem.is_some() {
                let style = Style::new(13.0, self.theme.faint);
                self.text.write(ink, pos2(center, middle), Side::Middle, arrow, style, 24.0, None);
                let (new, _) = as_shown(&step.name, true, &[]);
                let color = if step.problem.is_some() { self.theme.danger } else { self.theme.text };
                let style = Style::new(13.5, color);
                let at = pos2(center + 18.0, middle);
                let space = if step.problem.is_some() { half * 0.5 } else { half };
                let used = self.text.write(ink, at, Side::Start, &new, style, space, None);
                if let Some(problem) = step.problem {
                    let style = Style::new(12.0, self.theme.danger);
                    let at = pos2(at.x + used + 10.0, middle);
                    self.text.write(ink, at, Side::Start, &tr(problem), style, half - used - 10.0, None);
                }
            }
            let at = pos2(row.right() - 18.0, middle);
            if area.contains(at) && self.row_button(ui, ink, at, Symbol::Cross, "Remove from the list", index)
            {
                remove = Some(step.from.clone());
            }
        }
        if let Some(path) = remove.filter(|_| !desk.is_running()) {
            desk.form.files.retain(|f| *f != path);
            desk.changed();
        }
        y
    }

    /// What a finished job has made.
    fn draw_outputs(
        &mut self,
        ui: &Ui,
        ink: &Ink,
        area: Rect,
        y: f32,
        desk: &Desk,
        act: &mut Option<Act>,
    ) -> f32 {
        let State::Done(done) = &desk.state else { return y };
        let mut y = self.draw_heading(ink, area, y, "Result; click to open");
        for (index, path) in done.outputs.iter().enumerate() {
            let row = Rect::from_min_size(pos2(area.left() + 8.0, y), vec2(area.width() - 16.0, FILE));
            y += FILE;
            if row.intersects(area) && self.draw_file(ui, ink, row, path, row.width() - 40.0, index) {
                *act = Some(Act::Open(path.clone()));
            }
        }
        y
    }
}

#[cfg(feature = "tool-pdf")]
mod sheets {
    use core_engine::desk::pdf::{self, Op, parse_pages, write_pages};
    use core_engine::desk::{Sheet, Spot};
    use eframe::egui::Shape;
    use eframe::egui::epaint::{Mesh, Vertex};

    use super::*;
    use crate::pages::Pages;

    impl Launcher {
        pub(super) fn draw_pages(
            &mut self,
            ui: &Ui,
            ink: &Ink,
            area: Rect,
            y: f32,
            desk: &mut Desk,
            op: Op,
        ) -> f32 {
            let file = desk.form.files[0].clone();
            if desk.pages.as_ref().is_none_or(|p| p.path != file) {
                desk.pages = Some(Pages::open(&file, ui.ctx()));
                desk.current = 0;
            }
            // Taken out, because the drawing changes other parts of the page.
            let Some(mut pages) = desk.pages.take() else { return y };
            let was_open = pages.sizes.is_some();
            pages.receive(ui.ctx());
            let count = pages.count();
            if !was_open && count > 0 {
                if desk.form.sheets.is_empty() {
                    desk.form.sheets = (0..count).map(|page| Sheet { page, turn: 0 }).collect();
                }
                if op == Op::Sign {
                    desk.current = count - 1;
                }
            }
            desk.current = desk.current.min(count.saturating_sub(1));
            let (name, _) = as_shown(&name_of(&file), true, &[]);
            let title = match count {
                0 => name,
                1 => format!("{name} · 1 page"),
                _ => format!("{name} · {count} pages"),
            };
            let end = match &pages.sizes {
                None => {
                    let y = self.draw_heading(ink, area, y, &title);
                    let zone = Rect::from_min_size(pos2(area.left(), y), vec2(area.width(), 60.0));
                    self.write_centered(ink, zone, 0.0, "Loading…", Style::new(13.0, self.theme.muted));
                    y + 60.0
                }
                Some(Err(problem)) => {
                    let problem = problem.clone();
                    let y = self.draw_heading(ink, area, y, &title);
                    let zone = Rect::from_min_size(pos2(area.left(), y), vec2(area.width(), 60.0));
                    self.write_centered(ink, zone, 0.0, &problem, Style::new(14.0, self.theme.danger));
                    y + 60.0
                }
                Some(Ok(_)) if op == Op::Sign => {
                    self.draw_signing(ui, ink, area, y, desk, &mut pages, &title)
                }
                Some(Ok(_)) => {
                    let y = self.draw_heading(ink, area, y, &title);
                    self.draw_grid(ui, ink, area, y, desk, &mut pages, op)
                }
            };
            desk.pages = Some(pages);
            end
        }

        #[expect(clippy::too_many_arguments)]
        fn draw_grid(
            &mut self,
            ui: &Ui,
            ink: &Ink,
            area: Rect,
            top: f32,
            desk: &mut Desk,
            pages: &mut Pages,
            op: Op,
        ) -> f32 {
            let is_organize = op == Op::Organize;
            let is_running = desk.is_running();
            let count = pages.count();
            let sheets: Vec<Sheet> = if is_organize {
                desk.form.sheets.clone()
            } else {
                (0..count).map(|page| Sheet { page, turn: 0 }).collect()
            };
            let space = area.width() - 2.0 * theme::PADDING;
            let columns = (space / CELL.x).floor().max(1.0) as usize;
            let left = area.left() + theme::PADDING + (space - columns as f32 * CELL.x) / 2.0;
            let place = |at: usize| {
                let corner = vec2((at % columns) as f32 * CELL.x, (at / columns) as f32 * CELL.y);
                Rect::from_min_size(pos2(left, top) + corner, CELL).shrink(4.0)
            };
            let picks = matches!(op, Op::Extract | Op::Delete);
            let chosen = if picks {
                parse_pages(desk.form.text("pages"), count).unwrap_or_default()
            } else {
                Vec::new()
            };
            let scale = ink.painter.pixels_per_point();
            let width = ((CELL.x - 24.0) * scale) as u32;
            let (mut toggle, mut turn, mut remove) = (None, None, None);
            for (at, sheet) in sheets.iter().enumerate() {
                let cell = place(at);
                if !cell.intersects(area) {
                    continue;
                }
                let is_chosen = chosen.contains(&sheet.page);
                let sense = if is_organize { Sense::click_and_drag() } else { Sense::click() };
                let hit = ink.interact(ui, cell.intersect(area), ui.scope_id().with(("page", at)), sense);
                if hit.drag_started() && !is_running {
                    desk.dragged = Some(at);
                    desk.current = at as u32;
                }
                if hit.clicked() {
                    desk.current = at as u32;
                    toggle = Some(sheet.page);
                }
                let is_current = is_organize && desk.current as usize == at;
                if is_chosen || is_current || desk.dragged == Some(at) {
                    ink.fill(cell, 9, self.theme.selected);
                } else if hit.hovered() && (picks || is_organize) {
                    ink.fill(cell, 9, self.theme.hover);
                }
                let frame = Rect::from_min_max(cell.min + vec2(8.0, 8.0), cell.max - vec2(8.0, 30.0));
                let size = pages.sizes().get(sheet.page as usize).copied().unwrap_or((1.0, 1.4));
                let texture = pages.texture(sheet.page, width);
                let shown = draw_sheet(ink, frame, size, sheet.turn, texture);
                if is_chosen {
                    let color = if op == Op::Delete { self.theme.danger } else { self.theme.accent };
                    let stroke = Stroke::new(2.0, color);
                    ink.painter.rect_stroke(shown, 2, stroke, eframe::egui::StrokeKind::Outside);
                    if op == Op::Delete {
                        ink.painter.rect_filled(shown, 2, color.gamma_multiply(0.18));
                    }
                }
                let line = cell.bottom() - 14.0;
                let style = Style::new(12.0, if is_chosen { self.theme.text } else { self.theme.muted });
                let number = (sheet.page + 1).to_string();
                self.text.write(ink, pos2(cell.center().x, line), Side::Middle, &number, style, 60.0, None);
                if is_organize && line + 13.0 < area.bottom() && line - 13.0 > area.top() {
                    if self.row_button(ui, ink, pos2(cell.left() + 20.0, line), Symbol::Turn, "Turn", at) {
                        turn = Some(at);
                    }
                    let end = pos2(cell.right() - 20.0, line);
                    if self.row_button(ui, ink, end, Symbol::Cross, "Remove the page", at) {
                        remove = Some(at);
                    }
                }
            }
            if let Some(dragged) = desk.dragged
                && let Some(pointer) = ui.input(|i| i.pointer.latest_pos())
            {
                ui.ctx().set_cursor_icon(eframe::egui::CursorIcon::Grabbing);
                let at = ink.at(pointer) - pos2(left, top);
                let column = (at.x / CELL.x).clamp(0.0, columns as f32 - 1.0) as usize;
                let to = ((at.y / CELL.y).max(0.0) as usize * columns + column).min(sheets.len() - 1);
                if to != dragged {
                    let sheet = desk.form.sheets.remove(dragged);
                    desk.form.sheets.insert(to, sheet);
                    desk.dragged = Some(to);
                    desk.current = to as u32;
                    desk.changed();
                }
            }
            if !is_running {
                if let Some(page) = toggle.filter(|_| picks) {
                    let mut chosen = chosen;
                    match chosen.iter().position(|p| *p == page) {
                        Some(at) => drop(chosen.remove(at)),
                        None => chosen.push(page),
                    }
                    desk.set_edit("pages", &write_pages(&chosen));
                    desk.changed();
                }
                if let Some(at) = turn {
                    desk.form.sheets[at].turn = (desk.form.sheets[at].turn + 1) % 4;
                    desk.changed();
                }
                if let Some(at) = remove {
                    desk.form.sheets.remove(at);
                    desk.changed();
                }
            }
            top + sheets.len().div_ceil(columns) as f32 * CELL.y
        }

        /// One large page; a click puts the signature there.
        #[expect(clippy::too_many_arguments)]
        fn draw_signing(
            &mut self,
            ui: &Ui,
            ink: &Ink,
            area: Rect,
            y: f32,
            desk: &mut Desk,
            pages: &mut Pages,
            title: &str,
        ) -> f32 {
            self.prepare_seal(desk, ui.ctx());
            let count = pages.count();
            let hint = match &desk.seal {
                None => "Choose a picture of your signature, or a photo of it on white paper".to_owned(),
                Some((_, Seal::Loading)) => "Loading…".into(),
                Some((_, Seal::Failed(problem))) => problem.clone(),
                Some(_) => "Click the place on the page, or drag it there".into(),
            };
            if desk.form.spot.is_none() && matches!(desk.seal, Some((_, Seal::Ready(_)))) {
                let usual = pdf::usual_spot(count);
                desk.form.spot = Some(Spot { page: desk.current, ..usual });
            }
            let line = y + 12.0;
            let mut right = area.right() - theme::PADDING;
            if count > 1 && area.contains(pos2(area.center().x, line)) {
                let next = pos2(right - 12.0, line);
                // Up and down, because pages are below each other.
                if self.row_button(ui, ink, next, Symbol::Down, "Next page", 0) {
                    desk.current = (desk.current + 1).min(count - 1);
                }
                if self.row_button(ui, ink, next - vec2(28.0, 0.0), Symbol::Up, "Previous page", 0) {
                    desk.current = desk.current.saturating_sub(1);
                }
                let label = format!("Page {} of {count}", desk.current + 1);
                let style = Style::new(12.5, self.theme.muted);
                let at = pos2(next.x - 48.0, line);
                right = at.x - self.text.write(ink, at, Side::End, &tr(&label), style, 200.0, None) - 12.0;
            }
            let hint = format!("{} · {}", tr(&hint), tr(title));
            let style = Style::new(12.5, self.theme.muted);
            let at = pos2(area.left() + theme::PADDING, line);
            self.text.write(ink, at, Side::Start, &sanitize(&hint), style, right - at.x, None);

            let top = y + 32.0;
            let height = (area.bottom() - top - 12.0).max(420.0);
            let frame = Rect::from_min_size(
                pos2(area.left() + theme::PADDING, top),
                vec2(area.width() - 2.0 * theme::PADDING, height),
            );
            let size = pages.sizes().get(desk.current as usize).copied().unwrap_or((1.0, 1.4));
            let fit = (frame.width() / size.0).min(frame.height() / size.1);
            // In steps, or every change of the window would draw it again.
            let pixels = (size.0 * fit * ink.painter.pixels_per_point()) as u32;
            let texture = pages.texture(desk.current, pixels.next_multiple_of(200));
            let shown = draw_sheet(ink, frame, size, 0, texture);
            let id = ui.scope_id().with("place");
            let hit = ui.interact(shown.intersect(ink.painter.clip_rect()), id, Sense::click_and_drag());
            let Some((_, Seal::Ready(seal))) = &desk.seal else { return top + height };
            if hit.hovered() {
                ui.ctx().set_cursor_icon(eframe::egui::CursorIcon::Crosshair);
            }
            if let Some(at) =
                hit.interact_pointer_pos().filter(|_| matches!(desk.state, State::Ready | State::Failed(_)))
            {
                let part = (at - shown.min) / shown.size();
                let spot = Spot { page: desk.current, x: part.x.clamp(0.0, 1.0), y: part.y.clamp(0.0, 1.0) };
                desk.form.spot = Some(spot);
            }
            let is_here = |s: &Spot| s.page == desk.current || desk.form.is_on("all");
            if let Some(spot) = desk.form.spot.filter(is_here) {
                let [w, h] = seal.resolution().map(|s| s as f32);
                let part = pdf::WIDTHS[desk.form.choice("size").min(2)];
                let [x, y, w, h] = pdf::placement(spot, part, h / w, shown.width(), shown.height());
                let place = Rect::from_min_size(shown.min + vec2(x, y), vec2(w, h));
                let whole = Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0));
                ink.painter.image(seal.id(), place, whole, Color32::WHITE);
                let stroke = Stroke::new(1.0, self.theme.accent);
                ink.painter.rect_stroke(place, 2, stroke, eframe::egui::StrokeKind::Outside);
            }
            top + height
        }
    }

    /// A page as large as it fits, turned by quarters. Returns its real place.
    fn draw_sheet(
        ink: &Ink,
        frame: Rect,
        size: (f32, f32),
        turn: u8,
        texture: Option<eframe::egui::TextureId>,
    ) -> Rect {
        let size = if turn % 2 == 0 { vec2(size.0, size.1) } else { vec2(size.1, size.0) };
        let fit = (frame.width() / size.x).min(frame.height() / size.y);
        let place = Rect::from_center_size(ink.rect(frame).center(), size * fit);
        ink.painter.rect_filled(place, 2, Color32::WHITE);
        if let Some(texture) = texture {
            let corners = [place.left_top(), place.right_top(), place.right_bottom(), place.left_bottom()];
            let picture = [pos2(0.0, 0.0), pos2(1.0, 0.0), pos2(1.0, 1.0), pos2(0.0, 1.0)];
            let mut mesh = Mesh::with_texture(texture);
            for (at, corner) in corners.into_iter().enumerate() {
                let uv = picture[(at + 4 - usize::from(turn % 4)) % 4];
                mesh.vertices.push(Vertex { pos: corner, uv, color: Color32::WHITE });
            }
            mesh.indices = vec![0, 1, 2, 0, 2, 3];
            ink.painter.add(Shape::mesh(mesh));
        }
        let edge = Stroke::new(1.0, Color32::from_black_alpha(60));
        ink.painter.rect_stroke(place, 2, edge, eframe::egui::StrokeKind::Outside);
        place
    }
}
