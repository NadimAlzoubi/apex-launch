//! A painter for both directions. Everything is placed as in a left-to-right
//! window; for Arabic the same places are mirrored, but letters and pictures
//! are not.

use eframe::egui::{
    Color32, Id, Painter, Pos2, Rect, Response, Sense, Shape, Stroke, StrokeKind, Ui, pos2, vec2,
};

use crate::text::{Highlight, Style, TextEngine};

#[derive(Clone)]
pub struct Ink {
    pub painter: Painter,
    /// The sum of the left and right edge, when mirrored.
    axis: Option<f32>,
}

/// Which part of a text is at the given place.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Side {
    Start,
    Middle,
    End,
}

/// The small drawn symbols.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Symbol {
    Search,
    Cross,
    Clock,
    Pane,
    Pin,
    Gear,
    Back,
    Up,
    Down,
    #[cfg_attr(not(feature = "tool-pdf"), allow(dead_code))]
    Turn,
    Plus,
}

impl Ink {
    pub fn new(painter: Painter, panel: Rect, mirrored: bool) -> Self {
        Self { painter, axis: mirrored.then_some(panel.left() + panel.right()) }
    }

    pub fn is_mirrored(&self) -> bool {
        self.axis.is_some()
    }

    /// Where a place really is on screen.
    pub fn at(&self, place: Pos2) -> Pos2 {
        self.axis.map_or(place, |axis| pos2(axis - place.x, place.y))
    }

    pub fn rect(&self, place: Rect) -> Rect {
        let Some(axis) = self.axis else { return place };
        Rect::from_min_max(pos2(axis - place.right(), place.top()), pos2(axis - place.left(), place.bottom()))
    }

    pub fn clip(&self, place: Rect) -> Self {
        let clip = self.rect(place).intersect(self.painter.clip_rect());
        Self { painter: self.painter.with_clip_rect(clip), axis: self.axis }
    }

    pub fn fill(&self, place: Rect, radius: u8, color: Color32) {
        self.painter.rect_filled(self.rect(place), radius, color);
    }

    pub fn frame(&self, place: Rect, radius: u8, fill: Color32, border: Color32) {
        self.painter.rect(self.rect(place), radius, fill, Stroke::new(1.0, border), StrokeKind::Inside);
    }

    pub fn interact(&self, ui: &Ui, place: Rect, id: Id, sense: Sense) -> Response {
        ui.interact(self.rect(place), id, sense)
    }

    pub fn symbol(&self, symbol: Symbol, center: Pos2, color: Color32) {
        let c = self.at(center);
        let stroke = Stroke::new(1.5, color);
        let p = |x: f32, y: f32| c + vec2(x, y);
        // A few symbols point somewhere.
        let s = |x: f32, y: f32| c + vec2(if self.is_mirrored() { -x } else { x }, y);
        let line = |a: Pos2, b: Pos2| {
            self.painter.line_segment([a, b], stroke);
        };
        match symbol {
            Symbol::Search => {
                let stroke = Stroke::new(1.8, color);
                self.painter.circle_stroke(p(0.0, -1.0), 6.0, stroke);
                self.painter.line_segment([p(4.4, 3.4), p(8.6, 7.6)], stroke);
            }
            Symbol::Cross => {
                line(p(-4.0, -4.0), p(4.0, 4.0));
                line(p(4.0, -4.0), p(-4.0, 4.0));
            }
            Symbol::Clock => {
                self.painter.circle_stroke(c, 6.5, stroke);
                line(c, p(0.0, -4.0));
                line(c, p(3.0, 1.5));
            }
            Symbol::Pane => {
                let frame = Rect::from_center_size(c, vec2(14.0, 11.0));
                self.painter.rect_stroke(frame, 2, stroke, StrokeKind::Middle);
                line(s(1.5, -5.5), s(1.5, 5.5));
            }
            Symbol::Pin => {
                let head =
                    vec![p(-3.0, -7.0), p(3.0, -7.0), p(2.2, -1.5), p(5.0, 1.5), p(-5.0, 1.5), p(-2.2, -1.5)];
                self.painter.add(Shape::closed_line(head, stroke));
                line(p(0.0, 1.5), p(0.0, 7.0));
            }
            Symbol::Gear => {
                self.painter.circle_stroke(c, 4.6, stroke);
                self.painter.circle_stroke(c, 1.4, stroke);
                for tooth in 0..8 {
                    let (sin, cos) = (tooth as f32 * std::f32::consts::FRAC_PI_4).sin_cos();
                    line(p(cos * 4.6, sin * 4.6), p(cos * 7.0, sin * 7.0));
                }
            }
            Symbol::Up | Symbol::Down => {
                let y = if symbol == Symbol::Up { 1.0 } else { -1.0 };
                line(p(-4.0, 2.0 * y), p(0.0, -2.0 * y));
                line(p(0.0, -2.0 * y), p(4.0, 2.0 * y));
            }
            Symbol::Plus => {
                line(p(-4.5, 0.0), p(4.5, 0.0));
                line(p(0.0, -4.5), p(0.0, 4.5));
            }
            Symbol::Turn => {
                // Clockwise in every language: it says how the page turns.
                let arc = (0..=12).map(|step| {
                    let (sin, cos) = (-0.4 - 4.6 * (1.0 - step as f32 / 12.0)).sin_cos();
                    p(cos * 5.0, sin * 5.0)
                });
                let arc: Vec<Pos2> = arc.collect();
                let end = arc[12];
                self.painter.add(Shape::line(arc, stroke));
                line(end, end + vec2(0.8, -4.0));
                line(end, end + vec2(-3.8, -0.6));
            }
            Symbol::Back => {
                line(s(-5.0, 0.0), s(5.0, 0.0));
                line(s(-5.0, 0.0), s(-0.5, -4.5));
                line(s(-5.0, 0.0), s(-0.5, 4.5));
            }
        }
    }
}

impl TextEngine {
    /// One line of at most `space`, vertically centred on `at`. Returns its width.
    #[expect(clippy::too_many_arguments)]
    pub fn write(
        &mut self,
        ink: &Ink,
        at: Pos2,
        side: Side,
        text: &str,
        style: Style,
        space: f32,
        highlight: Option<Highlight<'_>>,
    ) -> f32 {
        let width = self.width(&ink.painter, text, style, space);
        let start = match side {
            Side::Start => at.x,
            Side::Middle => at.x - width / 2.0,
            Side::End => at.x - width,
        };
        let place = ink.rect(Rect::from_min_size(pos2(start, at.y), vec2(width, 0.0)));
        self.draw(&ink.painter, place.left_top(), text, style, space, highlight);
        width
    }
}
