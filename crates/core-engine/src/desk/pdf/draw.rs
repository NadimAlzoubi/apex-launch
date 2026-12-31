//! Putting something on top of finished pages.

use lopdf::content::Content;
use lopdf::{Dictionary, Document, Object, ObjectId, Stream};

use super::super::Form;
use super::super::rename::latin_digits;
use super::pages::{inherited, quarter_turns};

const POINTS_PER_MM: f32 = 72.0 / 25.4;
const COLORS: [[u8; 3]; 3] = [[110, 110, 110], [200, 30, 30], [30, 80, 200]];

/// The visible part of a page, and how it is turned.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct View {
    left: f32,
    bottom: f32,
    /// As in the file, before turning.
    w: f32,
    h: f32,
    turns: u8,
}

impl View {
    pub fn of(document: &Document, page: ObjectId) -> Self {
        let area = |key: &[u8]| {
            let list = inherited(document, page, key)?;
            let numbers: Vec<f32> = list
                .as_array()
                .ok()?
                .iter()
                .filter_map(|n| document.dereference(n).ok()?.1.as_float().ok())
                .collect();
            let [a, b, c, d] = numbers[..] else { return None };
            let area = [a.min(c), b.min(d), a.max(c), b.max(d)];
            (area[2] - area[0] > 1.0 && area[3] - area[1] > 1.0).then_some(area)
        };
        let paper = area(b"MediaBox").unwrap_or([0.0, 0.0, 612.0, 792.0]);
        let mut seen = area(b"CropBox").unwrap_or(paper);
        // Only what is on the paper counts.
        let both =
            [seen[0].max(paper[0]), seen[1].max(paper[1]), seen[2].min(paper[2]), seen[3].min(paper[3])];
        seen = if both[2] - both[0] > 1.0 && both[3] - both[1] > 1.0 { both } else { paper };
        Self {
            left: seen[0],
            bottom: seen[1],
            w: seen[2] - seen[0],
            h: seen[3] - seen[1],
            turns: quarter_turns(document, page),
        }
    }

    /// Width and height as the reader sees them.
    pub fn size(&self) -> (f32, f32) {
        if self.turns % 2 == 1 { (self.h, self.w) } else { (self.w, self.h) }
    }

    /// From places as seen, with 0, 0 at the bottom left, to places in the file.
    fn matrix(&self) -> [f32; 6] {
        let (l, b, w, h) = (self.left, self.bottom, self.w, self.h);
        match self.turns {
            1 => [0.0, 1.0, -1.0, 0.0, l + w, b],
            2 => [-1.0, 0.0, 0.0, -1.0, l + w, b + h],
            3 => [0.0, -1.0, 1.0, 0.0, l, b + h],
            _ => [1.0, 0.0, 0.0, 1.0, l, b],
        }
    }

    fn place(&self, x: f32, y: f32) -> (f32, f32) {
        let [a, b, c, d, e, f] = self.matrix();
        (a * x + c * y + e, b * x + d * y + f)
    }
}

/// What the pages chosen are drawn with.
pub enum Resource {
    Picture(ObjectId),
    Font(ObjectId),
}

/// Draw over a page. `content` uses places as seen, and `RustyDash` as the name of
/// the resource.
pub fn overlay(
    document: &mut Document,
    page: ObjectId,
    content: &str,
    resource: &Resource,
) -> Result<(), String> {
    let failed = |e: lopdf::Error| format!("A page could not be changed: {e}");
    let own = |value: Option<Object>| value.and_then(|v| v.as_dict().cloned().ok()).unwrap_or_default();
    let mut resources = own(inherited(document, page, b"Resources"));
    let (group, id) = match resource {
        Resource::Picture(id) => ("XObject", *id),
        Resource::Font(id) => ("Font", *id),
    };
    let mut entries: Dictionary = own(resources.get_deref(group.as_bytes(), document).ok().cloned());
    let name = (0..).map(|n| format!("RustyDash{n}")).find(|n| !entries.has(n.as_bytes())).expect("endless");
    entries.set(name.as_bytes(), id);
    resources.set(group, entries);

    let view = View::of(document, page);
    // A page may leave its own settings behind; count what it did not close.
    let balance = Content::decode(&document.get_page_content(page)).map_or(0, |content| {
        content.operations.iter().fold(0i32, |open, o| match &*o.operator {
            "q" => open + 1,
            "Q" => (open - 1).max(0),
            _ => open,
        })
    });
    let mut parts = Vec::new();
    match document.get_dictionary(page).map_err(failed)?.get(b"Contents") {
        Ok(Object::Reference(id)) => match document.get_object(*id) {
            Ok(Object::Array(list)) => parts.clone_from(list),
            Ok(Object::Stream(_)) => parts.push(Object::Reference(*id)),
            _ => {}
        },
        Ok(Object::Array(list)) => parts.clone_from(list),
        _ => {}
    }
    let matrix = view.matrix().map(|n| format!("{n:.4}")).join(" ");
    let close = "Q ".repeat(balance.clamp(0, 100) as usize + 1);
    let drawn = format!("\n{close}\nq {matrix} cm {} Q\n", content.replace("RustyDash", &name));
    let mut stream = |text: String| document.add_object(Stream::new(Dictionary::new(), text.into_bytes()));
    let (start, end) = (stream("q\n".into()), stream(drawn));
    parts.insert(0, start.into());
    parts.push(end.into());
    let page = document.get_dictionary_mut(page).map_err(failed)?;
    page.set("Contents", parts);
    page.set("Resources", resources);
    Ok(())
}

fn chosen_ids(document: &Document, chosen: &[u32]) -> Vec<ObjectId> {
    let ids: Vec<ObjectId> = document.page_iter().collect();
    chosen.iter().filter_map(|p| ids.get(*p as usize).copied()).collect()
}

pub fn watermark(document: &mut Document, form: &Form, chosen: &[u32]) -> Result<(), String> {
    let text = form.text("text").trim();
    if text.is_empty() {
        return Err("Type the text of the watermark".into());
    }
    let mask = letters::draw(text, 160).ok_or("Windows could not draw this text")?;
    let strength = [0.14, 0.28, 0.5][form.choice("strength").min(2)];
    let alpha = mask.alpha.iter().map(|a| (f32::from(*a) * strength) as u8).collect();
    let color = COLORS[form.choice("color").min(2)];
    let picture = add_picture(document, 1, 1, color.to_vec(), Some((mask.width, mask.height, alpha)));
    let ratio = mask.height as f32 / mask.width as f32;
    for page in chosen_ids(document, chosen) {
        let (w, h) = View::of(document, page).size();
        let (sin, cos, x, y, width);
        match form.choice("place") {
            0 => {
                // Along the diagonal, short enough to stay on the page.
                let length = w.hypot(h);
                (sin, cos) = (h / length, w / length);
                width = (length * 0.8).min(h * 0.6 / ratio);
                (x, y) = (w / 2.0, h / 2.0);
            }
            place => {
                (sin, cos) = (0.0, 1.0);
                width =
                    if place == 1 { (w * 0.8).min(h * 0.4 / ratio) } else { (w * 0.5).min(h * 0.05 / ratio) };
                x = w / 2.0;
                y = match place {
                    1 => h / 2.0,
                    2 => h - width * ratio / 2.0 - 14.0,
                    _ => width * ratio / 2.0 + 14.0,
                };
            }
        }
        let (a, b) = (width * cos, width * sin);
        let (c, d) = (-width * ratio * sin, width * ratio * cos);
        let (e, f) = (x - (a + c) / 2.0, y - (b + d) / 2.0);
        let content = format!("{a:.3} {b:.3} {c:.3} {d:.3} {e:.3} {f:.3} cm /RustyDash Do");
        overlay(document, page, &content, &Resource::Picture(picture))?;
    }
    Ok(())
}

pub fn numbers(document: &mut Document, form: &Form, chosen: &[u32]) -> Result<(), String> {
    const SIZE: f32 = 10.0;
    /// Half a centimetre from the edge does not print everywhere.
    const EDGE: f32 = 26.0;
    let first: usize =
        latin_digits(form.text("first")).trim().parse().map_err(|_| "The first number is not a number")?;
    let mut font = Dictionary::new();
    font.set("Type", "Font");
    font.set("Subtype", "Type1");
    font.set("BaseFont", "Helvetica");
    let font = document.add_object(font);
    let last = first + chosen.len().saturating_sub(1);
    for (index, page) in chosen_ids(document, chosen).into_iter().enumerate() {
        let number = first + index;
        let text = match form.choice("style") {
            1 => format!("{number} / {last}"),
            2 => format!("- {number} -"),
            _ => number.to_string(),
        };
        // Widths of these characters in Helvetica.
        let units: u32 = text
            .chars()
            .map(|c| {
                if c.is_ascii_digit() {
                    556
                } else if c == '-' {
                    333
                } else {
                    278
                }
            })
            .sum();
        let width = units as f32 / 1000.0 * SIZE;
        let (w, h) = View::of(document, page).size();
        let x = match form.choice("side") {
            0 => EDGE,
            1 => (w - width) / 2.0,
            _ => w - EDGE - width,
        };
        let y = if form.choice("edge") == 0 { EDGE - SIZE * 0.3 } else { h - EDGE - SIZE * 0.4 };
        let content = format!("BT 0 g /RustyDash {SIZE} Tf {x:.2} {y:.2} Td ({text}) Tj ET");
        overlay(document, page, &content, &Resource::Font(font))?;
    }
    Ok(())
}

pub fn crop(document: &mut Document, form: &Form) -> Result<(), String> {
    let mut margins = [0.0f32; 4];
    for (margin, key) in margins.iter_mut().zip(["left", "bottom", "right", "top"]) {
        let text = latin_digits(form.text(key)).replace('٫', ".");
        let mm: f32 = if text.trim().is_empty() { 0.0 } else { text.trim().parse().unwrap_or(-1.0) };
        if !(0.0..=1000.0).contains(&mm) {
            return Err("Write the margins as millimetres, such as 10".into());
        }
        *margin = mm * POINTS_PER_MM;
    }
    if margins.iter().all(|m| *m == 0.0) {
        return Err("All margins are 0, so nothing would be cut".into());
    }
    let ids: Vec<ObjectId> = document.page_iter().collect();
    for page in ids {
        let view = View::of(document, page);
        let (w, h) = view.size();
        let [left, bottom, right, top] = margins;
        if w - left - right < 10.0 || h - bottom - top < 10.0 {
            return Err("The margins are larger than a page".into());
        }
        let (x0, y0) = view.place(left, bottom);
        let (x1, y1) = view.place(w - right, h - top);
        let area: Vec<Object> = [x0.min(x1), y0.min(y1), x0.max(x1), y0.max(y1)].map(Object::from).into();
        if let Ok(page) = document.get_dictionary_mut(page) {
            page.set("CropBox", area);
        }
    }
    Ok(())
}

/// Add an RGB picture, with transparency of any size.
pub fn add_picture(
    document: &mut Document,
    width: u32,
    height: u32,
    rgb: Vec<u8>,
    alpha: Option<(u32, u32, Vec<u8>)>,
) -> ObjectId {
    let object = |width: u32, height: u32, space: &str, data: Vec<u8>| {
        let mut dict = Dictionary::new();
        dict.set("Type", "XObject");
        dict.set("Subtype", "Image");
        dict.set("Width", width);
        dict.set("Height", height);
        dict.set("ColorSpace", space);
        dict.set("BitsPerComponent", 8);
        let mut stream = Stream::new(dict, data);
        let _ = stream.compress();
        stream
    };
    let mask = alpha.map(|(w, h, data)| document.add_object(object(w, h, "DeviceGray", data)));
    let mut picture = object(width, height, "DeviceRGB", rgb);
    if let Some(mask) = mask {
        picture.dict.set("SMask", mask);
    }
    document.add_object(picture)
}

/// Text as a picture, drawn by Windows, which joins Arabic letters and finds a
/// font for every script.
pub mod letters {
    use std::ptr::null_mut;

    use windows_sys::Win32::Foundation::RECT;
    use windows_sys::Win32::Graphics::Gdi::{
        ANTIALIASED_QUALITY, BI_RGB, BITMAPINFO, BITMAPINFOHEADER, CreateCompatibleDC, CreateDIBSection,
        CreateFontW, DEFAULT_CHARSET, DIB_RGB_COLORS, DT_CALCRECT, DT_NOPREFIX, DT_RTLREADING, DT_SINGLELINE,
        DeleteDC, DeleteObject, DrawTextW, FW_SEMIBOLD, GdiFlush, SelectObject, SetBkMode, SetTextColor,
        TRANSPARENT,
    };

    use crate::os::wide;

    pub struct Mask {
        pub width: u32,
        pub height: u32,
        /// How much of each pixel is covered.
        pub alpha: Vec<u8>,
    }

    pub fn draw(text: &str, size: i32) -> Option<Mask> {
        // Longer text would need a picture of many megabytes.
        let text: String = text.chars().filter(|c| !c.is_control()).take(120).collect();
        let is_rtl =
            text.chars().find(|c| c.is_alphabetic()).is_some_and(|c| ('\u{590}'..'\u{900}').contains(&c));
        let mut text = wide(&text);
        text.pop();
        let format = DT_SINGLELINE | DT_NOPREFIX | if is_rtl { DT_RTLREADING } else { 0 };
        // SAFETY: every handle is checked and freed; the bitmap has the size
        // that is read from it, and drawing is finished before reading.
        unsafe {
            let screen = CreateCompatibleDC(null_mut());
            if screen.is_null() {
                return None;
            }
            let face = wide("Segoe UI");
            let font = CreateFontW(
                -size,
                0,
                0,
                0,
                FW_SEMIBOLD as i32,
                0,
                0,
                0,
                DEFAULT_CHARSET.into(),
                0,
                0,
                ANTIALIASED_QUALITY.into(),
                0,
                face.as_ptr(),
            );
            let old_font = SelectObject(screen, font);
            let mut area = RECT::default();
            DrawTextW(screen, text.as_mut_ptr(), text.len() as i32, &mut area, format | DT_CALCRECT);
            // Letters may reach beyond their box.
            let pad = size / 6;
            let (width, height) = ((area.right + 2 * pad).clamp(1, 20_000), (area.bottom).clamp(1, 1000));
            let header = BITMAPINFOHEADER {
                biSize: size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: width,
                biHeight: -height,
                biPlanes: 1,
                biBitCount: 32,
                biCompression: BI_RGB,
                ..Default::default()
            };
            let info = BITMAPINFO { bmiHeader: header, ..Default::default() };
            let mut bits = null_mut();
            let bitmap = CreateDIBSection(screen, &info, DIB_RGB_COLORS, &mut bits, null_mut(), 0);
            let mut mask = None;
            if !bitmap.is_null() && !bits.is_null() {
                let old = SelectObject(screen, bitmap);
                SetBkMode(screen, TRANSPARENT as i32);
                SetTextColor(screen, 0x00FF_FFFF);
                let mut place = RECT { left: pad, top: 0, right: width - pad, bottom: height };
                DrawTextW(screen, text.as_mut_ptr(), text.len() as i32, &mut place, format);
                GdiFlush();
                let pixels = std::slice::from_raw_parts(bits.cast::<[u8; 4]>(), (width * height) as usize);
                let alpha: Vec<u8> = pixels.iter().map(|p| p[1]).collect();
                if alpha.iter().any(|a| *a > 0) {
                    mask = Some(Mask { width: width as u32, height: height as u32, alpha });
                }
                SelectObject(screen, old);
            }
            if !bitmap.is_null() {
                DeleteObject(bitmap);
            }
            SelectObject(screen, old_font);
            DeleteObject(font);
            DeleteDC(screen);
            mask
        }
    }
}
