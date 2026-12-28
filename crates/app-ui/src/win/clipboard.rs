//! Plain-text clipboard access and paste-into-previous-window.

use std::time::{Duration, Instant};

use windows_sys::Win32::Foundation::{GlobalFree, HGLOBAL, HWND};
use windows_sys::Win32::System::DataExchange::{
    CloseClipboard, EmptyClipboard, GetClipboardData, GetClipboardOwner, IsClipboardFormatAvailable,
    OpenClipboard, RegisterClipboardFormatW, SetClipboardData,
};
use windows_sys::Win32::System::Memory::{GMEM_MOVEABLE, GlobalAlloc, GlobalLock, GlobalSize, GlobalUnlock};
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{KEYEVENTF_KEYUP, VK_CONTROL, VK_V};
use windows_sys::Win32::UI::WindowsAndMessaging::SetForegroundWindow;

use super::{WindowId, foreground_window, send_keys, wide};

const CF_UNICODETEXT: u32 = 13;
const CF_HDROP: u32 = 15;

struct Open;

impl Open {
    /// Other programs may hold the clipboard for a moment, so retry briefly.
    fn new(owner: WindowId) -> Option<Self> {
        for _ in 0..10 {
            // SAFETY: a null or valid window handle is allowed.
            if unsafe { OpenClipboard(owner as HWND) } != 0 {
                return Some(Self);
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        None
    }
}

impl Drop for Open {
    fn drop(&mut self) {
        // SAFETY: only constructed after OpenClipboard succeeded.
        unsafe { CloseClipboard() };
    }
}

fn format(name: &str) -> u32 {
    let name = wide(name);
    // SAFETY: `name` is NUL-terminated.
    unsafe { RegisterClipboardFormatW(name.as_ptr()) }
}

/// Copy the bytes of one clipboard format. The clipboard must be open.
fn data(_open: &Open, format: u32, max_bytes: usize) -> Option<Vec<u8>> {
    // SAFETY: the handle stays valid while the clipboard is open, and the
    // slice is bounded by the size of the allocation.
    unsafe {
        let handle = GetClipboardData(format) as HGLOBAL;
        if handle.is_null() {
            return None;
        }
        let size = GlobalSize(handle);
        if size > max_bytes {
            return None;
        }
        let pointer = GlobalLock(handle).cast::<u8>();
        if pointer.is_null() {
            return None;
        }
        let bytes = std::slice::from_raw_parts(pointer, size).to_vec();
        GlobalUnlock(handle);
        Some(bytes)
    }
}

fn decode_text(bytes: &[u8]) -> String {
    let units: Vec<u16> =
        bytes.as_chunks::<2>().0.iter().map(|c| u16::from_le_bytes(*c)).take_while(|&c| c != 0).collect();
    String::from_utf16_lossy(&units)
}

pub fn text(owner: WindowId) -> Option<String> {
    let open = Open::new(owner)?;
    data(&open, CF_UNICODETEXT, 8 << 20).map(|b| decode_text(&b))
}

/// Text for the history, honouring the formats that password managers and
/// Windows itself use to say "do not record this".
pub fn recordable_text(owner: WindowId, max_bytes: usize) -> Option<String> {
    let blocked = ["ExcludeClipboardContentFromMonitorProcessing", "Clipboard Viewer Ignore"].map(format);
    let may_include = format("CanIncludeInClipboardHistory");
    // SAFETY: these calls have no preconditions.
    let skip = unsafe {
        GetClipboardOwner() as WindowId == owner
            || IsClipboardFormatAvailable(CF_UNICODETEXT) == 0
            || blocked.iter().any(|&f| IsClipboardFormatAvailable(f) != 0)
    };
    if skip {
        return None;
    }
    let open = Open::new(owner)?;
    if data(&open, may_include, 64).is_some_and(|flag| flag.iter().take(4).all(|&b| b == 0)) {
        return None;
    }
    // UTF-16 needs up to two bytes per UTF-8 byte.
    data(&open, CF_UNICODETEXT, max_bytes.saturating_mul(2)).map(|b| decode_text(&b))
}

/// Put plain text, and nothing else, on the clipboard.
pub fn set_text(owner: WindowId, text: &str) -> bool {
    put(owner, CF_UNICODETEXT, &bytes(&wide(&text.replace("\r\n", "\n").replace('\n', "\r\n"))))
}

/// Put a file on the clipboard, as Ctrl+C in Explorer does.
pub fn set_file(owner: WindowId, path: &str) -> bool {
    // DROPFILES: offset of the names, a point, "not client area", "UTF-16".
    let header = [20u32, 0, 0, 0, 1];
    let mut data: Vec<u8> = header.into_iter().flat_map(u32::to_le_bytes).collect();
    data.extend(bytes(&wide(path)));
    data.extend([0, 0]); // the list ends with an empty name
    put(owner, CF_HDROP, &data)
}

fn bytes(units: &[u16]) -> Vec<u8> {
    units.iter().flat_map(|u| u.to_le_bytes()).collect()
}

/// Replace the clipboard contents with one format.
fn put(owner: WindowId, format: u32, data: &[u8]) -> bool {
    let Some(_open) = Open::new(owner) else { return false };
    // SAFETY: the allocation holds exactly `data`; ownership passes to the
    // system only when SetClipboardData succeeds, otherwise it is freed here.
    unsafe {
        let handle = GlobalAlloc(GMEM_MOVEABLE, data.len());
        if handle.is_null() {
            return false;
        }
        let pointer = GlobalLock(handle).cast::<u8>();
        if pointer.is_null() {
            GlobalFree(handle);
            return false;
        }
        pointer.copy_from_nonoverlapping(data.as_ptr(), data.len());
        GlobalUnlock(handle);
        EmptyClipboard();
        if SetClipboardData(format, handle as _).is_null() {
            GlobalFree(handle);
            return false;
        }
    }
    true
}

/// Return focus to `target` and press Ctrl+V there. The keys are sent only if
/// that window really is in front, so text never lands somewhere unexpected.
pub fn paste_into(target: WindowId) {
    std::thread::spawn(move || {
        let start = Instant::now();
        // SAFETY: a stale handle just makes the call fail.
        unsafe { SetForegroundWindow(target as HWND) };
        while foreground_window() != target {
            if start.elapsed() > Duration::from_millis(600) {
                return;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        std::thread::sleep(Duration::from_millis(40));
        send_keys(&[(VK_CONTROL, 0), (VK_V, 0), (VK_V, KEYEVENTF_KEYUP), (VK_CONTROL, KEYEVENTF_KEYUP)]);
    });
}
