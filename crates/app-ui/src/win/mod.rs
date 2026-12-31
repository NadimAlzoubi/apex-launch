//! Everything that talks to Windows. The rest of the UI crate is plain Rust.

pub mod apps;
pub mod clipboard;
pub mod host;
pub mod icons;
mod renamed;
pub mod shell;

pub use core_engine::windows::{self as switcher, WindowId, foreground as foreground_window};

use std::path::PathBuf;
use std::ptr::{null, null_mut};

use windows_sys::Win32::Foundation::{ERROR_ALREADY_EXISTS, GetLastError, HWND, POINT, RECT};
use windows_sys::Win32::Globalization::GetUserDefaultUILanguage;
use windows_sys::Win32::Graphics::Gdi::{
    GetMonitorInfoW, MONITOR_DEFAULTTONEAREST, MONITOR_DEFAULTTONULL, MONITORINFO, MonitorFromPoint,
    MonitorFromRect,
};
use windows_sys::Win32::System::Console::{ATTACH_PARENT_PROCESS, AttachConsole};
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::System::Threading::CreateMutexW;
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{
    INPUT, INPUT_0, INPUT_KEYBOARD, KEYBDINPUT, SendInput,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    GetCursorPos, GetWindowRect, ICON_BIG, ICON_SMALL, IsIconic, IsZoomed, LoadIconW, MB_ICONERROR, MB_OK,
    MessageBoxW, SPI_GETCLIENTAREAANIMATION, SWP_NOACTIVATE, SWP_NOSIZE, SWP_NOZORDER, SendMessageW,
    SetForegroundWindow, SetWindowPos, SystemParametersInfoW, WM_SETICON,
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
    std::env::var_os(variable).map_or_else(std::env::temp_dir, PathBuf::from)
}

pub fn config_path() -> PathBuf {
    renamed::folder(&known_folder("APPDATA")).join("config.toml")
}

/// Database, index snapshot and log: machine-specific, so not in roaming.
pub fn data_dir() -> PathBuf {
    renamed::folder(&known_folder("LOCALAPPDATA"))
}

/// Take over what the program left under its old name. Before anything else
/// uses the folders.
pub fn adopt_old_folders() {
    for variable in ["APPDATA", "LOCALAPPDATA"] {
        if let Err(e) = renamed::adopt(&known_folder(variable)) {
            log(&format!("the folder of the old name in {variable} was not taken over: {e}"));
        }
    }
}

/// Append one line to `rustydash.log`, starting over once it reaches 1 MB.
pub fn log(message: &str) {
    use std::io::Write;
    let path = data_dir().join("rustydash.log");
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
    let name = wide("Local\\rustydash-instance");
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
    let (text, title) = (wide(message), wide("RustyDash"));
    // SAFETY: both strings are NUL-terminated.
    unsafe { MessageBoxW(null_mut(), text.as_ptr(), title.as_ptr(), MB_OK | MB_ICONERROR) };
}

/// Whether Windows itself is in Arabic, of whatever country.
pub fn speaks_arabic() -> bool {
    const ARABIC: u16 = 0x01;
    // SAFETY: no preconditions. The low ten bits are the language.
    unsafe { GetUserDefaultUILanguage() & 0x3FF == ARABIC }
}

/// The Windows "Choose your app mode" setting.
pub fn apps_are_dark() -> bool {
    use core_engine::os::{Hive, Key};
    let personal = r"Software\Microsoft\Windows\CurrentVersion\Themes\Personalize";
    let light = Key::open(Hive::User, personal).and_then(|key| key.value("AppsUseLightTheme"));
    light.is_none_or(|value| value.data.first() == Some(&0))
}

/// The Windows "Show animations in Windows" setting.
pub fn animations_enabled() -> bool {
    let mut enabled = 1i32;
    // SAFETY: this query writes one BOOL to the pointer.
    let ok = unsafe { SystemParametersInfoW(SPI_GETCLIENTAREAANIMATION, 0, (&raw mut enabled).cast(), 0) };
    ok == 0 || enabled != 0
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

/// Show the program's icon in the title bar and in Alt+Tab.
pub fn set_icon(window: WindowId) {
    // SAFETY: resource 1 is the icon embedded by build.rs; it is never freed.
    unsafe {
        let icon = LoadIconW(GetModuleHandleW(null()), std::ptr::without_provenance(1));
        for size in [ICON_SMALL, ICON_BIG] {
            SendMessageW(window as HWND, WM_SETICON, size as usize, icon as isize);
        }
    }
}

pub fn is_minimized(window: WindowId) -> bool {
    // SAFETY: only reads the state of our own window.
    unsafe { IsIconic(window as HWND) != 0 }
}

/// Where a window is, in pixels.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Placement {
    pub x: i32,
    pub y: i32,
    pub width: i32,
    pub height: i32,
}

impl Placement {
    pub fn parse(text: &str) -> Option<Self> {
        let numbers: Vec<i32> = text.split_whitespace().map(|n| n.parse().ok()).collect::<Option<_>>()?;
        let [x, y, width, height] = numbers[..] else { return None };
        let sane = (100..=20_000).contains(&width)
            && (100..=20_000).contains(&height)
            && [x, y].iter().all(|n| (-100_000..=100_000).contains(n));
        sane.then_some(Self { x, y, width, height })
    }

    /// Of the window, unless it is minimized or maximized.
    pub fn of(window: WindowId) -> Option<Self> {
        let window = window as HWND;
        let mut rect = RECT::default();
        // SAFETY: `rect` is a live local; stale handles make the calls fail.
        let known = unsafe {
            IsIconic(window) == 0 && IsZoomed(window) == 0 && GetWindowRect(window, &mut rect) != 0
        };
        known.then(|| Self {
            x: rect.left,
            y: rect.top,
            width: rect.right - rect.left,
            height: rect.bottom - rect.top,
        })
    }

    /// Whether its title bar can be reached on one of the monitors.
    fn is_reachable(self) -> bool {
        let bar =
            RECT { left: self.x + 40, top: self.y + 8, right: self.x + self.width - 40, bottom: self.y + 24 };
        // SAFETY: only reads `bar`.
        unsafe { !MonitorFromRect(&bar, MONITOR_DEFAULTTONULL).is_null() }
    }
}

impl std::fmt::Display for Placement {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{} {} {} {}", self.x, self.y, self.width, self.height)
    }
}

/// Leave the window where the user put it. The first time, or when that monitor
/// is gone, use `saved`, or the middle of the current monitor.
pub fn place(window: WindowId, saved: Option<Placement>) {
    let current = Placement::of(window);
    if is_minimized(window) || current.is_none_or(Placement::is_reachable) {
        return;
    }
    let Some(to) = saved.filter(|p| p.is_reachable()) else { return place_on_active_monitor(window) };
    // SAFETY: tolerates stale handles.
    unsafe {
        let flags = SWP_NOZORDER | SWP_NOACTIVATE;
        // Moving first lets the window take on the monitor's DPI.
        SetWindowPos(window as HWND, null_mut(), to.x, to.y, 0, 0, flags | SWP_NOSIZE);
        SetWindowPos(window as HWND, null_mut(), to.x, to.y, to.width, to.height, flags);
    }
}

/// Centre the window in the upper part of the monitor holding the pointer.
fn place_on_active_monitor(window: WindowId) {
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

#[cfg(test)]
mod tests {
    use super::Placement;

    #[test]
    fn placements_survive_saving() {
        let placement = Placement { x: -1200, y: 40, width: 764, height: 599 };
        assert_eq!(Placement::parse(&placement.to_string()), Some(placement));
        for damaged in ["", "1 2 3", "1 2 3 x", "0 0 5 5", "0 0 800 600 1", "-2147483648 0 800 600"] {
            assert_eq!(Placement::parse(damaged), None, "{damaged}");
        }
    }
}
