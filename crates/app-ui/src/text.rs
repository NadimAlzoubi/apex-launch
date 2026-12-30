//! Text drawing.
//!
//! egui shapes glyphs but does not reorder right-to-left text, so anything
//! containing RTL characters, and the search field, goes through cosmic-text:
//! Unicode bidi, HarfBuzz-style shaping, then a small cached texture.

use std::collections::HashMap;
use std::ops::Range;

use cosmic_text::{
    Align, Attrs, Buffer, Color, Ellipsize, EllipsizeHeightLimit, Fallback, Family, FontSystem, Metrics,
    Shaping, SwashCache, Weight, Wrap, fontdb,
};
use eframe::egui::text::{LayoutJob, TextFormat, TextWrapping};
use eframe::egui::{
    Color32, ColorImage, FontFamily, FontId, Painter, Pos2, Rect, TextureHandle, TextureOptions, pos2, vec2,
};

use crate::theme;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Font {
    Regular,
    Semibold,
    Mono,
}

#[derive(Clone, Copy)]
pub struct Style {
    pub size: f32,
    pub color: Color32,
    pub font: Font,
}

impl Style {
    pub fn new(size: f32, color: Color32) -> Self {
        Self { size, color, font: Font::Regular }
    }

    pub fn font(self, font: Font) -> Self {
        Self { font, ..self }
    }

    fn egui_font(self) -> FontId {
        let family = match self.font {
            Font::Regular => FontFamily::Proportional,
            Font::Semibold => theme::semibold(),
            Font::Mono => FontFamily::Monospace,
        };
        FontId::new(self.size, family)
    }
}

/// Matched characters to pick out in the accent color.
#[derive(Clone, Copy)]
pub struct Highlight<'a> {
    pub positions: &'a [u32],
    pub color: Color32,
}

/// Bundled fonts first; system fonts only for scripts we do not bundle.
struct Fallbacks;

impl Fallback for Fallbacks {
    fn common_fallback(&self) -> &[&'static str] {
        &[
            "IBM Plex Sans Arabic",
            "IBM Plex Sans",
            "Segoe UI",
            "Segoe UI Symbol",
            "Segoe UI Emoji",
            "Microsoft YaHei",
            "Yu Gothic",
            "Malgun Gothic",
            "Nirmala UI",
            "Leelawadee UI",
        ]
    }

    fn forbidden_fallback(&self) -> &[&'static str] {
        &[]
    }

    fn script_fallback(&self, _: unicode_script::Script, _: &str) -> &[&'static str] {
        &["IBM Plex Sans Arabic"]
    }
}

struct Glyph {
    bytes: Range<usize>,
    x: f32,
    width: f32,
    rtl: bool,
}

/// A line of text ready to draw. Positions are in points.
pub struct Line {
    texture: Option<TextureHandle>,
    texture_size: eframe::egui::Vec2,
    pub width: f32,
    pub rtl: bool,
    glyphs: Vec<Glyph>,
    last_used: u64,
}

impl Line {
    /// Horizontal caret position before byte `at`.
    pub fn caret(&self, at: usize) -> f32 {
        let edge = |g: &Glyph, at: usize| {
            // Ligatures cover several characters: divide the glyph evenly.
            let part = (at - g.bytes.start) as f32 / g.bytes.len().max(1) as f32;
            if g.rtl { g.x + g.width * (1.0 - part) } else { g.x + g.width * part }
        };
        // Prefer staying next to the character just typed.
        if let Some(glyph) = self.glyphs.iter().find(|g| g.bytes.start < at && at <= g.bytes.end) {
            return edge(glyph, at);
        }
        if let Some(glyph) = self.glyphs.iter().find(|g| g.bytes.start == at) {
            return edge(glyph, at);
        }
        if self.rtl { self.width } else { 0.0 }
    }

    /// Byte offset nearest to horizontal position `x`.
    pub fn hit(&self, x: f32) -> usize {
        let distance = |g: &Glyph| (g.x - x).max(x - g.x - g.width).max(0.0);
        let Some(glyph) = self.glyphs.iter().min_by(|a, b| distance(a).total_cmp(&distance(b))) else {
            return 0;
        };
        let left_half = x < glyph.x + glyph.width / 2.0;
        if left_half == glyph.rtl { glyph.bytes.end } else { glyph.bytes.start }
    }

    /// Horizontal spans covering `range`; bidi text can need several.
    pub fn spans(&self, range: &Range<usize>) -> Vec<(f32, f32)> {
        self.glyphs
            .iter()
            .filter(|g| g.bytes.start < range.end && range.start < g.bytes.end)
            .map(|g| (g.x, g.x + g.width))
            .collect()
    }

    /// Draw with the left edge at `left` and vertically centred on `middle`.
    pub fn draw(&self, painter: &Painter, left: f32, middle: f32) {
        if let Some(texture) = &self.texture {
            let scale = painter.pixels_per_point();
            // Land on whole pixels, or the bitmap would be blurred.
            let snap = |v: f32| (v * scale).round() / scale;
            let corner = pos2(snap(left - PAD as f32 / scale), snap(middle - self.texture_size.y / 2.0));
            painter.image(
                texture.id(),
                Rect::from_min_size(corner, self.texture_size),
                Rect::from_min_max(Pos2::ZERO, pos2(1.0, 1.0)),
                Color32::WHITE,
            );
        }
    }
}

/// Pixels kept free on both sides for glyphs that overhang their advance.
const PAD: i32 = 4;
const MAX_CACHED: usize = 200;

#[derive(PartialEq, Eq, Hash)]
struct Key {
    text: String,
    size: u32,
    font: Font,
    color: [u8; 4],
    highlight: Vec<u32>,
    highlight_color: [u8; 4],
    max_width: u32,
}

pub struct TextEngine {
    fonts: FontSystem,
    raster: SwashCache,
    cache: HashMap<Key, Line>,
    frame: u64,
    system_fonts_loaded: bool,
}

pub fn is_rtl_char(c: char) -> bool {
    matches!(c, '\u{0590}'..='\u{08FF}' | '\u{FB1D}'..='\u{FDFF}' | '\u{FE70}'..='\u{FEFC}')
}

/// Make invisible direction overrides and control characters visible. Without
/// this, a file named `cv<U+202E>fdp.exe` would be displayed as `cvexe.pdf`.
pub fn sanitize(text: &str) -> String {
    text.chars()
        .map(|c| match c {
            '\u{202A}'..='\u{202E}' | '\u{2066}'..='\u{2069}' => '\u{FFFD}',
            c if c.is_control() => ' ',
            c => c,
        })
        .collect()
}

impl TextEngine {
    pub fn new() -> Self {
        let mut db = fontdb::Database::new();
        for data in [theme::ARABIC, theme::ARABIC_SEMIBOLD, theme::SANS, theme::SANS_SEMIBOLD, theme::MONO] {
            db.load_font_source(fontdb::Source::Binary(std::sync::Arc::new(data)));
        }
        Self {
            fonts: FontSystem::new_with_locale_and_db_and_fallback("en-US".into(), db, Fallbacks),
            raster: SwashCache::new(),
            cache: HashMap::new(),
            frame: 0,
            system_fonts_loaded: false,
        }
    }

    /// Call once per frame: drops textures that are no longer on screen.
    pub fn begin_frame(&mut self) {
        self.frame += 1;
        if self.cache.len() > MAX_CACHED {
            let oldest = self.frame - 2;
            self.cache.retain(|_, line| line.last_used >= oldest);
        }
    }

    /// The width that `draw` would return.
    pub fn width(&mut self, painter: &Painter, text: &str, style: Style, max_width: f32) -> f32 {
        if text.is_empty() || max_width < 8.0 {
            0.0
        } else if text.chars().any(is_rtl_char) {
            self.line(painter, text, style, max_width, None).width
        } else {
            painter.layout_job(layout_job(text, style, max_width, None)).size().x
        }
    }

    /// Cut a text into lines of this width, each of which `draw` can show.
    pub fn wrap(&mut self, text: &str, style: Style, scale: f32, width: f32, most: usize) -> Vec<String> {
        let mut buffer = self.shape(text, style, scale, f32::INFINITY, None);
        buffer.set_wrap(Wrap::WordOrGlyph);
        // A little less, so that rounding never shortens a line.
        buffer.set_size(Some((width - 2.0).max(20.0) * scale), None);
        buffer.shape_until_scroll(&mut self.fonts, false);
        let runs = buffer.layout_runs().take(most).map(|run| {
            let start = run.glyphs.iter().map(|g| g.start).min().unwrap_or(0);
            let end = run.glyphs.iter().map(|g| g.end).max().unwrap_or(0);
            run.text.get(start..end).unwrap_or_default().trim_end().to_owned()
        });
        runs.collect()
    }

    /// Draw one line, shortened with "…" to `max_width`. Returns its width.
    /// `at` is the middle of the left edge.
    pub fn draw(
        &mut self,
        painter: &Painter,
        at: Pos2,
        text: &str,
        style: Style,
        max_width: f32,
        highlight: Option<Highlight<'_>>,
    ) -> f32 {
        if text.is_empty() || max_width < 8.0 {
            return 0.0;
        }
        if text.chars().any(is_rtl_char) {
            let line = self.line(painter, text, style, max_width, highlight);
            line.draw(painter, at.x, at.y);
            return line.width;
        }
        let galley = painter.layout_job(layout_job(text, style, max_width, highlight));
        let size = galley.size();
        painter.galley(pos2(at.x, at.y - size.y / 2.0), galley, style.color);
        size.x
    }

    /// Shape, reorder and rasterize a line, or fetch it from the cache.
    pub fn line(
        &mut self,
        painter: &Painter,
        text: &str,
        style: Style,
        max_width: f32,
        highlight: Option<Highlight<'_>>,
    ) -> &Line {
        let scale = painter.pixels_per_point();
        let key = Key {
            text: text.to_owned(),
            size: (style.size * scale).to_bits(),
            font: style.font,
            color: style.color.to_array(),
            highlight: highlight.map_or_else(Vec::new, |h| h.positions.to_vec()),
            highlight_color: highlight.map_or([0; 4], |h| h.color.to_array()),
            max_width: max_width.to_bits(),
        };
        let frame = self.frame;
        if !self.cache.contains_key(&key) {
            let mut buffer = self.shape(text, style, scale, max_width, highlight);
            let missing = |b: &Buffer| b.layout_runs().any(|run| run.glyphs.iter().any(|g| g.glyph_id == 0));
            if !self.system_fonts_loaded && missing(&buffer) {
                self.fonts.db_mut().load_system_fonts();
                self.system_fonts_loaded = true;
                buffer = self.shape(text, style, scale, max_width, highlight);
            }
            let added = if needs_mark(text) { RTL_MARK.len() } else { 0 };
            let line = self.rasterize(painter, &mut buffer, style, scale, added);
            self.cache.insert(key, line);
            // The key was moved; build the same lookup again below.
            return self.line(painter, text, style, max_width, highlight);
        }
        let line = self.cache.get_mut(&key).expect("checked above");
        line.last_used = frame;
        line
    }

    fn shape(
        &mut self,
        text: &str,
        style: Style,
        scale: f32,
        max_width: f32,
        highlight: Option<Highlight<'_>>,
    ) -> Buffer {
        let size = style.size * scale;
        let (family, weight) = match style.font {
            Font::Regular => ("IBM Plex Sans Arabic", Weight::NORMAL),
            Font::Semibold => ("IBM Plex Sans Arabic", Weight::SEMIBOLD),
            Font::Mono => ("IBM Plex Mono", Weight::NORMAL),
        };
        let color = |c: Color32| Color::rgba(c.r(), c.g(), c.b(), c.a());
        let base = Attrs::new().family(Family::Name(family)).weight(weight).color(color(style.color));
        let mut buffer = Buffer::new_empty(Metrics::new(size, (size * 1.6).ceil()));
        buffer.set_wrap(Wrap::None);
        if max_width.is_finite() {
            buffer.set_ellipsize(Ellipsize::End(EllipsizeHeightLimit::Lines(1)));
            buffer.set_size(Some(max_width * scale), None);
        }
        let mut spans: Vec<(&str, Attrs<'_>)> = Vec::new();
        if needs_mark(text) {
            spans.push((RTL_MARK, base.clone()));
        }
        // One span per run of equally colored characters. Colors do not affect
        // shaping, so letters still join across the boundaries.
        let mut start = 0;
        let mut marked = false;
        for (index, (at, _)) in (0u32..).zip(text.char_indices()) {
            let is_marked = highlight.is_some_and(|h| h.positions.binary_search(&index).is_ok());
            if is_marked != marked {
                spans.push((&text[start..at], span_attrs(&base, marked, highlight, color)));
                (start, marked) = (at, is_marked);
            }
        }
        spans.push((&text[start..], span_attrs(&base, marked, highlight, color)));
        buffer.set_rich_text(spans, &base, Shaping::Advanced, Some(Align::Left));
        buffer.shape_until_scroll(&mut self.fonts, false);
        buffer
    }

    /// `added`: bytes at the beginning that are not part of the text.
    fn rasterize(
        &mut self,
        painter: &Painter,
        buffer: &mut Buffer,
        style: Style,
        scale: f32,
        added: usize,
    ) -> Line {
        let height = buffer.metrics().line_height as i32;
        let mut line = Line {
            texture: None,
            texture_size: vec2(0.0, 0.0),
            width: 0.0,
            rtl: false,
            glyphs: Vec::new(),
            last_used: self.frame,
        };
        if let Some(run) = buffer.layout_runs().next() {
            line.width = run.line_w / scale;
            line.rtl = run.rtl;
            line.glyphs = run
                .glyphs
                .iter()
                .filter(|g| g.start >= added)
                .map(|g| Glyph {
                    bytes: g.start - added..g.end - added,
                    x: g.x / scale,
                    width: g.w / scale,
                    rtl: g.level.is_rtl(),
                })
                .collect();
        }
        let width = (line.width * scale).ceil() as i32 + 2 * PAD;
        if line.width <= 0.0 {
            return line;
        }
        let mut pixels = vec![Color32::TRANSPARENT; (width * height) as usize];
        let color = Color::rgba(style.color.r(), style.color.g(), style.color.b(), style.color.a());
        buffer.draw(&mut self.fonts, &mut self.raster, color, |x, y, w, h, color| {
            if color.a() == 0 {
                return;
            }
            let source = Color32::from_rgba_unmultiplied(color.r(), color.g(), color.b(), color.a());
            for y in y..y + h as i32 {
                for x in x + PAD..x + PAD + w as i32 {
                    if (0..width).contains(&x) && (0..height).contains(&y) {
                        let pixel = &mut pixels[(y * width + x) as usize];
                        *pixel = pixel.blend(source);
                    }
                }
            }
        });
        line.texture_size = vec2(width as f32, height as f32) / scale;
        line.texture = Some(painter.ctx().load_texture(
            "text",
            ColorImage::new([width as usize, height as usize], pixels),
            TextureOptions::LINEAR,
        ));
        line
    }
}

const RTL_MARK: &str = "\u{200F}";

/// cosmic-text drops a number at the very beginning of a right-to-left line,
/// unless a mark comes before it.
fn needs_mark(text: &str) -> bool {
    let first = text.chars().next().is_some_and(|c| !c.is_alphabetic() && !is_rtl_char(c) && c != '\u{200E}');
    first && text.chars().find(|c| c.is_alphabetic() || *c == '\u{200E}').is_some_and(is_rtl_char)
}

fn span_attrs<'a>(
    base: &Attrs<'a>,
    marked: bool,
    highlight: Option<Highlight<'_>>,
    color: impl Fn(Color32) -> Color,
) -> Attrs<'a> {
    match highlight {
        Some(h) if marked => base.clone().color(color(h.color)),
        _ => base.clone(),
    }
}

fn layout_job(text: &str, style: Style, max_width: f32, highlight: Option<Highlight<'_>>) -> LayoutJob {
    let mut job = LayoutJob {
        wrap: TextWrapping { max_width, max_rows: 1, break_anywhere: true, overflow_character: Some('…') },
        ..Default::default()
    };
    let font = style.egui_font();
    let mut start = 0;
    let mut marked = false;
    let color = |marked: bool| match highlight {
        Some(h) if marked => h.color,
        _ => style.color,
    };
    for (index, (at, _)) in (0u32..).zip(text.char_indices()) {
        let is_marked = highlight.is_some_and(|h| h.positions.binary_search(&index).is_ok());
        if is_marked != marked {
            job.append(&text[start..at], 0.0, TextFormat::simple(font.clone(), color(marked)));
            (start, marked) = (at, is_marked);
        }
    }
    job.append(&text[start..], 0.0, TextFormat::simple(font, color(marked)));
    job
}

#[cfg(test)]
mod tests {
    use super::*;

    type Shaped = (Range<usize>, u16, bool, f32);

    fn glyphs(engine: &mut TextEngine, text: &str) -> (bool, Vec<Shaped>) {
        let buffer = engine.shape(text, Style::new(20.0, Color32::WHITE), 1.0, f32::INFINITY, None);
        let run = buffer.layout_runs().next().unwrap();
        (run.rtl, run.glyphs.iter().map(|g| (g.start..g.end, g.glyph_id, g.level.is_rtl(), g.x)).collect())
    }

    #[test]
    fn arabic_is_joined_reordered_and_covered_by_bundled_fonts() {
        let mut engine = TextEngine::new();
        let (rtl, joined) = glyphs(&mut engine, "ببب");
        assert!(rtl);
        // Initial, medial and final forms are three different glyphs...
        let ids: std::collections::HashSet<_> = joined.iter().map(|g| g.1).collect();
        assert!(ids.len() >= 3, "{joined:?}");
        // ...and the first letter is the rightmost.
        let first = joined.iter().find(|g| g.0.start == 0).unwrap().3;
        assert!(joined.iter().all(|g| g.3 <= first), "{joined:?}");

        for text in ["تقرير المبيعات ٢٠٢٦", "كِتَابٌ لا إله", "پژوهش گچ", "Résumé – file_01"]
        {
            let (_, glyphs) = glyphs(&mut engine, text);
            assert!(glyphs.iter().all(|g| g.1 != 0), "missing glyph in {text}: {glyphs:?}");
        }
        assert!(!engine.system_fonts_loaded);
    }

    #[test]
    fn file_names_keep_their_extension_at_the_end() {
        let mut engine = TextEngine::new();
        // The view adds a left-to-right mark in front of names and paths.
        let (rtl, glyphs) = glyphs(&mut engine, "\u{200E}تقرير.pdf");
        assert!(!rtl);
        let last = glyphs.iter().max_by(|a, b| a.3.total_cmp(&b.3)).unwrap();
        assert_eq!(last.0.end, "\u{200E}تقرير.pdf".len());
    }

    #[test]
    fn caret_and_hit_testing_follow_direction() {
        let glyph = |bytes, x, rtl| Glyph { bytes, x, width: 10.0, rtl };
        let line = |glyphs, rtl| Line {
            texture: None,
            texture_size: vec2(0.0, 0.0),
            width: 20.0,
            rtl,
            glyphs,
            last_used: 0,
        };
        let ltr = line(vec![glyph(0..1, 0.0, false), glyph(1..2, 10.0, false)], false);
        assert_eq!([ltr.caret(0), ltr.caret(1), ltr.caret(2)], [0.0, 10.0, 20.0]);
        assert_eq!([ltr.hit(-5.0), ltr.hit(8.0), ltr.hit(99.0)], [0, 1, 2]);
        let rtl = line(vec![glyph(2..4, 0.0, true), glyph(0..2, 10.0, true)], true);
        assert_eq!([rtl.caret(0), rtl.caret(2), rtl.caret(4)], [20.0, 10.0, 0.0]);
        assert_eq!([rtl.hit(99.0), rtl.hit(12.0), rtl.hit(-5.0)], [0, 2, 4]);
    }

    #[test]
    fn a_number_at_the_beginning_is_shown() {
        let mut engine = TextEngine::new();
        for text in ["7 مل", "2026-12 تقرير", "(1) سطر"] {
            let (rtl, glyphs) = glyphs(&mut engine, text);
            let shown = glyphs.iter().filter(|g| g.0.start >= RTL_MARK.len());
            assert!(rtl && needs_mark(text), "{text}");
            assert_eq!(shown.count(), text.chars().count(), "{text}: {glyphs:?}");
        }
        for text in ["مل 7", "7 a مل", "\u{200E}7 مل", "7"] {
            assert!(!needs_mark(text), "{text}");
        }
    }

    #[test]
    fn long_text_is_cut_into_lines() {
        let mut engine = TextEngine::new();
        let style = Style::new(13.0, Color32::WHITE);
        let lines = engine.wrap("one two three four five six\n\nسطر عربي", style, 1.0, 70.0, 50);
        assert!(lines.len() >= 5, "{lines:?}");
        assert_eq!((lines[0].starts_with("one"), &*lines[lines.len() - 1]), (true, "سطر عربي"));
        assert_eq!(engine.wrap("a\nb\nc", style, 1.0, 90.0, 2), ["a", "b"]);
    }

    #[test]
    fn direction_overrides_are_made_visible() {
        assert_eq!(sanitize("cv\u{202E}fdp.exe"), "cv\u{FFFD}fdp.exe");
        assert_eq!(sanitize("a\nb"), "a b");
    }
}
