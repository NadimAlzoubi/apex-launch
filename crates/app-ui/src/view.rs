//! Drawing. Everything is painted directly; the only widgets are hit areas.

use std::time::Duration;

use core_engine::filters::Kind;
use core_engine::index::service::{Status, Updates};
use core_engine::toolbox::{Effect, Picture, Tone};
use eframe::egui::{
    self, Align2, Color32, CornerRadius, FontFamily, FontId, Painter, Pos2, Rect, Sense, Shadow, Shape,
    Stroke, StrokeKind, Ui, pos2, vec2,
};

use crate::app::{Launcher, Mode};
use crate::search::{Item, Row, Scope};
use crate::text::{Font, Highlight, Style, is_rtl_char, sanitize};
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
    appear: f32,
    height: Option<f32>,
    selection: Option<f32>,
    scroll: f32,
    /// Extra scrolling by mouse wheel, until the selection moves again.
    followed: Option<(usize, usize)>,
    scroll_target: f32,
}

impl Motion {
    pub fn restart(&mut self, enabled: bool) {
        *self = Self { enabled, appear: if enabled { 0.0 } else { 1.0 }, ..Self::default() };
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
        let dt = ctx.input(|i| i.stable_dt).min(0.05);
        let mut moving = false;

        let list_height: f32 = self
            .sections
            .iter()
            .map(|s| theme::HEADER_HEIGHT + s.rows.len() as f32 * theme::ROW_HEIGHT)
            .sum::<f32>()
            + if self.picture().is_some() { PICTURE } else { 0.0 }
            + 8.0;
        let empty = self.sections.is_empty();
        let list_height = match &self.menu {
            _ if self.confirm.is_some() => 132.0,
            Some(menu) => theme::HEADER_HEIGHT + menu.entries.len() as f32 * MENU_ROW + 8.0,
            None if empty => 132.0,
            None => list_height,
        };
        let bar_height = if self.scope == Scope::Folder { theme::FOLDER_HEIGHT } else { 0.0 };
        let chrome = theme::SEARCH_HEIGHT + theme::SCOPES_HEIGHT + bar_height + theme::FOOTER_HEIGHT;
        let target = (chrome + list_height).min(theme::PANEL_MAX_HEIGHT);
        let height = self.motion.height.get_or_insert(target);
        moving |= Motion::approach(self.motion.enabled, height, target, dt);
        let height = *height;

        self.motion.appear = (self.motion.appear + dt / 0.13).min(1.0);
        moving |= self.motion.appear < 1.0;
        let eased = 1.0 - (1.0 - self.motion.appear).powi(3);

        let origin = ui.max_rect().min + vec2(theme::MARGIN, theme::MARGIN - 8.0 * (1.0 - eased));
        let panel = Rect::from_min_size(origin, vec2(theme::PANEL_WIDTH, height));

        // The window is larger than the panel; a click beside it dismisses.
        let background = ui.interact(ui.max_rect(), ui.scope_id().with("background"), Sense::click());
        if background.clicked() && background.interact_pointer_pos().is_some_and(|p| !panel.contains(p)) {
            return self.hide(&ctx);
        }

        let mut painter = ui.painter().clone();
        painter.set_opacity(eased);
        draw_panel(&painter, panel, &self.theme);

        let search = Rect::from_min_size(panel.min, vec2(panel.width(), theme::SEARCH_HEIGHT));
        self.draw_search(ui, &painter, search);
        let scopes = Rect::from_min_size(search.left_bottom(), vec2(panel.width(), theme::SCOPES_HEIGHT));
        self.draw_scopes(ui, &painter, scopes);
        let bar = Rect::from_min_size(scopes.left_bottom(), vec2(panel.width(), bar_height));
        if self.scope == Scope::Folder {
            self.draw_folder_bar(ui, &painter, bar);
        }
        painter.hline(panel.x_range().shrink(1.0), bar.bottom(), Stroke::new(1.0, self.theme.hairline));

        let footer = Rect::from_min_max(pos2(panel.left(), panel.bottom() - theme::FOOTER_HEIGHT), panel.max);
        let list = Rect::from_min_max(bar.left_bottom(), footer.right_top());
        if self.confirm.is_some() {
            self.draw_confirm(ui, &painter, list);
        } else if self.menu.is_some() {
            self.draw_menu(ui, &painter, list);
        } else if empty {
            self.draw_empty(&painter, list);
        } else {
            moving |= self.draw_list(ui, &painter, list, list_height, dt);
        }
        painter.hline(panel.x_range().shrink(1.0), footer.top(), Stroke::new(1.0, self.theme.hairline));
        self.draw_footer(&painter, footer);

        if moving {
            ctx.request_repaint();
        }
    }

    fn picture(&self) -> Option<&Picture> {
        self.tool.as_ref()?.output.as_ref()?.picture.as_ref()
    }

    fn draw_search(&mut self, ui: &Ui, painter: &Painter, rect: Rect) {
        let middle = rect.center().y;
        let glass = pos2(rect.left() + theme::PADDING + 8.0, middle - 1.0);
        let stroke = Stroke::new(1.8, self.theme.muted);
        painter.circle_stroke(glass, 6.0, stroke);
        painter.line_segment([glass + vec2(4.4, 4.4), glass + vec2(8.6, 8.6)], stroke);

        let field = Rect::from_min_max(
            pos2(rect.left() + theme::PADDING + 32.0, rect.top()),
            pos2(rect.right() - theme::PADDING, rect.bottom()),
        );
        let in_folder = self.scope == Scope::Folder;
        let hint = match in_folder {
            true if self.folder.searches_contents() => "Search inside the files of this folder…",
            true => "Search in this folder…",
            false => "Search files, apps, settings, or calculate…",
        };
        if self.draw_field(ui, painter, field, 20.0, hint, false) {
            self.leave_path();
        }
    }

    /// A text field; true when it was clicked without having the focus.
    fn draw_field(
        &mut self,
        ui: &Ui,
        painter: &Painter,
        field: Rect,
        size: f32,
        hint: &str,
        is_path: bool,
    ) -> bool {
        let middle = field.center().y;
        let focused = is_path == (self.scope == Scope::Folder && self.folder.on_path);
        let edit = if is_path { &mut self.folder.path } else { &mut self.edit };
        let style = Style::new(size, if is_path && !focused { self.theme.muted } else { self.theme.text });
        if edit.text().is_empty() {
            // Same path as typed text, so both share a baseline.
            let style = Style::new(size, self.theme.faint);
            let line = self.text.line(painter, hint, style, field.width(), None);
            line.draw(painter, field.left() + 3.0, middle);
        }
        let (cursor, selection) = (edit.cursor(), if focused { edit.selection() } else { 0..0 });
        let clipped = painter.with_clip_rect(field.intersect(painter.clip_rect()));
        let line = self.text.line(&clipped, edit.text(), style, f32::INFINITY, None);
        // Right-to-left input sits at the right edge, as in any Arabic field.
        let mut left = if line.rtl { field.right() - 2.0 - line.width } else { field.left() + 1.0 };
        let caret = line.caret(cursor);
        // Scroll text that is wider than the field so the caret stays visible.
        left += (field.left() + 1.0 - (left + caret)).max(0.0);
        left -= (left + caret - (field.right() - 2.0)).max(0.0);

        for (from, to) in line.spans(&selection) {
            let area =
                Rect::from_x_y_ranges(left + from..=left + to, middle - size * 0.7..=middle + size * 0.7);
            clipped.rect_filled(area, 2, self.theme.accent.gamma_multiply(0.35));
        }
        line.draw(&clipped, left, middle);

        // Solid just after typing, then blinking.
        let since_input = ui.input(|i| i.time - i.events.last().map_or(i.time - i.time % 1.06, |_| i.time));
        let caret_x = left + caret;
        if focused && since_input % 1.06 < 0.53 {
            let bar = Rect::from_center_size(pos2(caret_x, middle), vec2(1.6, size * 1.15));
            clipped.rect_filled(bar, 1, self.theme.accent);
        }
        ui.ctx().request_repaint_after(Duration::from_millis(530));

        let response = ui.interact(field, ui.scope_id().with(("field", is_path)), Sense::click_and_drag());
        if response.hovered() {
            ui.ctx().set_cursor_icon(egui::CursorIcon::Text);
        }
        if !focused {
            return response.clicked();
        }
        if let Some(pointer) = response.interact_pointer_pos() {
            let at = line.hit(pointer.x - left);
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

    /// Where to search, and the filters.
    fn draw_folder_bar(&mut self, ui: &Ui, painter: &Painter, rect: Rect) {
        let focused = self.folder.on_path;
        let frame = Rect::from_min_size(
            rect.min + vec2(theme::PADDING - 6.0, 2.0),
            vec2(rect.width() - 2.0 * theme::PADDING + 12.0, 34.0),
        );
        let border = if focused { self.theme.accent.gamma_multiply(0.6) } else { self.theme.key_border };
        painter.rect(frame, 8, self.theme.hover, Stroke::new(1.0, border), StrokeKind::Inside);
        let icon = Rect::from_center_size(pos2(frame.left() + 19.0, frame.center().y), vec2(28.0, 28.0));
        draw_folder_outline(painter, icon);
        let field = Rect::from_min_max(pos2(frame.left() + 38.0, frame.top()), frame.max - vec2(10.0, 0.0));
        let hint = "Which folder?  D:\\Work   \\\\server\\share   or part of its name";
        if self.draw_field(ui, painter, field, 14.5, hint, true) {
            return self.edit_path();
        }

        let mut x = frame.left();
        let middle = frame.bottom() + 20.0;
        let mut chosen = None;
        for (index, button) in self.folder.buttons(self.edit.text()).into_iter().enumerate() {
            let color = if button.active { self.theme.text } else { self.theme.muted };
            let font = FontId::new(12.5, FontFamily::Proportional);
            let label = sanitize(&button.label);
            let galley = painter.layout(label, font, color, 150.0);
            let chip = Rect::from_min_size(pos2(x, middle - 12.0), vec2(galley.size().x + 18.0, 24.0));
            let response = ui.interact(chip, ui.scope_id().with(("filter", index)), Sense::click());
            let (fill, border) = if button.active {
                (self.theme.selected, self.theme.accent.gamma_multiply(0.5))
            } else {
                (
                    if response.hovered() { self.theme.key_fill } else { self.theme.hover },
                    self.theme.key_border,
                )
            };
            painter.rect(chip, 7, fill, Stroke::new(1.0, border), StrokeKind::Inside);
            painter.galley(chip.center() - galley.size() / 2.0, galley, color);
            if response.clicked() {
                chosen = Some(button.setting);
            }
            x = chip.right() + 6.0;
        }
        if let Some(setting) = chosen {
            self.set_filter(setting);
        }
    }

    fn draw_scopes(&mut self, ui: &Ui, painter: &Painter, rect: Rect) {
        let mut x = rect.left() + theme::PADDING - 8.0;
        let middle = rect.top() + 14.0;
        let mut chosen = None;
        for scope in Scope::ALL {
            let active = scope == self.scope;
            let color = if active { self.theme.text } else { self.theme.muted };
            let galley = painter.layout_no_wrap(
                scope.label().into(),
                FontId::new(12.5, FontFamily::Proportional),
                color,
            );
            let chip = Rect::from_min_size(pos2(x, middle - 12.0), vec2(galley.size().x + 18.0, 24.0));
            let response = ui.interact(chip, ui.scope_id().with(scope.label()), Sense::click());
            if active {
                painter.rect(
                    chip,
                    7,
                    self.theme.key_fill,
                    Stroke::new(1.0, self.theme.key_border),
                    StrokeKind::Inside,
                );
            } else if response.hovered() {
                painter.rect_filled(chip, 7, self.theme.hover);
            }
            painter.galley(chip.center() - galley.size() / 2.0, galley, color);
            if response.clicked() {
                chosen = Some(scope);
            }
            x = chip.right() + 2.0;
        }
        if let Some(scope) = chosen {
            self.set_scope(scope);
        }
    }

    fn draw_list(&mut self, ui: &Ui, painter: &Painter, rect: Rect, content: f32, dt: f32) -> bool {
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

        let furthest = (content - rect.height()).max(0.0);
        let wheel = ui.input(|i| i.smooth_scroll_delta().y);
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

        let painter = painter.with_clip_rect(rect.intersect(painter.clip_rect()));
        let row_rect = |top: f32| {
            Rect::from_min_size(
                pos2(rect.left() + 8.0, rect.top() + top - scroll),
                vec2(rect.width() - 16.0, theme::ROW_HEIGHT),
            )
        };
        let bar = row_rect(highlight);
        painter.rect_filled(bar.shrink2(vec2(0.0, 1.0)), 9, self.theme.selected);

        for (top, title) in headers {
            let at = pos2(rect.left() + theme::PADDING, rect.top() + top - scroll + 18.0);
            let style = Style::new(11.5, self.theme.faint).font(Font::Semibold);
            let corrected = self.corrected.as_ref().filter(|_| top == 0.0);
            let space = if corrected.is_some() { 260.0 } else { 600.0 };
            let used = self.text.draw(&painter, at, title, style, space, None);
            if let Some(corrected) = corrected {
                let note = format!("Showing results for “{corrected}”");
                let style = Style::new(11.5, self.theme.accent);
                self.text.draw(&painter, at + vec2(used + 12.0, 0.0), &note, style, 500.0, None);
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
            let response = ui.interact(shown, ui.scope_id().with(("row", index)), Sense::click());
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
            self.draw_row(&painter, area, row, index);
        }
        if let Some(picture) = self.picture() {
            let top = rect.top() + y - scroll + 6.0;
            let side = PICTURE - 12.0;
            draw_picture(
                &painter,
                Rect::from_min_size(pos2(rect.center().x - side / 2.0, top), vec2(side, side)),
                picture,
            );
        }
        if furthest > 0.0 {
            let track = rect.height() - 8.0;
            let length = (track * rect.height() / content).max(24.0);
            let top = rect.top() + 4.0 + (track - length) * scroll / furthest;
            let thumb = Rect::from_min_size(pos2(rect.right() - 5.0, top), vec2(3.0, length));
            painter.rect_filled(thumb, 2, self.theme.key_border);
        }
        if clicked {
            self.run_selected(ui.ctx(), Mode::Open);
        } else if menu {
            self.open_menu();
        }
        moving
    }

    fn draw_row(&mut self, painter: &Painter, rect: Rect, row: &Row, index: usize) {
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
                painter.image(texture, icon, whole, Color32::WHITE);
            }
            None => draw_icon(painter, icon, &row.item, &theme),
        }

        let mut right = rect.right() - 12.0;
        if index < 9 {
            let color = if index == self.selected { theme.muted } else { theme.faint };
            let label = format!("Ctrl {}", index + 1);
            let used = painter.text(
                pos2(right, middle),
                Align2::RIGHT_CENTER,
                label,
                FontId::new(11.0, FontFamily::Monospace),
                color,
            );
            right = used.left() - 14.0;
        }
        if matches!(&row.item, Item::Clip(clip) if clip.pinned) {
            painter.circle_filled(pos2(right - 3.0, middle), 3.5, theme.accent);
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
        let (title, positions) = as_shown(&row.title, is_name, &row.highlight);
        let highlight = Highlight { positions: &positions, color: theme.accent };
        let title_space = if row.detail.is_empty() { space } else { space * 0.62 };
        let highlight = (!positions.is_empty()).then_some(highlight);
        let used = self.text.draw(painter, pos2(left, middle), &title, style, title_space, highlight);
        if !row.detail.is_empty() {
            let (detail, _) = as_shown(&row.detail, is_name, &[]);
            let style = Style::new(12.5, theme.muted);
            self.text.draw(
                painter,
                pos2(left + used + 12.0, middle + 0.5),
                &detail,
                style,
                space - used - 12.0,
                None,
            );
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
                "Text and Office files are read; PDF files are not".into(),
            );
        }
        ("No results", "Ctrl+F changes the filters, Ctrl+L the folder".into())
    }

    fn draw_empty(&mut self, painter: &Painter, rect: Rect) {
        if self.scope == Scope::Folder {
            let (title, detail) = self.nothing_in_folder();
            for (offset, text, style) in [
                (-11.0, title, Style::new(15.0, self.theme.text).font(Font::Semibold)),
                (13.0, &*detail, Style::new(13.0, self.theme.muted)),
            ] {
                let space = rect.width() - 2.0 * theme::PADDING;
                let text = sanitize(text);
                let width = self.text.line(painter, &text, style, space, None).width.min(space);
                let at = pos2(rect.center().x - width / 2.0, rect.center().y + offset);
                self.text.draw(painter, at, &text, style, space, None);
            }
            return;
        }
        let (title, detail) = match (self.shared.indexer.status(), self.scope) {
            (_, Scope::Clipboard) => ("No clips", "Text you copy appears here"),
            (_, Scope::Snippets) => ("No snippets", "Type  ;name=text  in All to save one"),
            _ if self.edit.text().trim().is_empty() => ("Type to search", ""),
            (Status::Scanning, _) => ("Nothing found yet", "Still indexing your folders"),
            _ => ("No results", "Try fewer letters, or press Tab for another category"),
        };
        let font = FontId::new(15.0, theme::semibold());
        painter.text(rect.center() - vec2(0.0, 11.0), Align2::CENTER_CENTER, title, font, self.theme.text);
        let font = FontId::new(13.0, FontFamily::Proportional);
        painter.text(rect.center() + vec2(0.0, 13.0), Align2::CENTER_CENTER, detail, font, self.theme.muted);
    }

    fn draw_menu(&mut self, ui: &Ui, painter: &Painter, rect: Rect) {
        let Some(menu) = &self.menu else { return };
        let painter = painter.with_clip_rect(rect.intersect(painter.clip_rect()));
        let (title, _) = as_shown(&menu.title, true, &[]);
        let style = Style::new(11.5, self.theme.faint).font(Font::Semibold);
        let at = rect.min + vec2(theme::PADDING, 18.0);
        self.text.draw(&painter, at, &title, style, rect.width() - 2.0 * theme::PADDING, None);

        let pointer_moved = ui.input(|i| i.pointer.delta() != egui::Vec2::ZERO);
        let (mut selected, mut chosen) = (menu.selected, None);
        for (index, entry) in menu.entries.iter().enumerate() {
            let top = rect.top() + theme::HEADER_HEIGHT + index as f32 * MENU_ROW;
            let size = vec2(rect.width() - 16.0, MENU_ROW);
            let area = Rect::from_min_size(pos2(rect.left() + 8.0, top), size);
            let response = ui.interact(area, ui.scope_id().with(("menu", index)), Sense::click());
            if response.hovered() && pointer_moved {
                selected = index;
            }
            if response.clicked() {
                chosen = Some(entry.choice);
            }
            if index == menu.selected {
                painter.rect_filled(area.shrink2(vec2(0.0, 1.0)), 9, self.theme.selected);
            }
            let at = pos2(area.left() + 14.0, area.center().y);
            let font = FontId::new(14.5, FontFamily::Proportional);
            painter.text(at, Align2::LEFT_CENTER, &entry.label, font, self.theme.text);
            if !entry.keys.is_empty() {
                let at = pos2(area.right() - 12.0, area.center().y);
                let font = FontId::new(11.0, FontFamily::Monospace);
                painter.text(at, Align2::RIGHT_CENTER, entry.keys, font, self.theme.muted);
            }
        }
        if let Some(menu) = &mut self.menu
            && menu.selected != selected
        {
            menu.selected = selected;
            ui.ctx().request_repaint();
        }
        if let Some(choice) = chosen {
            self.choose(ui.ctx(), choice);
        }
    }

    fn draw_confirm(&mut self, ui: &Ui, painter: &Painter, rect: Rect) {
        let Some(confirm) = &self.confirm else { return };
        let (question, accept) = (confirm.question.clone(), confirm.accept);
        let mut centered = |y: f32, text: &str, style: Style| {
            let text = sanitize(text);
            let space = rect.width() - 2.0 * theme::PADDING;
            let width = self.text.line(painter, &text, style, space, None).width.min(space);
            let at = pos2(rect.center().x - width / 2.0, rect.center().y + y);
            self.text.draw(painter, at, &text, style, space, None);
        };
        let has_detail = !question.detail.is_empty();
        centered(if has_detail { -40.0 } else { -28.0 }, &question.ask, Style::new(15.0, self.theme.text));
        if has_detail {
            centered(-17.0, &question.detail, Style::new(12.5, self.theme.muted));
        }
        let mut answer = None;
        for (label, is_accept, offset) in [("Cancel", false, -76.0), (question.button, true, 76.0)] {
            let button = Rect::from_center_size(rect.center() + vec2(offset, 20.0), vec2(142.0, 32.0));
            let active = accept == is_accept;
            let color = if is_accept { self.theme.danger } else { self.theme.text };
            let border = if active { color } else { self.theme.key_border };
            let fill = if active { color.gamma_multiply(0.16) } else { Color32::TRANSPARENT };
            painter.rect(button, 8, fill, Stroke::new(1.0, border), StrokeKind::Inside);
            let font = FontId::new(13.5, theme::semibold());
            painter.text(button.center(), Align2::CENTER_CENTER, label, font, color);
            if ui.interact(button, ui.scope_id().with(("confirm", is_accept)), Sense::click()).clicked() {
                answer = Some(is_accept);
            }
        }
        match answer {
            Some(true) => self.accept_confirm(ui.ctx()),
            Some(false) => self.confirm = None,
            None => {}
        }
    }

    fn draw_footer(&mut self, painter: &Painter, rect: Rect) {
        let middle = rect.center().y;
        let mut right = rect.right() - theme::PADDING;
        let mut own = Vec::new();
        if let Some(Item::Tool { row, .. }) = self.selected_item() {
            if row.effect != Effect::Nothing {
                own.push(("Enter", row.verb));
            }
            own.push(if row.more.is_empty() { ("Esc", "Close") } else { ("Tab", "Options") });
        }
        let keys: &[(&str, &str)] = if self.confirm.is_some() {
            &[("Tab", "Switch"), ("Enter", "Choose"), ("Esc", "Cancel")]
        } else if self.menu.is_some() {
            &[("Enter", "Choose"), ("Esc", "Back")]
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
            let font = FontId::new(12.0, FontFamily::Proportional);
            let text = painter.text(pos2(right, middle), Align2::RIGHT_CENTER, label, font, self.theme.muted);
            let font = FontId::new(11.0, FontFamily::Monospace);
            let galley = painter.layout_no_wrap((*key).into(), font, self.theme.text);
            let size = galley.size() + vec2(12.0, 5.0);
            let cap = Rect::from_min_size(pos2(text.left() - 7.0 - size.x, middle - size.y / 2.0), size);
            painter.rect(
                cap,
                5,
                self.theme.key_fill,
                Stroke::new(1.0, self.theme.key_border),
                StrokeKind::Inside,
            );
            painter.galley(cap.center() - galley.size() / 2.0, galley, self.theme.text);
            right = cap.left() - 16.0;
        }

        self.notice.take_if(|(_, since)| since.elapsed() > NOTICE_TIME);
        let (dot, status) = if let Some((notice, since)) = &self.notice {
            painter.ctx().request_repaint_after(NOTICE_TIME.saturating_sub(since.elapsed()));
            (self.theme.accent, notice.clone())
        } else if let Some(status) = self.tool_status() {
            (self.theme.accent, status)
        } else if let Some(status) = self.folder_status() {
            status
        } else {
            self.index_status()
        };
        let left = rect.left() + theme::PADDING;
        painter.circle_filled(pos2(left + 3.0, middle), 3.0, dot);
        let style = Style::new(12.0, self.theme.muted);
        self.text.draw(
            painter,
            pos2(left + 14.0, middle),
            &sanitize(&status),
            style,
            right - left - 14.0,
            None,
        );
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
            return Some((Color32::from_rgb(240, 186, 88), format!("{text}…")));
        }
        Some((Color32::from_rgb(98, 204, 142), format!("{text}, {:.2} s", status.elapsed.as_secs_f32())))
    }

    fn index_status(&self) -> (Color32, String) {
        let indexer = &self.shared.indexer;
        match indexer.status() {
            Status::Scanning => {
                (Color32::from_rgb(240, 186, 88), format!("Indexing, {} items", grouped(indexer.scanned())))
            }
            Status::Ready(updates) => {
                let count = grouped(indexer.index().read().len());
                let how = match updates {
                    Updates::Journal => "live, NTFS journal",
                    Updates::Watcher => "live",
                    Updates::Periodic => "rescans every 15 min",
                };
                (Color32::from_rgb(98, 204, 142), format!("{count} items, {how}"))
            }
        }
    }
}

/// Text as displayed, with highlight positions shifted to match.
fn as_shown(text: &str, keep_ltr: bool, highlight: &[u32]) -> (String, Vec<u32>) {
    let mut shown = sanitize(text);
    if keep_ltr && shown.chars().any(is_rtl_char) {
        shown.insert(0, LTR_MARK);
        return (shown, highlight.iter().map(|i| i + 1).collect());
    }
    (shown, highlight.to_vec())
}

/// 1234567 -> 1,234,567
fn grouped(number: usize) -> String {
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

fn draw_panel(painter: &Painter, rect: Rect, theme: &Theme) {
    let radius = CornerRadius::same(theme::RADIUS);
    let shadow = Shadow { offset: [0, 8], blur: 24, spread: 0, color: Color32::from_black_alpha(130) };
    painter.add(shadow.as_shape(rect, radius));
    painter.rect(rect, radius, theme.panel, Stroke::new(1.0, theme.panel_border), StrokeKind::Inside);
    // A faint light along the top edge, as on a sheet of glass.
    let inset = f32::from(theme::RADIUS);
    painter.hline(
        rect.left() + inset..=rect.right() - inset,
        rect.top() + 1.5,
        Stroke::new(1.0, theme.top_light),
    );
}

fn draw_icon(painter: &Painter, rect: Rect, item: &Item, theme: &Theme) {
    let (color, label) = match item {
        Item::Hit(hit) => match hit.kind {
            Kind::App => {
                let initial = hit.name.chars().find(|c| c.is_alphanumeric() && !is_rtl_char(*c));
                (theme.accent, initial.map_or_else(|| "•".into(), |c| c.to_uppercase().to_string()))
            }
            Kind::Folder => return draw_folder(painter, rect),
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
                Tone::Good => Color32::from_rgb(98, 204, 142),
                Tone::Warning => Color32::from_rgb(240, 186, 88),
            };
            (color, (*icon).to_owned())
        }
    };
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
fn draw_picture(painter: &Painter, rect: Rect, picture: &Picture) {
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

fn draw_folder(painter: &Painter, rect: Rect) {
    let color = Color32::from_rgb(240, 186, 88);
    painter.rect(
        rect,
        7,
        color.gamma_multiply(0.15),
        Stroke::new(1.0, color.gamma_multiply(0.3)),
        StrokeKind::Inside,
    );
    draw_folder_outline(painter, rect);
}

fn draw_folder_outline(painter: &Painter, rect: Rect) {
    let color = Color32::from_rgb(240, 186, 88);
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
