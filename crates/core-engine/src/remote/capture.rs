//! Pictures of a screen or a window, and which parts of them are new.

use std::time::{Duration, Instant};

use image::ExtendedColorType;
use image::codecs::jpeg::JpegEncoder;
use rayon::prelude::*;
use windows_sys::Win32::Foundation::{HWND, LPARAM, POINT, RECT};
use windows_sys::Win32::Graphics::Dwm::{DWMWA_EXTENDED_FRAME_BOUNDS, DwmGetWindowAttribute};
use windows_sys::Win32::Graphics::Gdi::{
    BITMAPINFO, BITMAPINFOHEADER, BitBlt, CreateCompatibleDC, CreateDIBSection, DIB_RGB_COLORS, DeleteDC,
    DeleteObject, EnumDisplayMonitors, GdiFlush, GetDC, GetMonitorInfoW, HALFTONE, HBITMAP, HDC, HMONITOR,
    MONITORINFO, ReleaseDC, SRCCOPY, SelectObject, SetBrushOrgEx, SetStretchBltMode, StretchBlt,
};
use windows_sys::Win32::Storage::Xps::PrintWindow;
use windows_sys::Win32::UI::WindowsAndMessaging::{
    GA_ROOTOWNER, GetAncestor, GetCursorPos, GetForegroundWindow, GetWindowRect, IsHungAppWindow, IsIconic,
    IsWindow, MONITORINFOF_PRIMARY,
};

use crate::windows::WindowId;

/// Also what programs draw with the graphics card.
const PW_RENDERFULLCONTENT: u32 = 2;
const TILE: usize = 128;
/// Parts that moved are sent rough, and again sharp once they rest.
const REST: Duration = Duration::from_millis(350);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Target {
    /// By number, the main one first.
    Screen(usize),
    Window(WindowId),
}

/// Pixels of the desktop, across all screens.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Place {
    pub x: i32,
    pub y: i32,
    pub width: i32,
    pub height: i32,
}

impl Place {
    fn of(r: &RECT) -> Self {
        Self { x: r.left, y: r.top, width: r.right - r.left, height: r.bottom - r.top }
    }

    /// From parts of 65535, as the phone counts.
    pub fn at(&self, x: u16, y: u16) -> (i32, i32) {
        let on = |start: i32, size: i32, part: u16| {
            start + (i64::from(part) * i64::from((size - 1).max(0)) / 65535) as i32
        };
        (on(self.x, self.width, x), on(self.y, self.height, y))
    }

    /// The other way; `None` outside.
    pub fn part(&self, x: i32, y: i32) -> Option<(u16, u16)> {
        let (dx, dy) = (x - self.x, y - self.y);
        if dx < 0 || dy < 0 || dx >= self.width || dy >= self.height {
            return None;
        }
        let part = |d: i32, size: i32| (i64::from(d) * 65535 / i64::from((size - 1).max(1))) as u16;
        Some((part(dx, self.width), part(dy, self.height)))
    }
}

/// All screens, the main one first.
pub fn screens() -> Vec<Place> {
    unsafe extern "system" fn add(monitor: HMONITOR, _: HDC, _: *mut RECT, list: LPARAM) -> i32 {
        let mut info = MONITORINFO { cbSize: size_of::<MONITORINFO>() as u32, ..Default::default() };
        // SAFETY: `list` is the vector passed below; the structure knows its size.
        unsafe {
            if GetMonitorInfoW(monitor, &mut info) != 0 {
                let is_main = info.dwFlags & MONITORINFOF_PRIMARY != 0;
                (*(list as *mut Vec<(bool, Place)>)).push((!is_main, Place::of(&info.rcMonitor)));
            }
        }
        1
    }
    let mut found: Vec<(bool, Place)> = Vec::new();
    // SAFETY: the callback only runs during this call.
    unsafe {
        EnumDisplayMonitors(std::ptr::null_mut(), std::ptr::null(), Some(add), (&raw mut found) as LPARAM)
    };
    found.sort_by_key(|(later, place)| (*later, place.x, place.y));
    found.into_iter().map(|(_, place)| place).collect()
}

/// Whether the user would see this window, or a question it asks, in front.
pub fn is_in_front(window: WindowId) -> bool {
    // SAFETY: both calls tolerate any handle.
    unsafe {
        let front = GetForegroundWindow();
        front as WindowId == window || GetAncestor(front, GA_ROOTOWNER) as WindowId == window
    }
}

pub fn cursor() -> (i32, i32) {
    let mut at = POINT::default();
    // SAFETY: writes one POINT.
    unsafe { GetCursorPos(&mut at) };
    (at.x, at.y)
}

/// Memory that Windows can draw into and we can read.
struct Canvas {
    dc: HDC,
    bitmap: HBITMAP,
    bits: *const u8,
    width: i32,
    height: i32,
}

impl Canvas {
    fn new(width: i32, height: i32) -> Option<Self> {
        let header = BITMAPINFOHEADER {
            biSize: size_of::<BITMAPINFOHEADER>() as u32,
            biWidth: width,
            // Negative: the first row is the top one.
            biHeight: -height,
            biPlanes: 1,
            biBitCount: 32,
            ..Default::default()
        };
        let info = BITMAPINFO { bmiHeader: header, ..Default::default() };
        let mut bits = std::ptr::null_mut();
        // SAFETY: `info` describes the bitmap; both handles are freed in `drop`.
        unsafe {
            let dc = CreateCompatibleDC(std::ptr::null_mut());
            let bitmap = CreateDIBSection(dc, &info, DIB_RGB_COLORS, &mut bits, std::ptr::null_mut(), 0);
            if bitmap.is_null() || bits.is_null() {
                DeleteDC(dc);
                return None;
            }
            SelectObject(dc, bitmap);
            SetStretchBltMode(dc, HALFTONE);
            SetBrushOrgEx(dc, 0, 0, std::ptr::null_mut());
            Some(Self { dc, bitmap, bits: bits.cast(), width, height })
        }
    }

    /// Keep the old one when it has the right size.
    fn sized(old: &mut Option<Self>, width: i32, height: i32) -> Option<&Self> {
        if old.as_ref().is_none_or(|c| (c.width, c.height) != (width, height)) {
            *old = None;
            *old = Self::new(width, height);
        }
        old.as_ref()
    }

    fn pixels(&self) -> &[u8] {
        // SAFETY: the bitmap has this many bytes and lives as long as `self`.
        // GDI may still be drawing until it is told to finish.
        unsafe {
            GdiFlush();
            std::slice::from_raw_parts(self.bits, self.width as usize * self.height as usize * 4)
        }
    }
}

impl Drop for Canvas {
    fn drop(&mut self) {
        // SAFETY: both were created in `new`.
        unsafe {
            DeleteDC(self.dc);
            DeleteObject(self.bitmap);
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Trouble {
    /// The window was closed.
    Gone,
    Minimized,
    /// The lock screen, or a question of Windows for an administrator.
    Locked,
}

#[derive(Default)]
pub struct Camera {
    picture: Option<Canvas>,
    whole: Option<Canvas>,
}

pub struct Shot<'a> {
    pub place: Place,
    pub pixels: &'a [u8],
    pub width: usize,
    pub height: usize,
    /// Drawn by the program itself, because something covers the window. Slow.
    pub is_covered: bool,
}

impl Camera {
    pub fn take(&mut self, target: Target, widest: i32) -> Result<Shot<'_>, Trouble> {
        let (place, covered) = match target {
            Target::Screen(number) => {
                let screens = screens();
                (*screens.get(number).or(screens.first()).ok_or(Trouble::Locked)?, None)
            }
            Target::Window(window) => {
                let place = frame(window)?;
                (place, (!is_in_front(window)).then_some(window))
            }
        };
        if place.width < 1 || place.height < 1 {
            return Err(Trouble::Gone);
        }
        let scale = (f64::from(widest) / f64::from(place.width.max(place.height))).min(1.0);
        let size = |n: i32| ((f64::from(n) * scale).round() as i32).max(1);
        let (width, height) = (size(place.width), size(place.height));
        let picture = Canvas::sized(&mut self.picture, width, height).ok_or(Trouble::Locked)?;
        let copy = |from: HDC, x: i32, y: i32| {
            // SAFETY: both contexts are alive; places outside are left out.
            unsafe {
                if scale < 1.0 {
                    let (w, h) = (place.width, place.height);
                    StretchBlt(picture.dc, 0, 0, width, height, from, x, y, w, h, SRCCOPY) != 0
                } else {
                    BitBlt(picture.dc, 0, 0, width, height, from, x, y, SRCCOPY) != 0
                }
            }
        };
        let is_done = if let Some(window) = covered {
            let mut outer = RECT::default();
            // SAFETY: a stale handle makes the calls fail. A window that does
            // not answer would keep us waiting, so it is not asked.
            unsafe {
                if GetWindowRect(window as HWND, &mut outer) == 0 {
                    return Err(Trouble::Gone);
                }
                let outer = Place::of(&outer);
                let whole = Canvas::sized(&mut self.whole, outer.width, outer.height).ok_or(Trouble::Gone)?;
                if IsHungAppWindow(window as HWND) == 0 {
                    PrintWindow(window as HWND, whole.dc, PW_RENDERFULLCONTENT);
                }
                copy(whole.dc, place.x - outer.x, place.y - outer.y)
            }
        } else {
            // SAFETY: the context is released below.
            let screen = unsafe { GetDC(std::ptr::null_mut()) };
            let is_done = !screen.is_null() && copy(screen, place.x, place.y);
            // SAFETY: as above.
            unsafe { ReleaseDC(std::ptr::null_mut(), screen) };
            is_done
        };
        if !is_done {
            return Err(Trouble::Locked);
        }
        Ok(Shot {
            place,
            pixels: picture.pixels(),
            width: width as usize,
            height: height as usize,
            is_covered: covered.is_some(),
        })
    }
}

/// Where a window is, without its invisible border.
fn frame(window: WindowId) -> Result<Place, Trouble> {
    let window = window as HWND;
    let mut rect = RECT::default();
    // SAFETY: stale handles make the calls fail; the size describes `rect`.
    unsafe {
        if IsWindow(window) == 0 {
            return Err(Trouble::Gone);
        }
        if IsIconic(window) != 0 {
            return Err(Trouble::Minimized);
        }
        let size = size_of::<RECT>() as u32;
        let bounds = DWMWA_EXTENDED_FRAME_BOUNDS as u32;
        if DwmGetWindowAttribute(window, bounds, (&raw mut rect).cast(), size) != 0
            && GetWindowRect(window, &mut rect) == 0
        {
            return Err(Trouble::Gone);
        }
    }
    Ok(Place::of(&rect))
}

/// Part of a picture to send.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Part {
    pub x: usize,
    pub y: usize,
    pub width: usize,
    pub height: usize,
    pub is_sharp: bool,
}

/// What the phone has already.
#[derive(Default)]
pub struct Seen {
    width: usize,
    height: usize,
    pixels: Vec<u8>,
    /// Since when a tile has been there in rough quality.
    rough: Vec<Option<Instant>>,
}

impl Seen {
    pub fn forget(&mut self) {
        *self = Self::default();
    }

    /// Parts that changed, or can now be shown sharp. Counts them as sent.
    pub fn update(&mut self, pixels: &[u8], width: usize, height: usize, now: Instant) -> Vec<Part> {
        let columns = width.div_ceil(TILE);
        let is_new = (self.width, self.height) != (width, height);
        if is_new {
            (self.width, self.height) = (width, height);
            self.pixels = pixels.to_vec();
            self.rough = vec![None; columns * height.div_ceil(TILE)];
        }
        let mut parts: Vec<Part> = Vec::new();
        for (index, rough) in self.rough.iter_mut().enumerate() {
            let (x, y) = (index % columns * TILE, index / columns * TILE);
            let (w, h) = (TILE.min(width - x), TILE.min(height - y));
            let mut changed = is_new;
            for line in y..y + h {
                let row = (line * width + x) * 4..(line * width + x + w) * 4;
                if self.pixels[row.clone()] != pixels[row.clone()] {
                    self.pixels[row.clone()].copy_from_slice(&pixels[row]);
                    changed = true;
                }
            }
            let is_sharp = if changed {
                *rough = Some(now);
                false
            } else if rough.is_some_and(|since| now.duration_since(since) >= REST) {
                *rough = None;
                true
            } else {
                continue;
            };
            // Neighbours travel together.
            match parts.last_mut() {
                Some(last) if last.y == y && last.x + last.width == x && last.is_sharp == is_sharp => {
                    last.width += w;
                }
                _ => parts.push(Part { x, y, width: w, height: h, is_sharp }),
            }
        }
        parts
    }

    /// Something will have to be sent sharp soon.
    pub fn is_rough(&self) -> bool {
        self.rough.iter().any(Option::is_some)
    }
}

/// The parts as JPEG, in the same order.
pub fn compress(pixels: &[u8], width: usize, parts: &[Part], rough: u8, sharp: u8) -> Vec<Vec<u8>> {
    parts
        .par_iter()
        .map(|part| {
            let mut colors = Vec::with_capacity(part.width * part.height * 3);
            for line in part.y..part.y + part.height {
                let start = (line * width + part.x) * 4;
                for [blue, green, red, _] in pixels[start..start + part.width * 4].as_chunks::<4>().0 {
                    colors.extend([*red, *green, *blue]);
                }
            }
            let mut out = Vec::new();
            let quality = if part.is_sharp { sharp } else { rough };
            let mut encoder = JpegEncoder::new_with_quality(&mut out, quality);
            let _ = encoder.encode(&colors, part.width as u32, part.height as u32, ExtendedColorType::Rgb8);
            out
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_what_changed_is_sent() {
        let (width, height) = (300, 200);
        let mut pixels = vec![9u8; width * height * 4];
        let (mut seen, start) = (Seen::default(), Instant::now());
        let part = |x, y, width, height, is_sharp| Part { x, y, width, height, is_sharp };
        let whole = |is_sharp| vec![part(0, 0, 300, 128, is_sharp), part(0, 128, 300, 72, is_sharp)];
        assert_eq!(seen.update(&pixels, width, height, start), whole(false));
        assert!(seen.is_rough() && seen.update(&pixels, width, height, start).is_empty());
        let later = start + REST;
        assert_eq!(seen.update(&pixels, width, height, later), whole(true));
        assert!(!seen.is_rough());
        // One pixel in the last tile.
        *pixels.last_mut().unwrap() = 1;
        assert_eq!(seen.update(&pixels, width, height, later), [part(256, 128, 44, 72, false)]);
        seen.forget();
        assert_eq!(seen.update(&pixels, width, height, later).len(), 2);
        let sent = compress(&pixels, width, &whole(false), 60, 90);
        let sizes: Vec<_> = sent
            .iter()
            .map(|d| image::load_from_memory(d).map(|i| (i.width(), i.height())).unwrap())
            .collect();
        assert_eq!(sizes, [(300, 128), (300, 72)]);
    }

    #[test]
    fn places_go_both_ways() {
        let place = Place { x: -100, y: 50, width: 1366, height: 768 };
        assert_eq!((place.at(0, 0), place.at(65535, 65535)), ((-100, 50), (1265, 817)));
        for (x, y) in [(-100, 50), (1265, 817), (400, 333)] {
            let (px, py) = place.part(x, y).unwrap();
            let (bx, by) = place.at(px, py);
            assert!((bx - x).abs() <= 1 && (by - y).abs() <= 1);
        }
        assert_eq!((place.part(-101, 60), place.part(0, 818)), (None, None));
    }

    #[test]
    fn screens_and_windows_that_are_gone() {
        assert!(matches!(Camera::default().take(Target::Window(1), 1000), Err(Trouble::Gone)));
        let Some(main) = screens().first().copied() else { return };
        assert!(main.width > 0 && main.height > 0);
        // Fails on a locked computer, which is fine.
        if let Ok(shot) = Camera::default().take(Target::Screen(0), 640) {
            assert!(shot.width.max(shot.height) <= 640);
            assert_eq!(shot.pixels.len(), shot.width * shot.height * 4);
        }
    }
}
