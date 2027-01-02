//! Drawing. Everything is painted directly; the only widgets are hit areas.

use std::borrow::Cow;
use std::time::Duration;

use core_engine::actions::Action;
use core_engine::filters::Kind;
use core_engine::index::service::{Status, Updates};
use core_engine::toolbox::{Effect, Picture, Tone};
use eframe::egui::{
    self, Align2, Color32, FontId, Painter, Pos2, Rect, Sense, Shape, Stroke, StrokeKind, Ui, pos2, vec2,
};

use crate::app::{Launcher, Mode};
use crate::desk::Page;
use crate::edit::Edit;
use crate::i18n::{is_arabic, tr};
use crate::ink::{Ink, Side, Symbol};
use crate::search::{Item, Row, Scope};
use crate::text::{Font, Highlight, Style, TextEngine, is_rtl_char, sanitize};
use crate::theme::{self, Theme};

const MENU_ROW: f32 = 38.0;
/// Space for a QR code below its row.
const PICTURE: f32 = 292.0;
const NOTICE_TIME: Duration = Duration::from_secs(3);
/// Keeps names and paths left-to-right even when they begin with Arabic.
const LTR_MARK: char = '\u{200E}';

/// Animated values. With reduced motion they jump straight to their target.
#[derive(Default)]
pub struct Motion {
    enabled: bool,
    selection: Option<f32>,
    scroll: f32,
    /// Extra scrolling by mouse wheel, until the selection moves again.
    followed: Option<(usize, usize)>,
    scroll_target: f32,
    menu_scroll: f32,
    /// The menu entry that was last scrolled into view.
    menu_followed: Option<usize>,
}

impl Motion {
    pub fn enable(&mut self, enabled: bool) {
        self.enabled = enabled;
    }

    /// Move `current` towards `target`; true while it is still moving.
    fn approach(enabled: bool, current: &mut f32, target: f32, dt: f32) -> bool {
        let distance = target - *current;
        if !enabled || distance.abs() < 0.5 {
            *current = target;
            return false;
        }
        *current += distance * (1.0 - (-dt * 24.0).exp());
        true
    }
}

impl Launcher {
    pub(crate) fn draw(&mut self, ui: &mut Ui) {
        let ctx = ui.ctx().clone();
        self.text.begin_frame();
        self.icons.receive(&ctx);
        self.tip = None;
        let dt = ctx.input(|i| i.stable_dt).min(0.05);
        let mut moving = false;
        if self.menu.is_none() {
            self.motion.menu_followed = None;
            self.motion.menu_scroll = 0.0;
        }
        let panel = ctx.content_rect();
        let ink = Ink::new(ui.painter().with_clip_rect(panel), panel, is_arabic());
        ink.fill(panel, 0, self.theme.panel);
        let footer = Rect::from_min_max(pos2(panel.left(), panel.bottom() - theme::FOOTER_HEIGHT), panel.max);
        let hairline = |y: f32, theme: &Theme| {
            ink.painter.hline(panel.x_range().shrink(1.0), y, Stroke::new(1.0, theme.hairline));
        };

        let search = Rect::from_min_size(panel.min, vec2(panel.width(), theme::SEARCH_HEIGHT));
        let body = Rect::from_min_max(search.left_bottom(), footer.right_top());
        #[cfg(feature = "tool-net-live")]
        self.measure_speed();
        // The other pages have their buttons beside the speed.
        let beside = self.draw_page_speed(ui, &ink, search);
        if self.page() != Page::Search {
            moving |= self.draw_page(ui, &ink, beside, body);
            hairline(search.bottom(), &self.theme);
        } else if self.settings.is_some() && self.confirm.is_none() {
            self.draw_settings(
                ui,
                &ink,
                beside,
                Rect::from_min_max(search.left_bottom(), footer.right_top()),
            );
            hairline(search.bottom(), &self.theme);
        } else {
            let bar_height = if self.scope == Scope::Folder { theme::FOLDER_HEIGHT } else { 0.0 };
            self.draw_search(ui, &ink, search);
            let scopes = Rect::from_min_size(search.left_bottom(), vec2(panel.width(), theme::SCOPES_HEIGHT));
            self.draw_scopes(ui, &ink, scopes);
            let bar = Rect::from_min_size(scopes.left_bottom(), vec2(panel.width(), bar_height));
            if self.scope == Scope::Folder {
                self.draw_folder_bar(ui, &ink, bar);
            }
            hairline(bar.bottom(), &self.theme);

            let list = Rect::from_min_max(bar.left_bottom(), footer.right_top());
            if self.confirm.is_some() {
                self.draw_confirm(ui, &ink, list);
            } else if self.menu.is_some() {
                self.draw_menu(ui, &ink, list);
            } else if self.sections.is_empty() {
                self.draw_empty(&ink, list);
            } else {
                let (list, pane) = self.divide(list);
                moving |= self.draw_list(ui, &ink, list, dt);
                if let Some(pane) = pane {
                    self.draw_preview(ui, &ink, pane);
                }
            }
        }
        hairline(footer.top(), &self.theme);
        self.draw_footer(&ink, footer);

        if moving {
            ctx.request_repaint();
        }
    }

    /// The speed at the end of the top of a page; returns what is left of it.
    fn draw_page_speed(&mut self, ui: &Ui, ink: &Ink, top: Rect) -> Rect {
        #[cfg(feature = "tool-net-live")]
        {
            let is_page = match self.page() {
                Page::Search => self.settings.is_some() && self.confirm.is_none(),
                page => page != Page::Speed,
            };
            if is_page {
                let end = pos2(top.right() - theme::PADDING, top.center().y);
                let used = self.draw_small_speed(ui, ink, end, top.width() >= theme::PREVIEW_FROM);
                return top.with_max_x(top.right() - used);
            }
        }
        #[cfg(not(feature = "tool-net-live"))]
        let _ = (ui, ink);
        top
    }

    pub(crate) fn picture(&self) -> Option<&Picture> {
        self.tool.as_ref()?.output.as_ref()?.picture.as_ref()
    }

    /// A small button with a symbol; true when clicked.
    pub(crate) fn symbol_button(
        &mut self,
        ui: &Ui,
        ink: &Ink,
        center: Pos2,
        symbol: Symbol,
        is_on: bool,
        tip: &'static str,
    ) -> bool {
        let area = Rect::from_center_size(center, vec2(28.0, 26.0));
        let response = ink.interact(ui, area, ui.scope_id().with(tip), Sense::click());
        if response.hovered() {
            self.tip = Some(tip);
        }
        if is_on {
            ink.fill(area, 7, self.theme.selected);
        } else if response.hovered() {
            ink.fill(area, 7, self.theme.key_fill);
        }
        let color = match (is_on, response.hovered()) {
            (true, _) => self.theme.accent,
            (_, true) => self.theme.text,
            _ => self.theme.muted,
        };
        ink.symbol(symbol, center, color);
        response.clicked()
    }

    fn draw_search(&mut self, ui: &Ui, ink: &Ink, rect: Rect) {
        let middle = rect.center().y;
        ink.symbol(Symbol::Search, pos2(rect.left() + theme::PADDING + 8.0, middle), self.theme.muted);

        let mut right = rect.right() - theme::PADDING - 6.0;
        if self.symbol_button(ui, ink, pos2(right, middle), Symbol::Clock, false, "Earlier searches (Ctrl+H)")
        {
            self.open_past();
        }
        right -= 30.0;
        if !self.edit.text().is_empty() {
            if self.symbol_button(ui, ink, pos2(right, middle), Symbol::Cross, false, "Clear the text") {
                self.leave_path();
                self.clear_text();
            }
            right -= 30.0;
        }
        // In a narrow window the categories leave no room for it.
        #[cfg(feature = "tool-net-live")]
        if rect.width() < theme::PREVIEW_FROM {
            right -= self.draw_small_speed(ui, ink, pos2(right + 8.0, middle), false);
        }
        let field = Rect::from_min_max(
            pos2(rect.left() + theme::PADDING + 32.0, rect.top()),
            pos2(right + 10.0, rect.bottom()),
        );
        let in_folder = self.scope == Scope::Folder;
        let hint = match in_folder {
            true if self.folder.searches_contents() => "Search inside the files of this folder…",
            true => "Search in this folder…",
            false => "Search files, apps, settings, or calculate…",
        };
        if self.draw_field(ui, ink, field, 20.0, hint, false) {
            self.leave_path();
        }
    }

    /// The search text or the folder path; true when it was clicked without
    /// having the focus.
    fn draw_field(&mut self, ui: &Ui, ink: &Ink, field: Rect, size: f32, hint: &str, is_path: bool) -> bool {
        let focused = is_path == (self.scope == Scope::Folder && self.folder.on_path);
        let edit = if is_path { &mut self.folder.path } else { &mut self.edit };
        let color = if is_path && !focused { self.theme.muted } else { self.theme.text };
        let id = ui.scope_id().with(("field", is_path));
        let look = Look { size, color, hint, focused, secret: false, code: false, id };
        text_field(&mut self.text, &self.theme, ui, ink, field, edit, &look)
    }

    /// Where to search, and the filters.
    fn draw_folder_bar(&mut self, ui: &Ui, ink: &Ink, rect: Rect) {
        let focused = self.folder.on_path;
        let frame = Rect::from_min_size(
            rect.min + vec2(theme::PADDING - 6.0, 2.0),
            vec2(rect.width() - 2.0 * theme::PADDING + 12.0, 34.0),
        );
        let border = if focused { self.theme.accent.gamma_multiply(0.6) } else { self.theme.key_border };
        ink.frame(frame, 8, self.theme.hover, border);
        let icon = Rect::from_center_size(pos2(frame.left() + 19.0, frame.center().y), vec2(28.0, 28.0));
        draw_folder_outline(&ink.painter, ink.rect(icon), self.theme.warning);
        let mut end = frame.right() - 10.0;
        let mut chosen = None;
        if let Some(button) = self.folder.index_button() {
            let style = Style::new(12.5, if button.active { self.theme.text } else { self.theme.muted });
            let label = sanitize(&tr(&button.label));
            let width = self.text.width(&ink.painter, &label, style, 220.0) + 18.0;
            let right = frame.right() - 5.0;
            let chip =
                Rect::from_min_max(pos2(right - width, frame.top() + 5.0), pos2(right, frame.bottom() - 5.0));
            end = chip.left() - 8.0;
            let response = ink.interact(ui, chip, ui.scope_id().with("index"), Sense::click());
            let fill = if response.hovered() { self.theme.selected } else { self.theme.key_fill };
            let border = self.theme.accent.gamma_multiply(if button.active { 0.5 } else { 0.25 });
            ink.frame(chip, 7, fill, border);
            self.text.write(ink, chip.center(), Side::Middle, &label, style, 220.0, None);
            if response.clicked() {
                chosen = Some(button.setting);
            }
        }
        if self.folder.is_indexing() {
            ui.ctx().request_repaint_after(std::time::Duration::from_millis(250));
        }
        let field = Rect::from_min_max(pos2(frame.left() + 38.0, frame.top()), pos2(end, frame.bottom()));
        let hint = "Which folder?  D:\\Work   \\\\server\\share   or part of its name";
        if self.draw_field(ui, ink, field, 14.5, hint, true) {
            return self.edit_path();
        }

        let mut x = frame.left();
        let middle = frame.bottom() + 20.0;
        for (index, button) in self.folder.buttons(self.edit.text()).into_iter().enumerate() {
            let color = if button.active { self.theme.text } else { self.theme.muted };
            let style = Style::new(12.5, color);
            let label = sanitize(&tr(&button.label));
            let width = self.text.width(&ink.painter, &label, style, 150.0);
            let chip = Rect::from_min_size(pos2(x, middle - 12.0), vec2(width + 18.0, 24.0));
            let id = ui.scope_id().with(("filter", index));
            let response = ink.interact(ui, chip, id, Sense::click());
            if button.active {
                ink.frame(chip, 7, self.theme.selected, self.theme.accent.gamma_multiply(0.5));
            } else {
                let fill = if response.hovered() { self.theme.key_fill } else { self.theme.hover };
                ink.frame(chip, 7, fill, self.theme.key_border);
            }
            self.text.write(ink, chip.center(), Side::Middle, &label, style, 150.0, None);
            if response.clicked() {
                chosen = Some(button.setting);
            }
            x = chip.right() + 6.0;
        }
        if let Some(setting) = chosen {
            self.set_filter(setting);
        }
    }

    fn draw_scopes(&mut self, ui: &Ui, ink: &Ink, rect: Rect) {
        let mut x = rect.left() + theme::PADDING - 8.0;
        let middle = rect.top() + 14.0;
        let mut chosen = None;
        for scope in Scope::ALL {
            let active = scope == self.scope;
            let style = Style::new(12.5, if active { self.theme.text } else { self.theme.muted });
            let label = tr(scope.label());
            let width = self.text.width(&ink.painter, &label, style, 200.0);
            let chip = Rect::from_min_size(pos2(x, middle - 12.0), vec2(width + 16.0, 24.0));
            let response = ink.interact(ui, chip, ui.scope_id().with(scope.label()), Sense::click());
            if active {
                ink.frame(chip, 7, self.theme.key_fill, self.theme.key_border);
            } else if response.hovered() {
                ink.fill(chip, 7, self.theme.hover);
            }
            self.text.write(ink, chip.center(), Side::Middle, &label, style, 200.0, None);
            if response.clicked() {
                chosen = Some(scope);
            }
            x = chip.right() + 1.0;
        }
        let at = |n: f32| pos2(rect.right() - theme::PADDING - 6.0 - n * 30.0, middle);
        if self.symbol_button(ui, ink, at(0.0), Symbol::Gear, false, "Settings (Ctrl+,)") {
            self.perform(ui.ctx(), Action::Preferences);
        }
        let tip = "Keep the window open and on top (Ctrl+T)";
        if self.symbol_button(ui, ink, at(1.0), Symbol::Pin, self.pinned, tip) {
            self.toggle_window_pin();
        }
        if self.symbol_button(ui, ink, at(2.0), Symbol::Pane, self.config.preview, "Preview (Ctrl+E)") {
            self.toggle_preview(ui.ctx());
        }
        #[cfg(feature = "tool-net-live")]
        if rect.width() >= theme::PREVIEW_FROM {
            let end = at(2.0) - vec2(24.0, 0.0);
            let with_graph = end.x - x > 220.0;
            self.draw_small_speed(ui, ink, end, with_graph);
        }
        if let Some(scope) = chosen {
            self.set_scope(scope);
        }
    }

    fn draw_list(&mut self, ui: &Ui, ink: &Ink, rect: Rect, dt: f32) -> bool {
        // Positions of rows within the scrolled content.
        let mut tops = Vec::new();
        let mut headers = Vec::new();
        let mut y = 0.0;
        for section in &self.sections {
            headers.push((y, section.title));
            y += theme::HEADER_HEIGHT;
            for _ in &section.rows {
                tops.push(y);
                y += theme::ROW_HEIGHT;
            }
        }
        let content = y + if self.picture().is_some() { PICTURE } else { 0.0 } + 8.0;

        let furthest = (content - rect.height()).max(0.0);
        let wheel = wheel_over(ui, ink.rect(rect));
        let motion = &mut self.motion;
        motion.scroll_target -= wheel;
        let selected_top = tops.get(self.selected).copied().unwrap_or(0.0);
        if motion.followed != Some((self.selected, tops.len())) {
            motion.followed = Some((self.selected, tops.len()));
            // Reveal the section header as well when moving up to a first row.
            let top = if self.selected == 0 { 0.0 } else { selected_top - theme::HEADER_HEIGHT };
            let bottom = selected_top + theme::ROW_HEIGHT + 8.0 - rect.height();
            motion.scroll_target = motion.scroll_target.max(bottom).min(top.max(0.0));
        }
        motion.scroll_target = motion.scroll_target.clamp(0.0, furthest);
        let mut moving = Motion::approach(motion.enabled, &mut motion.scroll, motion.scroll_target, dt);
        let highlight = motion.selection.get_or_insert(selected_top);
        moving |= Motion::approach(motion.enabled, highlight, selected_top, dt);
        let (scroll, highlight) = (motion.scroll, *highlight);

        let ink = ink.clip(rect);
        let row_rect = |top: f32| {
            Rect::from_min_size(
                pos2(rect.left() + 8.0, rect.top() + top - scroll),
                vec2(rect.width() - 16.0, theme::ROW_HEIGHT),
            )
        };
        ink.fill(row_rect(highlight).shrink2(vec2(0.0, 1.0)), 9, self.theme.selected);

        let mut clears = false;
        for (top, title) in headers {
            let at = pos2(rect.left() + theme::PADDING, rect.top() + top - scroll + 18.0);
            let style = Style::new(11.5, self.theme.faint).font(Font::Semibold);
            let corrected = self.corrected.as_ref().filter(|_| top == 0.0);
            let space = rect.width() - 2.0 * theme::PADDING;
            let space = if corrected.is_some() { space * 0.5 } else { space };
            let used = self.text.write(&ink, at, Side::Start, &tr(title), style, space, None);
            if matches!(title, "Recent" | "Recent folders") {
                let style = Style::new(12.0, self.theme.muted);
                let label = tr("Remove all");
                let width = self.text.width(&ink.painter, &label, style, 200.0) + 16.0;
                let end = pos2(rect.right() - theme::PADDING + 4.0, at.y);
                let chip = Rect::from_min_max(pos2(end.x - width, end.y - 11.0), pos2(end.x, end.y + 11.0));
                let shown = chip.intersect(rect);
                if shown.height() > 0.0 {
                    let hit = ink.interact(ui, shown, ui.scope_id().with(("clear", title)), Sense::click());
                    if hit.hovered() {
                        ink.fill(chip, 7, self.theme.key_fill);
                    }
                    self.text.write(&ink, chip.center(), Side::Middle, &label, style, 200.0, None);
                    clears |= hit.clicked();
                }
            }
            if let Some(corrected) = corrected {
                let note = format!("Showing results for “{corrected}”");
                let style = Style::new(11.5, self.theme.accent);
                let at = at + vec2(used + 12.0, 0.0);
                self.text.write(&ink, at, Side::Start, &tr(&note), style, space - 12.0, None);
            }
        }

        let pointer_moved = ui.input(|i| i.pointer.delta() != egui::Vec2::ZERO);
        let (mut clicked, mut menu) = (false, false);
        let rows: Vec<Row> = self.rows().cloned().collect();
        for (index, (row, top)) in rows.iter().zip(&tops).enumerate() {
            let area = row_rect(*top);
            let shown = area.intersect(rect);
            if shown.height() <= 0.0 {
                continue;
            }
            let response = ink.interact(ui, shown, ui.scope_id().with(("row", index)), Sense::click());
            // A resting pointer must not steal the selection from the keyboard.
            if response.hovered() && pointer_moved && self.selected != index {
                self.selected = index;
                self.motion.followed = Some((index, tops.len()));
                moving = true;
            }
            if response.clicked() {
                self.selected = index;
                clicked = true;
            }
            if response.secondary_clicked() {
                self.selected = index;
                menu = true;
            }
            self.draw_row(&ink, area, row, index);
        }
        if let Some(picture) = self.picture() {
            let top = rect.top() + y - scroll + 6.0;
            let side = PICTURE - 12.0;
            let place = Rect::from_min_size(pos2(rect.center().x - side / 2.0, top), vec2(side, side));
            draw_picture(&ink.painter, ink.rect(place), picture);
        }
        draw_scrollbar(&ink, rect, scroll, content, self.theme.key_border);
        if clears {
            self.ask_to_clear_recent();
        } else if clicked {
            self.run_selected(ui.ctx(), Mode::Open);
        } else if menu {
            self.open_menu();
        }
        moving
    }

    fn draw_row(&mut self, ink: &Ink, rect: Rect, row: &Row, index: usize) {
        let theme = self.theme.clone();
        let middle = rect.center().y;
        let icon = Rect::from_center_size(pos2(rect.left() + 24.0, middle), vec2(28.0, 28.0));
        let real = match &row.item {
            Item::Hit(hit) => self.icons.of_hit(hit),
            Item::Window(window) => self.icons.of_window(window),
            _ => None,
        };
        match real {
            Some(texture) => {
                let whole = Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0));
                ink.painter.image(texture, ink.rect(icon), whole, Color32::WHITE);
            }
            None => draw_icon(&ink.painter, ink.rect(icon), &row.item, &theme),
        }

        let mut right = rect.right() - 12.0;
        if index < 9 {
            let color = if index == self.selected { theme.muted } else { theme.faint };
            let style = Style::new(11.0, color).font(Font::Mono);
            let label = format!("Ctrl {}", index + 1);
            right -= self.text.write(ink, pos2(right, middle), Side::End, &label, style, 80.0, None) + 14.0;
        }
        if matches!(&row.item, Item::Clip(clip) if clip.pinned) {
            ink.painter.circle_filled(ink.at(pos2(right - 3.0, middle)), 3.5, theme.accent);
            right -= 18.0;
        }

        let left = icon.right() + 12.0;
        let space = right - left;
        // Results and passwords, where 0 and O must look different.
        let is_password =
            matches!(&row.item, Item::Tool { row, .. } if matches!(row.effect, Effect::CopySecret(_)));
        let is_answer = matches!(row.item, Item::Answer(_));
        let style = if is_answer {
            Style::new(18.0, theme.text).font(Font::Mono)
        } else if is_password {
            Style::new(14.5, theme.text).font(Font::Mono)
        } else {
            Style::new(14.5, theme.text)
        };
        // File names and paths have a left-to-right structure whatever their
        // language; clips and snippets are prose and keep their own direction.
        let is_name = matches!(&row.item, Item::Hit(hit) if hit.kind != Kind::App);
        let (own_title, own_detail) = row.is_translated();
        let title = if own_title { tr(&row.title) } else { Cow::Borrowed(&*row.title) };
        let positions = if *title == *row.title { &*row.highlight } else { &[] };
        let (title, positions) = as_shown(&title, is_name, positions);
        let highlight = Highlight { positions: &positions, color: theme.accent };
        let title_space = if row.detail.is_empty() { space } else { space * 0.62 };
        let highlight = (!positions.is_empty()).then_some(highlight);
        let at = pos2(left, middle);
        let used = self.text.write(ink, at, Side::Start, &title, style, title_space, highlight);
        if !row.detail.is_empty() {
            let detail = if own_detail { tr(&row.detail) } else { Cow::Borrowed(&*row.detail) };
            let (detail, _) = as_shown(&detail, is_name, &[]);
            let style = Style::new(12.5, theme.muted);
            let at = pos2(left + used + 12.0, middle + 0.5);
            self.text.write(ink, at, Side::Start, &detail, style, space - used - 12.0, None);
        }
    }

    /// What to say in the "In folder" tab when there are no rows.
    fn nothing_in_folder(&self) -> (&'static str, String) {
        let Some(status) = self.folder.status.as_ref().filter(|_| !self.folder.on_path) else {
            if self.folder.on_path && !self.folder.path.text().is_empty() {
                return ("Press Enter to search there", "Any folder works, also \\\\server\\share".into());
            }
            return ("Searching…", String::new());
        };
        if let Some(problem) = &status.problem {
            return ("This folder cannot be read", problem.clone());
        }
        if status.running {
            let (count, what) = if self.folder.searches_contents() && status.read > 0 {
                (status.read, "files read")
            } else {
                (status.items, "items")
            };
            return ("Searching…", format!("{} {what} so far", grouped(count)));
        }
        if self.folder.searches_contents() {
            return (
                "Not found inside the files",
                "Text, Office and PDF files are read; scanned pages are not".into(),
            );
        }
        ("No results", "Ctrl+F changes the filters, Ctrl+L the folder".into())
    }

    fn draw_empty(&mut self, ink: &Ink, rect: Rect) {
        let (title, detail) = match (self.shared.indexer.status(), self.scope) {
            (_, Scope::Folder) => self.nothing_in_folder(),
            (_, Scope::Clipboard) => ("No clips", "Text you copy appears here".into()),
            (_, Scope::Snippets) => ("No snippets", "Type  ;name=text  in All to save one".into()),
            _ if self.edit.text().trim().is_empty() => ("Type to search", String::new()),
            (Status::Scanning, _) => ("Nothing found yet", "Still indexing your folders".into()),
            _ => ("No results", "Try fewer letters, or press Tab for another category".into()),
        };
        let title_style = Style::new(15.0, self.theme.text).font(Font::Semibold);
        self.write_centered(ink, rect, -11.0, title, title_style);
        self.write_centered(ink, rect, 13.0, &detail, Style::new(13.0, self.theme.muted));
    }

    pub(crate) fn write_centered(&mut self, ink: &Ink, rect: Rect, y: f32, text: &str, style: Style) {
        let space = rect.width() - 2.0 * theme::PADDING;
        let at = rect.center() + vec2(0.0, y);
        self.text.write(ink, at, Side::Middle, &sanitize(&tr(text)), style, space, None);
    }

    fn draw_menu(&mut self, ui: &Ui, ink: &Ink, rect: Rect) {
        let Some(menu) = &self.menu else { return };
        // The title stays; the entries scroll when the window is small.
        let list = Rect::from_min_max(pos2(rect.left(), rect.top() + theme::HEADER_HEIGHT), rect.max);
        let content = menu.entries.len() as f32 * MENU_ROW + 8.0;
        let furthest = (content - list.height()).max(0.0);
        let motion = &mut self.motion;
        motion.menu_scroll -= ui.input(|i| i.smooth_scroll_delta().y);
        if motion.menu_followed != Some(menu.selected) {
            motion.menu_followed = Some(menu.selected);
            let top = menu.selected as f32 * MENU_ROW;
            motion.menu_scroll = motion.menu_scroll.max(top + MENU_ROW + 8.0 - list.height()).min(top);
        }
        motion.menu_scroll = motion.menu_scroll.clamp(0.0, furthest);
        let scroll = motion.menu_scroll;
        let (title, _) = as_shown(&menu.title, false, &[]);
        let style = Style::new(11.5, self.theme.faint).font(Font::Semibold);
        let at = rect.min + vec2(theme::PADDING, 18.0);
        self.text.write(ink, at, Side::Start, &title, style, rect.width() - 2.0 * theme::PADDING, None);
        let ink = ink.clip(list);

        let pointer_moved = ui.input(|i| i.pointer.delta() != egui::Vec2::ZERO);
        let (mut selected, mut chosen) = (menu.selected, None);
        for (index, entry) in menu.entries.iter().enumerate() {
            let top = list.top() + index as f32 * MENU_ROW - scroll;
            let size = vec2(rect.width() - 16.0, MENU_ROW);
            let area = Rect::from_min_size(pos2(rect.left() + 8.0, top), size);
            let shown = area.intersect(list);
            if shown.height() <= 0.0 {
                continue;
            }
            let response = ink.interact(ui, shown, ui.scope_id().with(("menu", index)), Sense::click());
            if response.hovered() && pointer_moved {
                selected = index;
            }
            if response.clicked() {
                chosen = Some(entry.choice);
            }
            if index == menu.selected {
                ink.fill(area.shrink2(vec2(0.0, 1.0)), 9, self.theme.selected);
            }
            let mut space = area.width() - 26.0;
            if !entry.keys.is_empty() {
                let at = pos2(area.right() - 12.0, area.center().y);
                let style = Style::new(11.0, self.theme.muted).font(Font::Mono);
                space -= self.text.write(&ink, at, Side::End, &tr(entry.keys), style, 200.0, None) + 14.0;
            }
            let at = pos2(area.left() + 14.0, area.center().y);
            let style = Style::new(14.5, self.theme.text);
            self.text.write(&ink, at, Side::Start, &sanitize(&entry.label), style, space, None);
        }
        draw_scrollbar(&ink, list, scroll, content, self.theme.key_border);
        if let Some(menu) = &mut self.menu
            && menu.selected != selected
        {
            menu.selected = selected;
            // Under the pointer already, so nothing has to move.
            self.motion.menu_followed = Some(selected);
            ui.ctx().request_repaint();
        }
        if let Some(choice) = chosen {
            self.choose(ui.ctx(), choice);
        }
    }

    pub(crate) fn draw_confirm(&mut self, ui: &Ui, ink: &Ink, rect: Rect) {
        let Some(confirm) = &self.confirm else { return };
        let (question, accept) = (confirm.question.clone(), confirm.accept);
        let has_detail = !question.detail.is_empty();
        let ask = Style::new(15.0, self.theme.text);
        self.write_centered(ink, rect, if has_detail { -40.0 } else { -28.0 }, &question.ask, ask);
        if has_detail {
            self.write_centered(ink, rect, -17.0, &question.detail, Style::new(12.5, self.theme.muted));
        }
        let mut answer = None;
        for (label, is_accept, offset) in [("Cancel", false, -76.0), (question.button, true, 76.0)] {
            let button = Rect::from_center_size(rect.center() + vec2(offset, 20.0), vec2(142.0, 32.0));
            let active = accept == is_accept;
            let color = if is_accept { self.theme.danger } else { self.theme.text };
            let border = if active { color } else { self.theme.key_border };
            let fill = if active { color.gamma_multiply(0.16) } else { Color32::TRANSPARENT };
            ink.frame(button, 8, fill, border);
            let style = Style::new(13.5, color).font(Font::Semibold);
            self.text.write(ink, button.center(), Side::Middle, &tr(label), style, 130.0, None);
            let id = ui.scope_id().with(("confirm", is_accept));
            if ink.interact(ui, button, id, Sense::click()).clicked() {
                answer = Some(is_accept);
            }
        }
        match answer {
            Some(true) => self.accept_confirm(ui.ctx()),
            Some(false) => self.confirm = None,
            None => {}
        }
    }

    fn draw_footer(&mut self, ink: &Ink, rect: Rect) {
        let middle = rect.center().y;
        let mut right = rect.right() - theme::PADDING;
        let mut own = Vec::new();
        if let Some(Item::Tool { row, .. }) = self.selected_item() {
            if row.effect != Effect::Nothing {
                own.push(("Enter", row.verb));
            }
            own.push(if row.more.is_empty() { ("Esc", "Close") } else { ("Tab", "Options") });
        }
        let page_keys = self.page_keys();
        let keys: &[(&str, &str)] = if self.confirm.is_some() {
            &[("Tab", "Switch"), ("Enter", "Choose"), ("Esc", "Cancel")]
        } else if self.menu.is_some() {
            &[("Enter", "Choose"), ("Esc", "Back")]
        } else if self.page() != Page::Search {
            &page_keys
        } else if self.settings.as_ref().is_some_and(|page| page.captures) {
            &[("Esc", "Cancel")]
        } else if self.settings.is_some() {
            &[("Enter", "Change"), ("Esc", "Back")]
        } else {
            match self.selected_item() {
                _ if self.scope == Scope::Folder && self.folder.on_path => {
                    &[("Enter", "Search here"), ("Tab", "Continue path")]
                }
                Some(Item::Hit(_)) if self.scope == Scope::Folder => {
                    &[("Enter", "Open"), ("Ctrl Enter", "Folder"), ("Ctrl F", "Filters")]
                }
                None if self.scope == Scope::Folder => &[("Ctrl F", "Filters"), ("Ctrl L", "Folder")],
                Some(Item::Tool { .. }) => &own,
                Some(Item::Run { .. }) => &[("Enter", "Run"), ("Ctrl Shift Enter", "Administrator")],
                Some(Item::Hit(hit)) if hit.kind != Kind::App => {
                    &[("Enter", "Open"), ("Ctrl Enter", "Folder"), ("Ctrl K", "Options")]
                }
                Some(Item::Hit(hit))
                    if hit.path.starts_with("ms-settings:") || hit.path.starts_with("shell:") =>
                {
                    &[("Enter", "Open"), ("Ctrl K", "Options")]
                }
                Some(Item::Hit(_)) => {
                    &[("Enter", "Open"), ("Ctrl Shift Enter", "Administrator"), ("Ctrl K", "Options")]
                }
                Some(Item::Window(_)) => &[("Enter", "Switch"), ("Ctrl K", "Options")],
                Some(Item::Answer(_)) => &[("Enter", "Copy")],
                Some(Item::Clip(_)) => {
                    &[("Enter", "Paste"), ("Ctrl P", "Pin"), ("Ctrl S", "Snippet"), ("Shift Del", "Remove")]
                }
                Some(Item::Snippet(_)) => &[("Enter", "Paste"), ("Ctrl C", "Copy"), ("Shift Del", "Remove")],
                Some(Item::SaveSnippet { .. }) => &[("Enter", "Save")],
                Some(Item::Action(_)) => &[("Enter", "Run"), ("Tab", "Category")],
                _ => &[("Enter", "Choose"), ("Tab", "Category"), ("Esc", "Close")],
            }
        };
        for (key, label) in keys.iter().rev() {
            let style = Style::new(12.0, self.theme.muted);
            right -=
                self.text.write(ink, pos2(right, middle), Side::End, &tr(label), style, 160.0, None) + 7.0;
            right = self.draw_key(ink, pos2(right, middle), key).left() - 16.0;
        }

        self.notice.take_if(|(_, since)| since.elapsed() > NOTICE_TIME);
        let (dot, status) = if let Some((notice, since)) = &self.notice {
            ink.painter.ctx().request_repaint_after(NOTICE_TIME.saturating_sub(since.elapsed()));
            (self.theme.accent, notice.clone())
        } else if let Some(tip) = self.tip {
            (self.theme.faint, tip.to_owned())
        } else if let Some(status) = self.page_status() {
            (self.theme.accent, status)
        } else if let Some(status) = self.tool_status() {
            (self.theme.accent, status)
        } else if let Some(status) = self.folder_status() {
            status
        } else {
            self.index_status()
        };
        let left = rect.left() + theme::PADDING;
        ink.painter.circle_filled(ink.at(pos2(left + 3.0, middle)), 3.0, dot);
        let style = Style::new(12.0, self.theme.muted);
        let at = pos2(left + 14.0, middle);
        let space = (right - left - 14.0).max(0.0);
        self.text.write(ink, at, Side::Start, &sanitize(&tr(&status)), style, space, None);
    }

    /// A key cap whose end is at `at`.
    pub(crate) fn draw_key(&mut self, ink: &Ink, at: Pos2, key: &str) -> Rect {
        let style = Style::new(11.0, self.theme.text).font(Font::Mono);
        let width = self.text.width(&ink.painter, key, style, 300.0) + 12.0;
        let cap = Rect::from_min_size(pos2(at.x - width, at.y - 10.0), vec2(width, 20.0));
        ink.frame(cap, 5, self.theme.key_fill, self.theme.key_border);
        self.text.write(ink, cap.center(), Side::Middle, key, style, 300.0, None);
        cap
    }

    /// What the tool on screen has to say, such as the current network speed.
    fn tool_status(&self) -> Option<String> {
        self.tool.as_ref()?.output.as_ref()?.status.clone()
    }

    fn folder_status(&self) -> Option<(Color32, String)> {
        let status = self.folder.status.as_ref();
        let status =
            status.filter(|s| self.scope == Scope::Folder && !self.folder.on_path && s.problem.is_none())?;
        let mut text = if status.read > 0 {
            format!("{} files read", grouped(status.read))
        } else {
            format!("{} items", grouped(status.items))
        };
        text += &format!(", {} found", grouped(status.matches));
        let shown = self.rows().count();
        if status.matches > shown && shown > 0 {
            text += &format!(", {shown} shown");
        }
        if status.unreadable > 0 {
            text += &format!(", {} folders locked", grouped(status.unreadable));
        }
        if status.running {
            return Some((self.theme.warning, format!("{text}…")));
        }
        Some((self.theme.good, format!("{text}, {:.2} s", status.elapsed.as_secs_f32())))
    }

    fn index_status(&self) -> (Color32, String) {
        let indexer = &self.shared.indexer;
        match indexer.status() {
            Status::Scanning => {
                (self.theme.warning, format!("Indexing, {} items", grouped(indexer.scanned())))
            }
            Status::Ready(updates) => {
                let count = grouped(indexer.index().read().len());
                let how = match updates {
                    Updates::Journal => "live, NTFS journal",
                    Updates::Watcher => "live",
                    Updates::Periodic => "rescans every 15 min",
                };
                (self.theme.good, format!("{count} items, {how}"))
            }
        }
    }
}

/// How a text field looks right now.
pub(crate) struct Look<'a> {
    pub size: f32,
    pub color: Color32,
    pub hint: &'a str,
    pub focused: bool,
    /// Show dots instead of letters.
    pub secret: bool,
    /// Statements: letters of one width, and always from the left.
    pub code: bool,
    pub id: egui::Id,
}

/// A text field; true when it was clicked without having the focus.
pub(crate) fn text_field(
    text: &mut TextEngine,
    theme: &Theme,
    ui: &Ui,
    ink: &Ink,
    field: Rect,
    edit: &mut Edit,
    look: &Look<'_>,
) -> bool {
    // Text has its own direction, so from here on places are real ones.
    let field = ink.rect(field);
    let painter = &ink.painter;
    let middle = field.center().y;
    let (size, focused) = (look.size, look.focused);
    let font = if look.code { Font::Mono } else { Font::Regular };
    let style = Style::new(size, look.color).font(font);
    if edit.text().is_empty() {
        // Same path as typed text, so both share a baseline.
        let style = Style::new(size, theme.faint);
        let line = text.line(painter, &tr(look.hint), style, field.width() - 6.0, None);
        let left = if ink.is_mirrored() { field.right() - 4.0 - line.width } else { field.left() + 3.0 };
        line.draw(painter, left, middle);
    }
    let dots = look.secret.then(|| edit.masked());
    let shown = dots.as_ref().unwrap_or(edit);
    let (cursor, selection) = (shown.cursor(), if focused { shown.selection() } else { 0..0 });
    let clipped = painter.with_clip_rect(field.intersect(painter.clip_rect()));
    let line = text.line(&clipped, shown.text(), style, f32::INFINITY, None);
    // Right-to-left input sits at the right edge, as in any Arabic field.
    let at_right = !look.code && (line.rtl || ink.is_mirrored());
    let mut left = if at_right { field.right() - 2.0 - line.width } else { field.left() + 1.0 };
    let caret = line.caret(cursor);
    if focused {
        // Scroll text that is wider than the field so the caret stays visible.
        left += (field.left() + 1.0 - (left + caret)).max(0.0);
        left -= (left + caret - (field.right() - 2.0)).max(0.0);
    }

    for (from, to) in line.spans(&selection) {
        let area = Rect::from_x_y_ranges(left + from..=left + to, middle - size * 0.7..=middle + size * 0.7);
        clipped.rect_filled(area, 2, theme.accent.gamma_multiply(0.35));
    }
    line.draw(&clipped, left, middle);

    // Solid just after typing, then blinking. A window that stays open may be
    // visible while typing goes elsewhere.
    let in_front = ui.input(|i| i.viewport().focused != Some(false));
    let since_input = ui.input(|i| i.time - i.events.last().map_or(i.time - i.time % 1.06, |_| i.time));
    let caret_x = left + caret;
    if focused && in_front && since_input % 1.06 < 0.53 {
        let bar = Rect::from_center_size(pos2(caret_x, middle), vec2(1.6, size * 1.15));
        clipped.rect_filled(bar, 1, theme.accent);
    }
    if focused && in_front {
        ui.ctx().request_repaint_after(Duration::from_millis(530));
    }

    let area = field.intersect(painter.clip_rect());
    let response = ui.interact(area, look.id, Sense::click_and_drag());
    if response.hovered() {
        ui.ctx().set_cursor_icon(egui::CursorIcon::Text);
    }
    if !focused {
        return response.clicked();
    }
    if let Some(pointer) = response.interact_pointer_pos() {
        let at = line.hit(pointer.x - left);
        let at = if look.secret { edit.unmasked(at) } else { at };
        if response.double_clicked() {
            edit.select_all();
        } else if response.drag_started() || response.clicked() {
            edit.move_to(at, false);
        } else if response.dragged() {
            edit.move_to(at, true);
        }
    }
    let cursor_rect = Rect::from_center_size(pos2(caret_x, middle), vec2(1.0, 24.0));
    ui.ctx().output_mut(|o| {
        o.ime = Some(egui::output::IMEOutput {
            purpose: egui::IMEPurpose::Normal,
            rect: field,
            cursor_rect,
            should_interrupt_composition: false,
        });
    });
    false
}

/// Text as displayed, with highlight positions shifted to match.
pub(crate) fn as_shown(text: &str, keep_ltr: bool, highlight: &[u32]) -> (String, Vec<u32>) {
    let mut shown = sanitize(text);
    if keep_ltr && shown.chars().any(is_rtl_char) {
        shown.insert(0, LTR_MARK);
        return (shown, highlight.iter().map(|i| i + 1).collect());
    }
    (shown, highlight.to_vec())
}

/// 1234567 -> 1,234,567
pub(crate) fn grouped(number: usize) -> String {
    let digits = number.to_string();
    let mut out = String::new();
    for (i, digit) in digits.chars().enumerate() {
        if i > 0 && (digits.len() - i).is_multiple_of(3) {
            out.push(',');
        }
        out.push(digit);
    }
    out
}

/// How far the wheel moved while the pointer was over this part.
pub(crate) fn wheel_over(ui: &Ui, area: Rect) -> f32 {
    ui.input(|i| {
        let is_over = i.pointer.latest_pos().is_none_or(|p| area.contains(p));
        if is_over { i.smooth_scroll_delta().y } else { 0.0 }
    })
}

pub(crate) fn draw_scrollbar(ink: &Ink, rect: Rect, scroll: f32, content: f32, color: Color32) {
    let furthest = content - rect.height();
    if furthest > 0.5 {
        let track = rect.height() - 8.0;
        let length = (track * rect.height() / content).max(24.0);
        let top = rect.top() + 4.0 + (track - length) * scroll / furthest;
        ink.fill(Rect::from_min_size(pos2(rect.right() - 5.0, top), vec2(3.0, length)), 2, color);
    }
}

fn draw_icon(painter: &Painter, rect: Rect, item: &Item, theme: &Theme) {
    let (color, label) = match item {
        Item::Hit(hit) => match hit.kind {
            Kind::App => {
                let initial = hit.name.chars().find(|c| c.is_alphanumeric() && !is_rtl_char(*c));
                (theme.accent, initial.map_or_else(|| "•".into(), |c| c.to_uppercase().to_string()))
            }
            Kind::Folder => return draw_folder(painter, rect, theme),
            Kind::Pdf => (Color32::from_rgb(244, 112, 104), "PDF".into()),
            Kind::Document => (Color32::from_rgb(104, 160, 246), "DOC".into()),
            Kind::Code => (Color32::from_rgb(98, 204, 142), "</>".into()),
            Kind::Image => (Color32::from_rgb(214, 134, 240), "IMG".into()),
            Kind::Audio => (Color32::from_rgb(240, 150, 190), "AUD".into()),
            Kind::Video => (Color32::from_rgb(238, 140, 96), "VID".into()),
            Kind::Archive => (Color32::from_rgb(226, 190, 104), "ZIP".into()),
            Kind::Other => (theme.muted, "···".into()),
        },
        Item::Window(_) => (theme.muted, "□".into()),
        Item::Answer(_) => (theme.accent, "=".into()),
        Item::Action(action) if action.info().confirm.is_some() => (theme.danger, ">".into()),
        Item::Action(_) => (theme.accent, ">".into()),
        Item::Clip(_) => (Color32::from_rgb(94, 196, 214), "CB".into()),
        Item::Snippet(_) | Item::SaveSnippet { .. } => (Color32::from_rgb(214, 134, 240), ";".into()),
        Item::Hint { input } => {
            // A tool shows its icon text, a prefix itself.
            let tool = core_engine::toolbox::parse(input).map(|(spec, _)| spec.icon);
            let label = tool.unwrap_or_else(|| input.trim_end_matches(':'));
            (if tool.is_some() { theme.accent } else { theme.muted }, label.to_owned())
        }
        Item::Run { .. } => (theme.accent, ">".into()),
        Item::Tool { icon, row } => {
            let color = match row.tone {
                Tone::Plain => theme.accent,
                Tone::Good => theme.good,
                Tone::Warning => theme.warning,
            };
            (color, (*icon).to_owned())
        }
    };
    let color = theme.readable(color);
    painter.rect(
        rect,
        7,
        color.gamma_multiply(0.15),
        Stroke::new(1.0, color.gamma_multiply(0.3)),
        StrokeKind::Inside,
    );
    let size = match label.chars().count() {
        0..=1 => 14.0,
        2..=3 => 9.5,
        _ => 8.0,
    };
    painter.text(rect.center(), Align2::CENTER_CENTER, label, FontId::new(size, theme::semibold()), color);
}

/// Black on white whatever the theme, as scanners expect.
pub(crate) fn draw_picture(painter: &Painter, rect: Rect, picture: &Picture) {
    painter.rect_filled(rect, 8, Color32::WHITE);
    let module = rect.width() / picture.size as f32;
    for (y, line) in picture.dark.chunks(picture.size).enumerate() {
        // Whole runs, so that no hairlines show between modules.
        let mut x = 0;
        for run in line.chunk_by(|a, b| a == b) {
            if run[0] {
                let min = rect.min + vec2(x as f32 * module, y as f32 * module);
                painter.rect_filled(
                    Rect::from_min_size(min, vec2(run.len() as f32 * module, module + 0.3)),
                    0,
                    Color32::BLACK,
                );
            }
            x += run.len();
        }
    }
}

fn draw_folder(painter: &Painter, rect: Rect, theme: &Theme) {
    let color = theme.warning;
    painter.rect(
        rect,
        7,
        color.gamma_multiply(0.15),
        Stroke::new(1.0, color.gamma_multiply(0.3)),
        StrokeKind::Inside,
    );
    draw_folder_outline(painter, rect, color);
}

fn draw_folder_outline(painter: &Painter, rect: Rect, color: Color32) {
    let at = |x: f32, y: f32| -> Pos2 { rect.min + vec2(x, y) };
    let outline =
        vec![at(7.5, 9.0), at(12.0, 9.0), at(14.0, 11.2), at(20.5, 11.2), at(20.5, 19.5), at(7.5, 19.5)];
    painter.add(Shape::closed_line(outline, Stroke::new(1.5, color)));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn numbers_are_grouped() {
        assert_eq!([0, 999, 1000, 1_234_567].map(grouped), ["0", "999", "1,000", "1,234,567"]);
    }

    #[test]
    fn ltr_mark_shifts_highlights() {
        assert_eq!(as_shown("ab", true, &[0]), ("ab".into(), vec![0]));
        assert_eq!(as_shown("مل", true, &[0, 1]), ("\u{200E}مل".into(), vec![1, 2]));
        assert_eq!(as_shown("مل", false, &[0]), ("مل".into(), vec![0]));
    }

    #[test]
    fn reduced_motion_jumps() {
        let mut value = 0.0;
        assert!(!Motion::approach(false, &mut value, 100.0, 0.016));
        assert_eq!(value, 100.0);
        value = 0.0;
        assert!(Motion::approach(true, &mut value, 100.0, 0.016));
        assert!(value > 0.0 && value < 100.0);
    }
}
