//! Drawing of the two larger parts next to the result list: the preview and the
//! settings page.

use std::time::Duration;

use core_engine::filters::Kind;
use eframe::egui::{Color32, Pos2, Rect, Sense, Ui, pos2, vec2};

use crate::app::Launcher;
use crate::i18n::tr;
use crate::ink::{Ink, Side, Symbol};
use crate::preview::{Body, Subject};
use crate::search::Item;
use crate::settings::{self, ACCENTS, Change, Control};
use crate::text::{Font, Style, is_rtl_char, sanitize};
use crate::theme::{self, Theme};
use crate::view::{as_shown, draw_scrollbar, grouped, wheel_over};

const LINE: f32 = 18.5;
const SETTING_ROW: f32 = 40.0;
const VERSION_ROW: f32 = 26.0;

impl Launcher {
    /// The list, and the preview beside it when there is something to show.
    pub(crate) fn divide(&self, list: Rect) -> (Rect, Option<Rect>) {
        let can_show = |item: &Item| match item {
            Item::Hit(hit) => hit.kind != Kind::App,
            Item::Clip(_) | Item::Snippet(_) => true,
            _ => false,
        };
        // Decided for the whole list, or it would jump from row to row.
        if !self.config.preview
            || list.width() < theme::PREVIEW_FROM
            || self.picture().is_some()
            || !self.rows().any(|row| can_show(&row.item))
        {
            return (list, None);
        }
        let width = (list.width() * 0.38).clamp(250.0, 560.0);
        let edge = list.right() - width;
        (
            Rect::from_min_max(list.min, pos2(edge, list.bottom())),
            Some(Rect::from_min_max(pos2(edge, list.top()), list.max)),
        )
    }

    pub(crate) fn draw_preview(&mut self, ui: &Ui, ink: &Ink, rect: Rect) {
        let Some(row) = self.rows().nth(self.selected).cloned() else { return };
        let subject = match &row.item {
            Item::Hit(hit) if hit.kind != Kind::App => {
                Subject::File { path: hit.path.clone(), kind: hit.kind }
            }
            Item::Clip(clip) => Subject::Text(clip.text.clone()),
            Item::Snippet(snippet) => Subject::Text(snippet.body.clone()),
            _ => Subject::Nothing(row.title.clone()),
        };
        self.preview.show(ui.ctx(), Some(subject.clone()));

        let edge = Rect::from_min_size(rect.min, vec2(1.0, rect.height()));
        ink.fill(edge, 0, self.theme.hairline);
        let inner = Rect::from_min_max(rect.min + vec2(17.0, 12.0), rect.max - vec2(15.0, 8.0));
        let width = inner.width();
        let scale = ink.painter.pixels_per_point();
        let mut y = inner.top();

        // A clip is its own title.
        if !matches!(row.item, Item::Clip(_)) {
            let is_name = matches!(row.item, Item::Hit(_));
            let title = if row.is_translated().0 { tr(&row.title).into_owned() } else { row.title.clone() };
            let style = Style::new(14.0, self.theme.text).font(Font::Semibold);
            if self.preview.heading.as_ref().is_none_or(|(w, _)| *w != width) {
                let lines = self.text.wrap(&sanitize(&title), style, scale, width, 3);
                self.preview.heading = Some((width, lines));
            }
            for line in self.preview.heading.iter().flat_map(|(_, lines)| lines) {
                let (line, _) = as_shown(line, is_name, &[]);
                self.text.write(ink, pos2(inner.left(), y + 10.0), Side::Start, &line, style, width, None);
                y += 20.0;
            }
            y += 4.0;
        }
        let style = Style::new(12.0, self.theme.muted);
        if let Subject::Nothing(_) = subject {
            // An app, a command and so on: what the row had to cut short.
            let detail = if row.is_translated().1 { tr(&row.detail) } else { row.detail.as_str().into() };
            for line in self.text.wrap(&sanitize(&detail), style, scale, width, 6) {
                self.text.write(ink, pos2(inner.left(), y + 9.0), Side::Start, &line, style, width, None);
                y += LINE;
            }
            return;
        }
        let Some(content) = &self.preview.content else {
            if self.preview.is_slow() {
                self.text.write(
                    ink,
                    pos2(inner.left(), y + 9.0),
                    Side::Start,
                    &tr("Loading…"),
                    style,
                    width,
                    None,
                );
            } else {
                ui.ctx().request_repaint_after(Duration::from_millis(420));
            }
            return;
        };
        let mut facts: Vec<String> = content.facts.iter().map(|f| tr(f).into_owned()).collect();
        if let Body::Folder(names, count) = &content.body {
            let text = match (names.len(), *count) {
                (0, _) => "Empty folder".into(),
                (_, 1) => "1 item".into(),
                (_, count) => format!("{} items", grouped(count)),
            };
            facts.insert(0, tr(&text).into_owned());
        }
        if !facts.is_empty() {
            let at = pos2(inner.left(), y + 8.0);
            self.text.write(ink, at, Side::Start, &facts.join("  ·  "), style, width, None);
            y += 26.0;
        }

        let area = Rect::from_min_max(pos2(inner.left(), y), inner.max);
        let body = Style::new(12.5, self.theme.text);
        match &content.body {
            Body::Picture(texture) => {
                let size = texture.resolution_vec2() / scale;
                let shrink = (area.width() / size.x).min(area.height() / size.y).min(1.0);
                if shrink > 0.0 {
                    let size = size * shrink;
                    let place = Rect::from_min_size(pos2(area.center().x - size.x / 2.0, y), size);
                    let whole = Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0));
                    ink.painter.image(texture.id(), ink.rect(place), whole, Color32::WHITE);
                }
                return;
            }
            Body::Nothing => {
                if matches!(row.item, Item::Hit(_)) {
                    let at = pos2(inner.left(), y + 9.0);
                    self.text.write(ink, at, Side::Start, &tr("No preview"), style, width, None);
                }
                return;
            }
            Body::Text(_) | Body::Folder(..)
                if self.preview.lines.as_ref().is_some_and(|(w, _)| *w == width) => {}
            Body::Text(text) => {
                let mut lines = Vec::new();
                // One by one, so that each has its own direction.
                for line in text.lines() {
                    let line = sanitize(&line.trim_end().replace('\t', "    "));
                    if !line.is_empty() {
                        lines.extend(self.text.wrap(&line, body, scale, width, 100));
                    } else if lines.last().is_some_and(|l: &String| !l.is_empty()) {
                        lines.push(line);
                    }
                }
                self.preview.lines = Some((width, lines));
            }
            Body::Folder(names, _) => {
                let lines = names.iter().map(|(name, is_folder)| {
                    let (name, _) = as_shown(name, true, &[]);
                    if *is_folder { format!("{name}\\") } else { name }
                });
                self.preview.lines = Some((width, lines.collect()));
            }
        }
        let is_folder = matches!(content.body, Body::Folder(..));

        let Some((_, lines)) = &self.preview.lines else { return };
        let height = lines.len() as f32 * LINE;
        self.preview.scroll = (self.preview.scroll - wheel_over(ui, ink.rect(rect)))
            .clamp(0.0, (height - area.height()).max(0.0));
        let scroll = self.preview.scroll;
        let clipped = ink.clip(Rect::from_min_max(pos2(rect.left(), area.top()), area.max + vec2(4.0, 0.0)));
        for (index, line) in lines.iter().enumerate() {
            let middle = area.top() + (index as f32 + 0.5) * LINE - scroll;
            if middle < area.top() - LINE || middle > area.bottom() + LINE {
                continue;
            }
            let first = line.chars().find(|c| c.is_alphabetic());
            let to_right = if is_folder { ink.is_mirrored() } else { first.is_some_and(is_rtl_char) };
            // Prose starts where its own direction starts, whatever the window's.
            let (x, side) = if to_right == ink.is_mirrored() {
                (area.left(), Side::Start)
            } else {
                (area.right(), Side::End)
            };
            self.text.write(&clipped, pos2(x, middle), side, line, body, width, None);
        }
        let track = Rect::from_min_max(pos2(rect.left(), area.top()), rect.max);
        draw_scrollbar(ink, track, scroll, height + track.height() - area.height(), self.theme.key_border);
    }

    pub(crate) fn draw_settings(&mut self, ui: &Ui, ink: &Ink, top: Rect, rect: Rect) {
        let back = pos2(top.left() + theme::PADDING + 8.0, top.center().y);
        if self.symbol_button(ui, ink, back, Symbol::Back, false, "Back") {
            self.settings = None;
            return;
        }
        let at = pos2(back.x + 26.0, back.y);
        let style = Style::new(18.0, self.theme.text).font(Font::Semibold);
        self.text.write(ink, at, Side::Start, &tr("Settings"), style, 400.0, None);

        let entries = self.setting_entries();
        let Some(page) = &mut self.settings else { return };
        page.selected = page.selected.min(entries.len() - 1);
        let content = entries.len() as f32 * SETTING_ROW + 16.0 + VERSION_ROW;
        page.scroll -= wheel_over(ui, ink.rect(rect));
        if page.followed != Some(page.selected) {
            page.followed = Some(page.selected);
            let top = page.selected as f32 * SETTING_ROW;
            // The version below the last one comes into view with it.
            let below = if page.selected + 1 == entries.len() { VERSION_ROW } else { 0.0 };
            page.scroll = page.scroll.max(top + SETTING_ROW + 16.0 + below - rect.height()).min(top);
        }
        page.scroll = page.scroll.clamp(0.0, (content - rect.height()).max(0.0));
        let (scroll, captures) = (page.scroll, page.captures);
        let mut selected = page.selected;

        let frame = ink;
        let ink = ink.clip(rect);
        let pointer_moved = ui.input(|i| i.pointer.delta() != eframe::egui::Vec2::ZERO);
        let mut chosen = None;
        for (index, entry) in entries.iter().enumerate() {
            let place = pos2(rect.left() + 8.0, rect.top() + 8.0 + index as f32 * SETTING_ROW - scroll);
            let area = Rect::from_min_size(place, vec2(rect.width() - 16.0, SETTING_ROW));
            let shown = area.intersect(rect);
            if shown.height() <= 0.0 {
                continue;
            }
            let id = ui.scope_id().with(("setting", index));
            let response = ink.interact(ui, shown, id, Sense::click());
            if response.hovered() && pointer_moved {
                selected = index;
            }
            if index == selected {
                ink.fill(area.shrink2(vec2(0.0, 1.0)), 9, self.theme.selected);
            }
            // Parts of the control lie above the row and get the click first.
            let middle = area.center().y;
            let mut right = area.right() - 14.0;
            let mut part = |place: Rect, at: usize| {
                let place = place.intersect(rect);
                let response = ink.interact(ui, place, id.with(at), Sense::click());
                if response.clicked() {
                    chosen = Some((entry.field, Change::Pick(at)));
                    selected = index;
                }
                response.hovered()
            };
            match &entry.control {
                Control::Choice(names, current) => {
                    for (at, name) in names.iter().enumerate().rev() {
                        let is_current = *current == Some(at);
                        let color = if is_current { self.theme.text } else { self.theme.muted };
                        let (name, style) = (tr(name), Style::new(13.0, color));
                        let width = self.text.width(&ink.painter, &name, style, 160.0) + 22.0;
                        let chip = Rect::from_min_size(pos2(right - width, middle - 13.0), vec2(width, 26.0));
                        let hovered = part(chip, at);
                        if is_current {
                            ink.frame(chip, 7, self.theme.key_fill, self.theme.accent.gamma_multiply(0.6));
                        } else if hovered {
                            ink.fill(chip, 7, self.theme.key_fill);
                        }
                        self.text.write(&ink, chip.center(), Side::Middle, &name, style, 160.0, None);
                        right -= width + 4.0;
                    }
                }
                Control::Colors(current) => {
                    for (at, accent) in ACCENTS.iter().enumerate().rev() {
                        let [r, g, b] = core_engine::config::parse_hex_color(accent).unwrap_or_default();
                        let center = pos2(right - 12.0, middle);
                        part(Rect::from_center_size(center, vec2(26.0, 28.0)), at);
                        let center = ink.at(center);
                        ink.painter.circle_filled(center, 8.0, Color32::from_rgb(r, g, b));
                        if *current == Some(at) {
                            ink.painter.circle_stroke(center, 11.0, (1.5, self.theme.text));
                        }
                        right -= 27.0;
                    }
                }
                Control::Steps(value) => {
                    let style = Style::new(13.0, self.theme.text);
                    for (at, sign) in [(1, "+"), (0, "−")] {
                        let button = Rect::from_min_size(pos2(right - 28.0, middle - 13.0), vec2(28.0, 26.0));
                        let hovered = part(button, at);
                        let fill = if hovered { self.theme.selected } else { self.theme.key_fill };
                        ink.frame(button, 7, fill, self.theme.key_border);
                        self.text.write(&ink, button.center(), Side::Middle, sign, style, 28.0, None);
                        right -= 28.0;
                        if at == 1 {
                            let at = pos2(right - 27.0, middle);
                            self.text.write(&ink, at, Side::Middle, value, style, 54.0, None);
                            right -= 54.0;
                        }
                    }
                }
                #[cfg(feature = "tool-download")]
                Control::Nothing => {}
                Control::Switch(is_on) => {
                    draw_switch(&ink, &self.theme, pos2(right, middle), *is_on);
                    right -= 36.0;
                }
                Control::Button(label) => {
                    let (label, style) = (tr(label), Style::new(13.0, self.theme.text));
                    let width = self.text.width(&ink.painter, &label, style, 160.0) + 24.0;
                    let button = Rect::from_min_size(pos2(right - width, middle - 13.0), vec2(width, 26.0));
                    ink.frame(button, 7, self.theme.key_fill, self.theme.key_border);
                    self.text.write(&ink, button.center(), Side::Middle, &label, style, 160.0, None);
                    // The label of a folder is long and close; only the button removes.
                    part(button, 0);
                    right -= width;
                }
                Control::Keys(keys) if captures => {
                    let style = Style::new(13.0, self.theme.accent);
                    let text = tr("Press the new shortcut…");
                    let at = pos2(right, middle);
                    right -= self.text.write(&ink, at, Side::End, &text, style, 260.0, None);
                    let _ = keys;
                }
                Control::Keys(keys) => right = self.draw_key(&ink, pos2(right, middle), keys).left(),
            }
            let is_folder = matches!(entry.field, settings::Field::Folder(_));
            if response.clicked()
                && matches!(entry.control, Control::Switch(_) | Control::Keys(_) | Control::Button(_))
                && !is_folder
            {
                chosen = Some((entry.field, Change::Next));
            }
            let label =
                if is_folder { as_shown(&entry.label, true, &[]).0 } else { tr(&entry.label).into_owned() };
            let at = pos2(area.left() + 14.0 + if is_folder { 16.0 } else { 0.0 }, middle);
            let style = Style::new(14.0, if is_folder { self.theme.muted } else { self.theme.text });
            self.text.write(&ink, at, Side::Start, &label, style, right - at.x - 14.0, None);
        }
        let version = concat!("Version ", env!("CARGO_PKG_VERSION"));
        let y = rect.top() + content - scroll - 8.0 - VERSION_ROW / 2.0;
        let style = Style::new(11.0, self.theme.faint);
        self.text.write(&ink, pos2(rect.center().x, y), Side::Middle, &tr(version), style, 200.0, None);
        draw_scrollbar(frame, rect, scroll, content, self.theme.key_border);
        if let Some(page) = &mut self.settings
            && page.selected != selected
        {
            page.selected = selected;
            // Under the pointer already, so nothing has to move.
            page.followed = Some(selected);
            ui.ctx().request_repaint();
        }
        if let Some((field, change)) = chosen {
            self.change_setting(ui.ctx(), field, change);
        }
    }
}

/// A switch whose end is at `end`; 36 points long.
pub(crate) fn draw_switch(ink: &Ink, theme: &Theme, end: Pos2, is_on: bool) {
    let track = Rect::from_min_size(pos2(end.x - 36.0, end.y - 10.0), vec2(36.0, 20.0));
    let fill = if is_on { theme.accent } else { theme.key_fill };
    let border = if is_on { theme.accent } else { theme.muted };
    ink.frame(track, 10, fill, border);
    let x = if is_on { track.right() - 10.0 } else { track.left() + 10.0 };
    let knob = match (is_on, theme.is_dark) {
        (false, _) => theme.muted,
        (true, true) => Color32::from_rgb(20, 21, 26),
        (true, false) => Color32::WHITE,
    };
    ink.painter.circle_filled(ink.at(pos2(x, end.y)), 6.0, knob);
}
