//! Everything that talks to Windows. The rest of the UI crate is plain Rust.

pub mod apps;
pub mod clipboard;
pub mod host;
pub mod icons;
pub mod shell;
pub mod switcher;

use std::path::PathBuf;
use std::ptr::{null, null_mut};

use windows_sys::Win32::Foundation::{ERROR_ALREADY_EXISTS, GetLastError, HWND, POINT, RECT};
use windows_sys::Win32::Graphics::Dwm::{
    DWMWA_WINDOW_CORNER_PREFERENCE, DWMWCP_DONOTROUND, DwmSetWindowAttribute,
};
use windows_sys::Win32::Graphics::Gdi::{
    GetMonitorInfoW, MONITOR_DEFAULTTONEAREST, MONITORINFO, MonitorFromPoint,
};
use windows_sys::Win32::System::Console::{ATTACH_PARENT_PROCESS, AttachConsole};
use windows_sys::Win32::System::Threading::CreateMutexW;
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{
    INPUT, INPUT_0, INPUT_KEYBOARD, KEYBDINPUT, SendInput,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    GetCursorPos, GetForegroundWindow, GetWindowRect, MB_ICONERROR, MB_OK, MessageBoxW,
    SPI_GETCLIENTAREAANIMATION, SWP_NOACTIVATE, SWP_NOSIZE, SWP_NOZORDER, SetForegroundWindow, SetWindowPos,
    SystemParametersInfoW,
};

/// Press and release a key by sending `(virtual key, flags)` pairs.
pub fn send_keys(keys: &[(u16, u32)]) {
    let inputs: Vec<INPUT> = keys
        .iter()
        .map(|&(key, flags)| INPUT {
            r#type: INPUT_KEYBOARD,
            Anonymous: INPUT_0 { ki: KEYBDINPUT { wVk: key, dwFlags: flags, ..Default::default() } },
        })
        .collect();
    // SAFETY: pointer, count and element size describe `inputs`.
    unsafe { SendInput(inputs.len() as u32, inputs.as_ptr(), size_of::<INPUT>() as i32) };
}

pub fn wide(text: &str) -> Vec<u16> {
    text.encode_utf16().chain([0]).collect()
}

fn known_folder(variable: &str) -> PathBuf {
    std::env::var_os(variable).map_or_else(std::env::temp_dir, PathBuf::from).join("apex-launch")
}

pub fn config_path() -> PathBuf {
    known_folder("APPDATA").join("config.toml")
}

/// Database, index snapshot and log: machine-specific, so not in roaming.
pub fn data_dir() -> PathBuf {
    known_folder("LOCALAPPDATA")
}

/// Append one line to `apex.log`, starting over once it reaches 1 MB.
pub fn log(message: &str) {
    use std::io::Write;
    let path = data_dir().join("apex.log");
    let _ = std::fs::create_dir_all(data_dir());
    let too_big = std::fs::metadata(&path).is_ok_and(|m| m.len() > 1 << 20);
    let file =
        std::fs::OpenOptions::new().create(true).write(true).append(!too_big).truncate(too_big).open(path);
    if let Ok(mut file) = file {
        let seconds =
            std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs());
        let _ = writeln!(file, "{seconds} {message}");
    }
}

/// True for the first instance in this session. The mutex lives until exit.
pub fn claim_single_instance() -> bool {
    let name = wide("Local\\apex-launch-instance");
    // SAFETY: `name` is NUL-terminated. The handle is leaked on purpose.
    unsafe {
        let mutex = CreateMutexW(null(), 0, name.as_ptr());
        !mutex.is_null() && GetLastError() != ERROR_ALREADY_EXISTS
    }
}

/// Let `println!` reach the terminal this GUI program was started from.
pub fn attach_console() {
    // SAFETY: no preconditions; failure only means there is no parent console.
    unsafe { AttachConsole(ATTACH_PARENT_PROCESS) };
}

pub fn error_box(message: &str) {
    let (text, title) = (wide(message), wide("apex-launch"));
    // SAFETY: both strings are NUL-terminated.
    unsafe { MessageBoxW(null_mut(), text.as_ptr(), title.as_ptr(), MB_OK | MB_ICONERROR) };
}

/// The Windows "Show animations in Windows" setting.
pub fn animations_enabled() -> bool {
    let mut enabled = 1i32;
    // SAFETY: this query writes one BOOL to the pointer.
    let ok = unsafe { SystemParametersInfoW(SPI_GETCLIENTAREAANIMATION, 0, (&raw mut enabled).cast(), 0) };
    ok == 0 || enabled != 0
}

/// Window handle as an integer, so it can cross threads.
pub type WindowId = isize;

pub fn foreground_window() -> WindowId {
    // SAFETY: no preconditions.
    unsafe { GetForegroundWindow() as WindowId }
}

pub fn is_shown(window: WindowId) -> bool {
    // SAFETY: only reads the state of our own window.
    unsafe { windows_sys::Win32::UI::WindowsAndMessaging::IsWindowVisible(window as _) != 0 }
}

/// Bring our window to the front. Windows allows this right after the hotkey, a
/// tray click, or a second launch. `ViewportCommand::Focus` is not used because
/// winit implements it by faking an Alt key press, which opens the menu of
/// whatever program was active.
pub fn activate(window: WindowId) {
    // SAFETY: a stale handle just makes the call fail.
    unsafe { SetForegroundWindow(window as HWND) };
}

/// The panel draws its own rounded corners and shadow; stop Windows 11 from
/// adding a second set around the transparent window. No effect on Windows 10.
pub fn disable_system_corners(window: WindowId) {
    let preference = DWMWCP_DONOTROUND;
    // SAFETY: the attribute expects one i32-sized value.
    unsafe {
        DwmSetWindowAttribute(
            window as HWND,
            DWMWA_WINDOW_CORNER_PREFERENCE as u32,
            (&raw const preference).cast(),
            size_of_val(&preference) as u32,
        )
    };
}

/// Centre the window in the upper part of the monitor holding the pointer.
pub fn place_on_active_monitor(window: WindowId) {
    let window = window as HWND;
    let flags = SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE;
    // SAFETY: all pointers refer to live, correctly sized locals.
    unsafe {
        let mut pointer = POINT::default();
        GetCursorPos(&mut pointer);
        let monitor = MonitorFromPoint(pointer, MONITOR_DEFAULTTONEAREST);
        let mut info = MONITORINFO { cbSize: size_of::<MONITORINFO>() as u32, ..Default::default() };
        if GetMonitorInfoW(monitor, &mut info) == 0 {
            return;
        }
        let area = info.rcWork;
        // Moving first lets the window take on the monitor's DPI and size.
        SetWindowPos(window, null_mut(), area.left, area.top, 0, 0, flags);
        let mut rect = RECT::default();
        GetWindowRect(window, &mut rect);
        let (width, height) = (rect.right - rect.left, rect.bottom - rect.top);
        let x = area.left + (area.right - area.left - width) / 2;
        let y = area.top + ((area.bottom - area.top) / 6).min((area.bottom - area.top - height).max(0));
        SetWindowPos(window, null_mut(), x, y, 0, 0, flags);
    }
}
