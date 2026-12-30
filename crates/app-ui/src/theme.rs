//! Colors, sizes and bundled fonts.

use std::sync::Arc;

use core_engine::config::{Appearance, parse_hex_color};
use eframe::egui::{Color32, FontData, FontDefinitions, FontFamily};

pub const SANS: &[u8] = include_bytes!("../assets/fonts/IBMPlexSans-Regular.ttf");
pub const SANS_SEMIBOLD: &[u8] = include_bytes!("../assets/fonts/IBMPlexSans-SemiBold.ttf");
pub const ARABIC: &[u8] = include_bytes!("../assets/fonts/IBMPlexSansArabic-Regular.ttf");
pub const ARABIC_SEMIBOLD: &[u8] = include_bytes!("../assets/fonts/IBMPlexSansArabic-SemiBold.ttf");
pub const MONO: &[u8] = include_bytes!("../assets/fonts/IBMPlexMono-Regular.ttf");

/// Inside the window frame, until the user chooses another size.
pub const WINDOW: [f32; 2] = [940.0, 580.0];
/// Leaves room for all categories, filters and a few rows.
pub const MIN_WINDOW: [f32; 2] = [620.0, 400.0];
pub const SEARCH_HEIGHT: f32 = 60.0;
pub const SCOPES_HEIGHT: f32 = 36.0;
/// The path and the filters of the "In folder" tab.
pub const FOLDER_HEIGHT: f32 = 78.0;
pub const FOOTER_HEIGHT: f32 = 38.0;
pub const ROW_HEIGHT: f32 = 42.0;
pub const HEADER_HEIGHT: f32 = 28.0;
pub const PADDING: f32 = 18.0;
/// The preview needs a window at least this wide.
pub const PREVIEW_FROM: f32 = 740.0;

#[derive(Clone)]
pub struct Theme {
    pub is_dark: bool,
    pub panel: Color32,
    pub hairline: Color32,
    pub text: Color32,
    pub muted: Color32,
    pub faint: Color32,
    pub accent: Color32,
    pub selected: Color32,
    pub hover: Color32,
    pub key_fill: Color32,
    pub key_border: Color32,
    pub danger: Color32,
    pub good: Color32,
    pub warning: Color32,
}

const DARK_PANEL: Color32 = Color32::from_rgb(20, 21, 26);
const LIGHT_PANEL: Color32 = Color32::from_rgb(248, 248, 251);

impl Theme {
    pub fn new(appearance: &Appearance, is_dark: bool) -> Self {
        let [r, g, b] = parse_hex_color(&appearance.accent).unwrap_or([124, 140, 255]);
        let accent = Color32::from_rgb(r, g, b);
        let panel = if is_dark { DARK_PANEL } else { LIGHT_PANEL };
        let veil = |dark: u8, light: u8| {
            if is_dark { Color32::from_white_alpha(dark) } else { Color32::from_black_alpha(light) }
        };
        let pick = |dark: [u8; 3], light: [u8; 3]| {
            let [r, g, b] = if is_dark { dark } else { light };
            Color32::from_rgb(r, g, b)
        };
        let alpha = (appearance.opacity * 255.0) as u8;
        let mut theme = Self {
            is_dark,
            panel: Color32::from_rgba_unmultiplied(panel.r(), panel.g(), panel.b(), alpha),
            hairline: veil(15, 22),
            text: pick([237, 238, 243], [28, 29, 36]),
            muted: pick([153, 156, 170], [84, 87, 102]),
            faint: pick([124, 127, 142], [106, 109, 124]),
            accent,
            selected: Color32::from_rgba_unmultiplied(r, g, b, if is_dark { 38 } else { 46 }),
            hover: veil(8, 9),
            key_fill: veil(12, 12),
            key_border: veil(22, 34),
            danger: pick([255, 112, 112], [196, 38, 38]),
            good: Color32::from_rgb(98, 204, 142),
            warning: Color32::from_rgb(240, 186, 88),
        };
        theme.accent = theme.readable(accent);
        theme.good = theme.readable(theme.good);
        theme.warning = theme.readable(theme.warning);
        theme
    }

    /// The color itself, or a shade of it that can be read on the panel.
    pub fn readable(&self, color: Color32) -> Color32 {
        let (panel, towards) =
            if self.is_dark { (DARK_PANEL, Color32::WHITE) } else { (LIGHT_PANEL, Color32::BLACK) };
        let mix = |c: u8, to: u8, t: f32| (f32::from(c) + (f32::from(to) - f32::from(c)) * t) as u8;
        (0..20)
            .map(|step| {
                let t = step as f32 * 0.05;
                Color32::from_rgb(
                    mix(color.r(), towards.r(), t),
                    mix(color.g(), towards.g(), t),
                    mix(color.b(), towards.b(), t),
                )
            })
            .find(|shade| contrast(*shade, panel) >= 4.0)
            .unwrap_or(towards)
    }
}

/// As defined by WCAG: 1 for the same brightness, 21 for black on white.
fn contrast(a: Color32, b: Color32) -> f32 {
    let brightness = |c: Color32| {
        let part = |v: u8| {
            let v = f32::from(v) / 255.0;
            if v <= 0.04 { v / 12.92 } else { ((v + 0.055) / 1.055).powf(2.4) }
        };
        0.2126 * part(c.r()) + 0.7152 * part(c.g()) + 0.0722 * part(c.b())
    };
    let (a, b) = (brightness(a), brightness(b));
    (a.max(b) + 0.05) / (a.min(b) + 0.05)
}

pub fn semibold() -> FontFamily {
    FontFamily::Name("semibold".into())
}

pub fn fonts() -> FontDefinitions {
    let mut fonts = FontDefinitions { font_data: Default::default(), families: Default::default() };
    for (name, data) in [("sans", SANS), ("semibold", SANS_SEMIBOLD), ("arabic", ARABIC), ("mono", MONO)] {
        fonts.font_data.insert(name.into(), Arc::new(FontData::from_static(data)));
    }
    for (family, order) in [
        (FontFamily::Proportional, ["sans", "arabic", "mono"]),
        (semibold(), ["semibold", "arabic", "mono"]),
        (FontFamily::Monospace, ["mono", "sans", "arabic"]),
    ] {
        fonts.families.insert(family, order.map(String::from).to_vec());
    }
    fonts
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn text_can_be_read_in_both_themes() {
        for accent in ["#7C8CFF", "#FFFF00", "#000033", "#F2A65A"] {
            let appearance = Appearance { accent: accent.into(), ..Appearance::default() };
            for (is_dark, panel) in [(true, DARK_PANEL), (false, LIGHT_PANEL)] {
                let theme = Theme::new(&appearance, is_dark);
                let colors = [theme.text, theme.muted, theme.accent, theme.danger, theme.good, theme.warning];
                for (index, color) in colors.into_iter().enumerate() {
                    assert!(contrast(color, panel) >= 4.0, "{accent} {is_dark} {index}");
                }
            }
        }
        // The default accent stays what it is.
        assert_eq!(Theme::new(&Appearance::default(), true).accent, Color32::from_rgb(124, 140, 255));
    }
}
