//! Colors, sizes and bundled fonts.

use std::sync::Arc;

use core_engine::config::{Appearance, parse_hex_color};
use eframe::egui::{Color32, FontData, FontDefinitions, FontFamily};

pub const SANS: &[u8] = include_bytes!("../assets/fonts/IBMPlexSans-Regular.ttf");
pub const SANS_SEMIBOLD: &[u8] = include_bytes!("../assets/fonts/IBMPlexSans-SemiBold.ttf");
pub const ARABIC: &[u8] = include_bytes!("../assets/fonts/IBMPlexSansArabic-Regular.ttf");
pub const ARABIC_SEMIBOLD: &[u8] = include_bytes!("../assets/fonts/IBMPlexSansArabic-SemiBold.ttf");
pub const MONO: &[u8] = include_bytes!("../assets/fonts/IBMPlexMono-Regular.ttf");

/// Transparent border around the panel that holds its shadow.
pub const MARGIN: f32 = 32.0;
pub const PANEL_WIDTH: f32 = 748.0;
pub const PANEL_MAX_HEIGHT: f32 = 560.0;
pub const WINDOW: [f32; 2] = [PANEL_WIDTH + 2.0 * MARGIN, PANEL_MAX_HEIGHT + 2.0 * MARGIN];
pub const RADIUS: u8 = 14;
pub const SEARCH_HEIGHT: f32 = 60.0;
pub const SCOPES_HEIGHT: f32 = 36.0;
/// The path and the filters of the "In folder" tab.
pub const FOLDER_HEIGHT: f32 = 78.0;
pub const FOOTER_HEIGHT: f32 = 38.0;
pub const ROW_HEIGHT: f32 = 42.0;
pub const HEADER_HEIGHT: f32 = 28.0;
pub const PADDING: f32 = 18.0;

#[derive(Clone)]
pub struct Theme {
    pub panel: Color32,
    pub panel_border: Color32,
    pub top_light: Color32,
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
}

impl Theme {
    pub fn new(appearance: &Appearance) -> Self {
        let [r, g, b] = parse_hex_color(&appearance.accent).unwrap_or([124, 140, 255]);
        let white = |alpha| Color32::from_white_alpha(alpha);
        Self {
            panel: Color32::from_rgba_unmultiplied(20, 21, 26, (appearance.opacity * 255.0) as u8),
            panel_border: white(26),
            top_light: white(18),
            hairline: white(15),
            text: Color32::from_rgb(237, 238, 243),
            muted: Color32::from_rgb(153, 156, 170),
            faint: Color32::from_rgb(124, 127, 142),
            accent: Color32::from_rgb(r, g, b),
            selected: Color32::from_rgba_unmultiplied(r, g, b, 38),
            hover: white(8),
            key_fill: white(12),
            key_border: white(22),
            danger: Color32::from_rgb(255, 112, 112),
        }
    }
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
