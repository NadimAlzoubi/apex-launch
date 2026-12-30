//! The windows Alt+Tab would show.

use std::path::Path;

use windows_sys::Win32::Foundation::{CloseHandle, HWND, LPARAM};
use windows_sys::Win32::Graphics::Dwm::{DWMWA_CLOAKED, DwmGetWindowAttribute};
use windows_sys::Win32::System::Threading::{
    GetCurrentProcessId, OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION, QueryFullProcessImageNameW,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    EnumWindows, GW_OWNER, GWL_EXSTYLE, GetForegroundWindow, GetWindow, GetWindowLongW, GetWindowTextW,
    GetWindowThreadProcessId, IsIconic, IsWindowVisible, PostMessageW, SW_RESTORE, SetForegroundWindow,
    ShowWindowAsync, WM_CLOSE, WS_EX_APPWINDOW, WS_EX_TOOLWINDOW,
};

/// Window handle as an integer, so it can cross threads.
pub type WindowId = isize;

pub fn foreground() -> WindowId {
    // SAFETY: no preconditions.
    unsafe { GetForegroundWindow() as WindowId }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OpenWindow {
    pub id: WindowId,
    pub title: String,
    /// Full path of the program, when Windows tells.
    pub program: String,
}

impl OpenWindow {
    pub fn program_name(&self) -> String {
        Path::new(&self.program).file_stem().map_or_else(String::new, |s| s.to_string_lossy().into_owned())
    }
}

/// A window the user would call one: visible, titled, on this desktop, not ours.
fn title(window: HWND) -> Option<String> {
    // SAFETY: every call tolerates stale handles; buffers are live locals.
    unsafe {
        let style = GetWindowLongW(window, GWL_EXSTYLE) as u32;
        let owned = !GetWindow(window, GW_OWNER).is_null();
        if IsWindowVisible(window) == 0
            || style & WS_EX_TOOLWINDOW != 0
            || (owned && style & WS_EX_APPWINDOW == 0)
            || process(window) == GetCurrentProcessId()
        {
            return None;
        }
        // Suspended Store apps and other virtual desktops.
        let mut cloaked = 0u32;
        DwmGetWindowAttribute(window, DWMWA_CLOAKED as u32, (&raw mut cloaked).cast(), 4);
        let mut buffer = [0u16; 512];
        let length = GetWindowTextW(window, buffer.as_mut_ptr(), buffer.len() as i32);
        (cloaked == 0 && length > 0).then(|| String::from_utf16_lossy(&buffer[..length as usize]))
    }
}

fn process(window: HWND) -> u32 {
    let mut process = 0;
    // SAFETY: writes one u32.
    unsafe { GetWindowThreadProcessId(window, &mut process) };
    process
}

fn program(window: HWND) -> String {
    // SAFETY: the handle is checked and closed; the length describes the buffer.
    unsafe {
        let handle = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, process(window));
        if handle.is_null() {
            return String::new();
        }
        let mut buffer = [0u16; 1024];
        let mut length = buffer.len() as u32;
        let ok = QueryFullProcessImageNameW(handle, 0, buffer.as_mut_ptr(), &mut length);
        CloseHandle(handle);
        if ok == 0 { String::new() } else { String::from_utf16_lossy(&buffer[..length as usize]) }
    }
}

/// Whether a window belongs to a program with more rights than usual. Asking
/// for its token is refused exactly then.
#[cfg(feature = "tool-phone")]
pub fn is_elevated(window: WindowId) -> bool {
    use windows_sys::Win32::Security::TOKEN_QUERY;
    use windows_sys::Win32::System::Threading::OpenProcessToken;
    if window == 0 {
        return false;
    }
    // SAFETY: handles are checked and closed.
    unsafe {
        let handle = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, process(window as HWND));
        if handle.is_null() {
            return true;
        }
        let mut token = std::ptr::null_mut();
        let opened = OpenProcessToken(handle, TOKEN_QUERY, &mut token) != 0;
        if opened {
            CloseHandle(token);
        }
        CloseHandle(handle);
        !opened
    }
}

/// The text in the clipboard.
#[cfg(feature = "tool-phone")]
pub fn clipboard_text() -> Option<String> {
    use windows_sys::Win32::System::DataExchange::{CloseClipboard, GetClipboardData, OpenClipboard};
    use windows_sys::Win32::System::Memory::{GlobalLock, GlobalSize, GlobalUnlock};
    const CF_UNICODETEXT: u32 = 13;
    // SAFETY: the clipboard is closed again; the text is read only within the
    // size of its memory while it is locked.
    unsafe {
        if OpenClipboard(std::ptr::null_mut()) == 0 {
            return None;
        }
        let data = GetClipboardData(CF_UNICODETEXT);
        let start = if data.is_null() { std::ptr::null_mut() } else { GlobalLock(data) };
        let text = (!start.is_null()).then(|| {
            let units = std::slice::from_raw_parts(start.cast::<u16>(), GlobalSize(data) / 2);
            let end = units.iter().position(|u| *u == 0).unwrap_or(units.len());
            let text = String::from_utf16_lossy(&units[..end]);
            GlobalUnlock(data);
            text
        });
        CloseClipboard();
        text
    }
}

/// Front to back.
pub fn list() -> Vec<OpenWindow> {
    unsafe extern "system" fn add(window: HWND, list: LPARAM) -> i32 {
        // SAFETY: `list` is the vector passed below, alive during the call.
        unsafe { (*(list as *mut Vec<HWND>)).push(window) };
        1
    }
    let mut handles: Vec<HWND> = Vec::new();
    // SAFETY: the callback only runs during this call.
    unsafe { EnumWindows(Some(add), (&raw mut handles) as LPARAM) };
    handles
        .into_iter()
        .filter_map(|w| Some(OpenWindow { id: w as WindowId, title: title(w)?, program: program(w) }))
        .collect()
}

/// The window the user was working in: the one in front or, when the taskbar
/// has the focus, the first one below it.
pub fn current() -> WindowId {
    let front = foreground();
    if title(front as HWND).is_some() {
        return front;
    }
    // SAFETY: tolerates stale handles.
    list().iter().map(|w| w.id).find(|&w| unsafe { IsIconic(w as HWND) } == 0).unwrap_or(front)
}

/// Call while our own window is in front; Windows refuses otherwise.
pub fn activate(window: WindowId) {
    // SAFETY: tolerates stale handles.
    unsafe {
        if IsIconic(window as HWND) != 0 {
            ShowWindowAsync(window as HWND, SW_RESTORE);
        }
        SetForegroundWindow(window as HWND);
    }
}

/// Like its close button: the program may still ask about unsaved work.
pub fn close(window: WindowId) {
    // SAFETY: posting to a stale handle fails harmlessly.
    unsafe { PostMessageW(window as HWND, WM_CLOSE, 0, 0) };
}
