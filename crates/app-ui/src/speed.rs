//! The speed of the network: a page with a graph, and the same in small for
//! the top of every other page. The numbers come from `core_engine::speed`.

use core_engine::speed::{HISTORY, Reading, bits, ceiling, rate};
use eframe::egui::{self, Color32, Key, Mesh, Modifiers, Pos2, Rect, Sense, Shape, Stroke, Ui, pos2, vec2};

use crate::app::Launcher;
use crate::desk::Page;
use crate::desk_view::Weight;
use crate::i18n::tr;
use crate::ink::{Ink, Side, Symbol};
use crate::text::{Font, Style, sanitize};
use crate::theme;
use crate::view::{draw_scrollbar, wheel_over};

const CARD: f32 = 104.0;
const GAP: f32 = 12.0;
const LINE: f32 = 40.0;
/// Of the small display, without and with its graph.
const NUMBERS: f32 = 158.0;
const SPARK: f32 = 46.0;

#[derive(Default)]
pub struct SpeedPage {
    scroll: f32,
}

impl Launcher {
    pub(crate) fn open_speed(&mut self) {
        self.menu = None;
        self.speed_page = Some(SpeedPage::default());
    }

    /// Measures only while something shows it.
    pub(crate) fn measure_speed(&mut self) {
        let is_shown = self.config.speed_bar || self.page() == Page::Speed;
        self.meter.set_active(self.visible && is_shown);
    }

    pub(crate) fn speed_key(&mut self, key: Key, repeat: bool, modifiers: Modifiers) {
        match key {
            Key::Escape if !repeat => self.speed_page = None,
            Key::T if modifiers.ctrl && !repeat => self.toggle_window_pin(),
            Key::ArrowDown | Key::PageDown => self.scroll_speed(LINE),
            Key::ArrowUp | Key::PageUp => self.scroll_speed(-LINE),
            _ => {}
        }
    }

    fn scroll_speed(&mut self, by: f32) {
        if let Some(page) = &mut self.speed_page {
            page.scroll += by;
        }
    }

    /// The small display, ending at `end`. Returns how much room it took.
    pub(crate) fn draw_small_speed(&mut self, ui: &Ui, ink: &Ink, end: Pos2, with_graph: bool) -> f32 {
        if !self.config.speed_bar {
            return 0.0;
        }
        let reading = self.meter.reading();
        let width = NUMBERS + if with_graph { SPARK } else { 0.0 };
        let place = Rect::from_min_size(pos2(end.x - width, end.y - 12.0), vec2(width, 24.0));
        let hit = ink.interact(ui, place, ui.scope_id().with("small speed"), Sense::click());
        if hit.hovered() {
            self.tip = Some("Network speed: download and upload. Click for more");
        }
        let fill = if hit.hovered() { self.theme.key_fill } else { self.theme.hover };
        ink.frame(place, 7, fill, self.theme.key_border);
        if reading.lines.is_empty() {
            let style = Style::new(11.5, self.theme.muted);
            self.text.write(ink, place.center(), Side::Middle, &tr("Not connected"), style, width, None);
        } else {
            let mut x = place.left() + 13.0;
            for (is_down, value) in [(true, reading.down), (false, reading.up)] {
                let color = self.speed_color(is_down);
                draw_arrow(ink, pos2(x, place.center().y), is_down, 0.75, color);
                // Quiet lines stay in the background.
                let color = if value >= 1024.0 { self.theme.text } else { self.theme.muted };
                let at = pos2(x + 9.0, place.center().y);
                self.text.write(ink, at, Side::Start, &rate(value), Style::new(11.5, color), 66.0, None);
                x += NUMBERS / 2.0 - 1.0;
            }
            if with_graph {
                let min = pos2(place.left() + NUMBERS, place.top() + 4.0);
                let spark = ink.rect(Rect::from_min_max(min, place.max - vec2(6.0, 4.0)));
                self.draw_curves(&ink.painter, spark, &reading, 40, 1.0);
            }
        }
        if hit.clicked() {
            self.open_speed();
        }
        width + 10.0
    }

    fn speed_color(&self, is_down: bool) -> Color32 {
        if is_down { self.theme.accent } else { self.theme.good }
    }

    /// Time runs to the right in every language.
    fn draw_curves(&self, painter: &egui::Painter, area: Rect, reading: &Reading, count: usize, line: f32) {
        let recent = reading.history.iter().rev().take(count);
        let highest = ceiling(recent.clone().map(|(down, up)| down.max(*up)).fold(0.0, f64::max));
        for is_down in [true, false] {
            let color = self.speed_color(is_down);
            let points: Vec<Pos2> = recent
                .clone()
                .enumerate()
                .map(|(age, (down, up))| {
                    let value = if is_down { *down } else { *up };
                    let x = area.right() - age as f32 / (count - 1) as f32 * area.width();
                    pos2(x, area.bottom() - (value / highest) as f32 * area.height())
                })
                .collect();
            let mut below = Mesh::default();
            for (index, point) in points.iter().enumerate() {
                // Stronger where the curve is high.
                let part = ((area.bottom() - point.y) / area.height()).clamp(0.0, 1.0);
                below.colored_vertex(*point, color.gamma_multiply(0.08 + 0.3 * part));
                below.colored_vertex(pos2(point.x, area.bottom()), color.gamma_multiply(0.02));
                if index > 0 {
                    let at = index as u32 * 2;
                    below.add_triangle(at - 2, at - 1, at);
                    below.add_triangle(at - 1, at, at + 1);
                }
            }
            painter.add(Shape::mesh(below));
            painter.add(Shape::line(points, Stroke::new(line, color)));
        }
    }

    pub(crate) fn draw_speed(&mut self, ui: &Ui, ink: &Ink, top: Rect, body: Rect) {
        let back = pos2(top.left() + theme::PADDING + 8.0, top.center().y);
        if self.symbol_button(ui, ink, back, Symbol::Back, false, "Back") {
            self.speed_page = None;
            return;
        }
        let pin = pos2(top.right() - theme::PADDING - 10.0, back.y);
        let tip = "Keep the window open and on top (Ctrl+T)";
        if self.symbol_button(ui, ink, pin, Symbol::Pin, self.pinned, tip) {
            self.toggle_window_pin();
        }
        let end = pos2(pin.x - 24.0, back.y);
        let (left, programs) = self.button(ui, ink, end, "Busiest programs", Weight::Plain, "programs");
        let at = pos2(back.x + 26.0, back.y);
        let style = Style::new(18.0, self.theme.text).font(Font::Semibold);
        self.text.write(ink, at, Side::Start, &tr("Network speed"), style, left - at.x - 8.0, None);

        let reading = self.meter.reading();
        let Some(page) = &mut self.speed_page else { return };
        // The graph takes what the rest leaves.
        let rest = 14.0 + CARD + GAP + 34.0 + LINE * reading.lines.len().max(1) as f32 + 8.0;
        let graph = (body.height() - rest).max(110.0);
        let content = rest + graph;
        page.scroll -= wheel_over(ui, ink.rect(body));
        page.scroll = page.scroll.clamp(0.0, (content - body.height()).max(0.0));
        let scroll = page.scroll;

        let frame = ink;
        let ink = &ink.clip(body);
        let (left, width) = (body.left() + theme::PADDING, body.width() - 2.0 * theme::PADDING);
        let mut y = body.top() + 14.0 - scroll;
        let half = (width - GAP) / 2.0;
        for (is_down, x) in [(true, left), (false, left + half + GAP)] {
            self.draw_speed_card(ink, Rect::from_min_size(pos2(x, y), vec2(half, CARD)), &reading, is_down);
        }
        y += CARD + GAP;
        self.draw_speed_graph(ink, Rect::from_min_size(pos2(left, y), vec2(width, graph)), &reading);
        y += graph + 8.0;

        let style = Style::new(12.0, self.theme.faint).font(Font::Semibold);
        self.text.write(ink, pos2(left, y + 10.0), Side::Start, &tr("Connections"), style, width, None);
        y += 26.0;
        if reading.lines.is_empty() {
            let style = Style::new(14.0, self.theme.warning);
            let text = tr("Not connected to a network");
            self.text.write(ink, pos2(left, y + LINE / 2.0), Side::Start, &text, style, width, None);
        }
        for line in &reading.lines {
            let middle = y + LINE / 2.0;
            y += LINE;
            let mut right = body.right() - theme::PADDING;
            for (is_down, value) in [(false, line.up), (true, line.down)] {
                let color = if value >= 1024.0 { self.theme.text } else { self.theme.muted };
                let at = pos2(right - 78.0, middle);
                self.text.write(ink, at, Side::Start, &rate(value), Style::new(13.0, color), 78.0, None);
                draw_arrow(ink, at - vec2(11.0, 0.0), is_down, 0.9, self.speed_color(is_down));
                right -= 104.0;
            }
            let space = right - left - 8.0;
            let style = Style::new(14.0, self.theme.text);
            let used = self.text.write(
                ink,
                pos2(left, middle),
                Side::Start,
                &sanitize(&line.name),
                style,
                space,
                None,
            );
            let mut detail = line.kind.to_owned();
            if line.link > 0 && line.is_counted {
                detail += &format!(" · link {}", bits(line.link as f64));
            }
            if !line.is_counted {
                detail += " · already counted above";
            }
            let style = Style::new(12.0, self.theme.muted);
            let at = pos2(left + used + 12.0, middle);
            self.text.write(ink, at, Side::Start, &tr(&detail), style, (space - used - 12.0).max(0.0), None);
        }
        draw_scrollbar(frame, body, scroll, content, self.theme.key_border);
        if programs {
            self.show_busiest(ui.ctx());
        }
    }

    fn draw_speed_card(&mut self, ink: &Ink, card: Rect, reading: &Reading, is_down: bool) {
        let (title, value, highest, total) = if is_down {
            ("Download", reading.down, reading.highest_down, reading.total_down)
        } else {
            ("Upload", reading.up, reading.highest_up, reading.total_up)
        };
        let color = self.speed_color(is_down);
        ink.frame(card, 12, color.gamma_multiply(0.09), color.gamma_multiply(0.35));
        let left = card.left() + 16.0;
        let space = card.width() - 32.0;
        let badge = pos2(left + 10.0, card.top() + 23.0);
        ink.painter.circle_filled(ink.at(badge), 11.0, color.gamma_multiply(0.2));
        draw_arrow(ink, badge, is_down, 1.0, color);
        let style = Style::new(13.5, self.theme.muted);
        self.text.write(ink, badge + vec2(20.0, 0.0), Side::Start, &tr(title), style, space, None);
        let style = Style::new(12.5, self.theme.muted);
        let at = pos2(card.right() - 16.0, badge.y);
        self.text.write(ink, at, Side::End, &bits(value * 8.0), style, space / 2.0, None);
        let style = Style::new(30.0, self.theme.text).font(Font::Semibold);
        self.text.write(ink, pos2(left, card.top() + 55.0), Side::Start, &rate(value), style, space, None);
        let detail = format!("Highest {} · Total {}", rate(highest), core_engine::os::size(total));
        let style = Style::new(12.0, self.theme.muted);
        let at = pos2(left, card.bottom() - 17.0);
        self.text.write(ink, at, Side::Start, &tr(&detail), style, space, None);
    }

    fn draw_speed_graph(&mut self, ink: &Ink, place: Rect, reading: &Reading) {
        ink.frame(place, 12, self.theme.hover, self.theme.key_border);
        // Not mirrored: like the curves, the labels belong to fixed sides.
        let plain = Ink::new(ink.painter.clone(), place, false);
        let area = ink.rect(place).shrink2(vec2(1.0, 10.0));
        let highest = ceiling(reading.history.iter().map(|(down, up)| down.max(*up)).fold(0.0, f64::max));
        for part in [0.0, 0.5, 1.0] {
            let y = area.bottom() - part * area.height();
            plain.painter.hline(area.x_range(), y, Stroke::new(1.0, self.theme.hairline));
        }
        self.draw_curves(&plain.painter, area, reading, HISTORY, 1.8);
        let style = Style::new(11.0, self.theme.faint);
        for part in [0.5, 1.0] {
            let y = area.bottom() - part * area.height() + 9.0;
            let label = rate(highest * f64::from(part));
            self.text.write(&plain, pos2(area.left() + 10.0, y), Side::Start, &label, style, 90.0, None);
        }
        let at = pos2(area.left() + 10.0, area.bottom() - 9.0);
        self.text.write(&plain, at, Side::Start, &tr("2 minutes ago"), style, 120.0, None);
        let at = pos2(area.right() - 10.0, area.top() + 9.0);
        self.text.write(&plain, at, Side::End, &tr("Now"), style, 90.0, None);
    }
}

fn draw_arrow(ink: &Ink, center: Pos2, is_down: bool, scale: f32, color: Color32) {
    let c = ink.at(center);
    let way = if is_down { scale } else { -scale };
    let stroke = Stroke::new(1.7, color);
    let p = |x: f32, y: f32| c + vec2(x * scale, y * way);
    ink.painter.line_segment([p(0.0, -5.0), p(0.0, 5.0)], stroke);
    ink.painter.line_segment([p(-4.0, 1.0), p(0.0, 5.0)], stroke);
    ink.painter.line_segment([p(4.0, 1.0), p(0.0, 5.0)], stroke);
}
