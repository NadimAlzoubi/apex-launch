//! The icons Explorer shows, loaded on a worker thread.

use std::collections::HashMap;

use core_engine::filters::Kind;
use core_engine::index::Hit;
use crossbeam_channel::{Receiver, Sender, unbounded};
use eframe::egui::{self, ColorImage, TextureHandle, TextureId, TextureOptions};
use windows::Win32::Foundation::SIZE;
use windows::Win32::Graphics::Gdi::{
    BI_RGB, BITMAP, BITMAPINFO, BITMAPINFOHEADER, DIB_RGB_COLORS, DeleteObject, GetDC, GetDIBits, GetObjectW,
    ReleaseDC,
};
use windows::Win32::System::Com::{COINIT_APARTMENTTHREADED, CoInitializeEx};
use windows::Win32::UI::Shell::{
    IShellItemImageFactory, SHCreateItemFromParsingName, SIIGBF, SIIGBF_ICONONLY, SIIGBF_THUMBNAILONLY,
};
use windows::core::PCWSTR;

use super::switcher::OpenWindow;
use super::wide;

/// Enough for 28 points on a 175% display.
const SIZE_PIXELS: i32 = 48;
const MOST_CACHED: usize = 400;
const SETTINGS_APP: &str =
    r"shell:AppsFolder\windows.immersivecontrolpanel_cw5n1h2txyewy!microsoft.windows.immersivecontrolpanel";

pub struct Icons {
    /// `None` while loading, and for good when there is no icon.
    loaded: HashMap<String, Option<TextureHandle>>,
    requests: Sender<(String, String)>,
    results: Receiver<(String, ColorImage)>,
}

impl Icons {
    pub fn start(ctx: egui::Context) -> Self {
        let (requests, incoming) = unbounded::<(String, String)>();
        let (outgoing, results) = unbounded();
        std::thread::spawn(move || {
            prepare_thread();
            for (key, item) in incoming {
                if let Some(image) = load(&item) {
                    if outgoing.send((key, image)).is_err() {
                        return;
                    }
                    ctx.request_repaint();
                }
            }
        });
        Self { loaded: HashMap::new(), requests, results }
    }

    /// Call once per frame.
    pub fn receive(&mut self, ctx: &egui::Context) {
        for (key, image) in self.results.try_iter() {
            let texture = ctx.load_texture(&key, image, TextureOptions::LINEAR);
            self.loaded.insert(key, Some(texture));
        }
    }

    /// Call while hidden, so that nothing visible loses its icon.
    pub fn trim(&mut self) {
        if self.loaded.len() > MOST_CACHED {
            self.loaded.clear();
        }
    }

    fn get(&mut self, key: String, item: &str) -> Option<TextureId> {
        if let Some(icon) = self.loaded.get(&key) {
            return icon.as_ref().map(TextureHandle::id);
        }
        let _ = self.requests.send((key.clone(), item.into()));
        self.loaded.insert(key, None);
        None
    }

    pub fn of_window(&mut self, window: &OpenWindow) -> Option<TextureId> {
        if window.program.is_empty() { None } else { self.get(window.program.clone(), &window.program) }
    }

    pub fn of_hit(&mut self, hit: &Hit) -> Option<TextureId> {
        let (key, item) = source(hit)?;
        self.get(key, &item)
    }
}

/// Cache key and shell name. Files of one type share an icon, apart from those
/// that carry their own.
fn source(hit: &Hit) -> Option<(String, String)> {
    let path = &hit.path;
    let on_drive = path.get(1..3) == Some(":\\");
    match hit.kind {
        Kind::App if path.starts_with("ms-settings:") => Some((SETTINGS_APP.into(), SETTINGS_APP.into())),
        Kind::App if on_drive => Some((path.clone(), path.clone())),
        Kind::App => Some((path.clone(), format!("shell:AppsFolder\\{path}"))),
        // Folders have a painted icon. A server might not answer.
        Kind::Folder => None,
        _ if !on_drive => None,
        _ => {
            let extension = hit.name.rsplit_once('.')?.1.to_lowercase();
            let own = matches!(&*extension, "exe" | "lnk" | "ico" | "url" | "scr" | "msc" | "appref-ms");
            Some((if own { path.clone() } else { format!(".{extension}") }, path.clone()))
        }
    }
}

/// Call first on a thread that loads images, and lives as long as the app.
pub fn prepare_thread() {
    // SAFETY: first COM call on this thread.
    let _ = unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED) };
}

/// For a thread that loads an image only now and then.
#[cfg(feature = "tool-phone")]
pub fn with_com<T>(work: impl FnOnce() -> T) -> T {
    // SAFETY: every successful start is paired with an end on this thread, and
    // nothing of COM outlives `work`.
    let started = unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED) };
    let result = work();
    if started.is_ok() {
        // SAFETY: see above.
        unsafe { windows::Win32::System::Com::CoUninitialize() };
    }
    result
}

fn load(item: &str) -> Option<ColorImage> {
    image(item, SIZE_PIXELS, SIIGBF_ICONONLY)
}

/// The picture Explorer shows instead of an icon, at most `side` pixels.
pub fn thumbnail(path: &str, side: i32) -> Option<ColorImage> {
    image(path, side, SIIGBF_THUMBNAILONLY)
}

fn image(item: &str, side: i32, flags: SIIGBF) -> Option<ColorImage> {
    let name = wide(item);
    let (mut pixels, width, height);
    // SAFETY: COM is initialised on this thread; the bitmap and the device
    // context are released; `pixels` holds the size described in `info`.
    unsafe {
        let factory: IShellItemImageFactory =
            SHCreateItemFromParsingName(PCWSTR(name.as_ptr()), None).ok()?;
        let bitmap = factory.GetImage(SIZE { cx: side, cy: side }, flags).ok()?;
        let mut shape = BITMAP::default();
        let size = size_of::<BITMAP>() as i32;
        let known = GetObjectW(bitmap.into(), size, Some((&raw mut shape).cast())) != 0;
        (width, height) = (shape.bmWidth, shape.bmHeight.abs());
        if !known || !(1..=4096).contains(&width) || !(1..=4096).contains(&height) {
            let _ = DeleteObject(bitmap.into());
            return None;
        }
        pixels = vec![0u8; width as usize * height as usize * 4];
        let mut info = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: width,
                biHeight: -height, // top row first
                biPlanes: 1,
                biBitCount: 32,
                biCompression: BI_RGB.0,
                ..Default::default()
            },
            ..Default::default()
        };
        let screen = GetDC(None);
        let rows = GetDIBits(
            screen,
            bitmap,
            0,
            height as u32,
            Some(pixels.as_mut_ptr().cast()),
            &mut info,
            DIB_RGB_COLORS,
        );
        ReleaseDC(None, screen);
        let _ = DeleteObject(bitmap.into());
        if rows != height {
            return None;
        }
    }
    let opaque = pixels.as_chunks::<4>().0.iter().all(|p| p[3] == 0);
    for pixel in pixels.as_chunks_mut::<4>().0 {
        pixel.swap(0, 2); // BGRA to RGBA
        if opaque {
            pixel[3] = 255;
        }
    }
    Some(ColorImage::from_rgba_premultiplied([width as usize, height as usize], &pixels))
}

/// Pixels as egui takes them.
#[cfg(feature = "tool-pdf")]
pub fn picture((width, height): (u32, u32), pixels: &[u8]) -> ColorImage {
    ColorImage::from_rgba_unmultiplied([width as usize, height as usize], pixels)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn loads_a_real_icon() {
        // SAFETY: first COM call on this test's thread.
        let _ = unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED) };
        let image = load(&format!(r"{}\explorer.exe", std::env::var("SystemRoot").unwrap())).unwrap();
        let visible = image.pixels().iter().filter(|p| p.a() > 0).count();
        assert!(visible > 200 && visible < image.pixels().len(), "{visible}");
        assert!(load(r"C:\no such file").is_none());
    }

    #[test]
    fn files_of_one_type_share_an_icon() {
        let key = |name: &str, kind| {
            let hit = Hit {
                name: name.into(),
                path: format!(r"C:\{name}"),
                kind,
                score: 0,
                highlight: vec![],
                detail: String::new(),
            };
            source(&hit).map(|(key, _)| key)
        };
        assert_eq!(key("a.PDF", Kind::Pdf).as_deref(), Some(".pdf"));
        assert_eq!(key("a.exe", Kind::Other).as_deref(), Some(r"C:\a.exe"));
        assert_eq!(key("README", Kind::Other), None);
        assert_eq!(key("a", Kind::Folder), None);
    }
}
