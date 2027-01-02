//! Hidden window on its own thread: global hotkey, tray icon, clipboard
//! notifications, and messages from a second launch of the program.

use std::ptr::{null, null_mut};
use std::sync::OnceLock;
use std::sync::atomic::{AtomicIsize, Ordering};

use core_engine::config::Hotkey;
use core_engine::toolbox::{Done, Task};
use crossbeam_channel::{Sender, bounded};
use windows_sys::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, WPARAM};
use windows_sys::Win32::System::DataExchange::AddClipboardFormatListener;
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{MOD_NOREPEAT, RegisterHotKey, UnregisterHotKey};
use windows_sys::Win32::UI::Shell::{
    NIF_ICON, NIF_INFO, NIF_MESSAGE, NIF_SHOWTIP, NIF_TIP, NIIF_INFO, NIIF_WARNING, NIM_ADD, NIM_DELETE,
    NIM_MODIFY, NOTIFYICONDATAW, Shell_NotifyIconW,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    ASFW_ANY, AllowSetForegroundWindow, AppendMenuW, CreatePopupMenu, CreateWindowExW, DefWindowProcW,
    DestroyMenu, DestroyWindow, DispatchMessageW, FindWindowW, GetCursorPos, GetMessageW, LoadIconW,
    MF_CHECKED, MF_SEPARATOR, MF_STRING, PostMessageW, PostQuitMessage, RegisterClassW,
    RegisterWindowMessageW, SC_MAXIMIZE, SC_MINIMIZE, SC_RESTORE, SW_SHOWMINNOACTIVE, SetForegroundWindow,
    ShowWindow, TPM_LAYOUTRTL, TPM_NONOTIFY, TPM_RETURNCMD, TrackPopupMenu, WM_APP, WM_CLIPBOARDUPDATE,
    WM_CLOSE, WM_CONTEXTMENU, WM_DESTROY, WM_HOTKEY, WM_LBUTTONUP, WM_QUERYOPEN, WM_RBUTTONUP, WM_SYSCOMMAND,
    WNDCLASSW, WS_CAPTION, WS_EX_APPWINDOW, WS_MINIMIZEBOX, WS_OVERLAPPED, WS_SYSMENU,
};

use super::{WindowId, shell, wide};
use crate::i18n::{is_arabic, tr};

const CLASS: &str = "RustyDashHost";
const BUTTON_CLASS: &str = "RustyDashTaskbarButton";
const WM_TRAY: u32 = WM_APP + 1;
const WM_SHOW: u32 = WM_APP + 2;
const WM_SET_HOTKEY: u32 = WM_APP + 3;
const WM_SET_BUTTON: u32 = WM_APP + 4;
const HOTKEY_ID: i32 = 1;
const TRAY_ID: u32 = 1;

#[derive(Debug, Clone, PartialEq)]
pub enum Event {
    /// The hotkey: show, or hide when already showing.
    Toggle,
    Show,
    /// The search button on the taskbar was clicked.
    TaskbarButton,
    /// A program was started while the window waited for it.
    Launched,
    /// A tool has finished changing something.
    TaskDone(Task, Result<Done, String>),
    RebuildIndex,
    EditConfig,
    SetStartup(bool),
    SetTaskbarButton(bool),
    Quit,
    HotkeyUnavailable,
    /// The dialog has closed.
    FolderPicked(Option<String>),
    FilesPicked(crate::desk::Purpose, Vec<std::path::PathBuf>),
    /// The job with this number has ended.
    WorkDone(u64, Result<core_engine::desk::Finished, String>),
    /// Files have their old names back, or not.
    Undone(Result<core_engine::desk::Finished, String>),
    /// What a database answered, for the page with this number.
    DatabaseNews(u64, crate::database::Told),
    /// Where a file from it goes; `None` when the dialog was cancelled.
    DatabasePlace(u64, crate::database::Goal, Option<std::path::PathBuf>),
    /// The picture of a signature, as it will look.
    #[cfg(feature = "tool-pdf")]
    SealReady(u64, Result<eframe::egui::ColorImage, String>),
    /// Something arrived from the phone, or it came or went.
    #[cfg(feature = "tool-phone")]
    PhoneNews,
    /// What may keep phones away.
    #[cfg(feature = "tool-phone")]
    PhoneCheck {
        address: std::net::Ipv4Addr,
        is_around: bool,
        found: Vec<core_engine::phone::Obstacle>,
    },
    /// A download with this number has changed.
    #[cfg(feature = "tool-download")]
    DownloadNews(u64, core_engine::download::Event),
    /// What is published, or why that is not known.
    #[cfg(feature = "tool-download")]
    NewestVersion(Result<core_engine::update::Release, String>),
    /// The same as `DownloadNews`, of a new version of this program.
    #[cfg(feature = "tool-download")]
    UpdateNews(u64, core_engine::download::Event),
    /// This program would not be here to hear that it succeeded.
    #[cfg(feature = "tool-download")]
    UpdateFailed(String),
    Preferences,
}

pub struct Callbacks {
    pub event: Box<dyn Fn(Event) + Send + Sync>,
    pub clipboard_changed: Box<dyn Fn(WindowId) + Send + Sync>,
}

struct State {
    callbacks: Callbacks,
    taskbar_created: u32,
}

static STATE: OnceLock<State> = OnceLock::new();
/// The window behind the taskbar button, or 0. Only the host thread writes it.
static BUTTON: AtomicIsize = AtomicIsize::new(0);

/// The running host window.
#[derive(Clone, Copy)]
pub struct Host {
    window: WindowId,
}

impl Host {
    pub fn start(hotkey: Hotkey, taskbar_button: bool, callbacks: Callbacks) -> Option<Self> {
        let (sender, receiver) = bounded(1);
        std::thread::Builder::new()
            .name("host".into())
            .spawn(move || run(hotkey, taskbar_button, callbacks, &sender))
            .ok()?;
        receiver.recv().ok().map(|window| Self { window })
    }

    pub fn window(self) -> WindowId {
        self.window
    }

    fn post(self, message: u32, wparam: usize, lparam: isize) {
        // SAFETY: posting to a stale handle fails harmlessly.
        unsafe { PostMessageW(self.window as HWND, message, wparam, lparam) };
    }

    pub fn set_hotkey(self, hotkey: Hotkey) {
        self.post(WM_SET_HOTKEY, hotkey.modifiers as usize, hotkey.key as isize);
    }

    pub fn set_taskbar_button(self, shown: bool) {
        self.post(WM_SET_BUTTON, usize::from(shown), 0);
    }

    /// Remove the tray icon. Call before the process ends.
    pub fn close(self) {
        let icon = tray_data(self.window as HWND);
        // SAFETY: `icon` identifies our own icon.
        unsafe { Shell_NotifyIconW(NIM_DELETE, &icon) };
    }

    /// Report a problem next to the tray icon.
    pub fn notify(self, text: &str) {
        self.balloon(text, NIIF_WARNING);
    }

    /// Report that something is done.
    pub fn inform(self, text: &str) {
        self.balloon(text, NIIF_INFO);
    }

    fn balloon(self, text: &str, kind: u32) {
        let mut icon = tray_data(self.window as HWND);
        icon.uFlags = NIF_INFO;
        icon.dwInfoFlags = kind;
        copy_into(&mut icon.szInfoTitle, "RustyDash");
        copy_into(&mut icon.szInfo, &tr(text));
        // SAFETY: `icon` is fully initialised.
        unsafe { Shell_NotifyIconW(NIM_MODIFY, &icon) };
    }
}

fn running_instance() -> Option<Host> {
    let class = wide(CLASS);
    // SAFETY: `class` is NUL-terminated.
    let window = unsafe { FindWindowW(class.as_ptr(), null()) };
    (!window.is_null()).then_some(Host { window: window as WindowId })
}

/// Ask the instance that is already running to show itself.
pub fn show_running() -> bool {
    // SAFETY: hands our right to take the foreground to the other instance.
    unsafe { AllowSetForegroundWindow(ASFW_ANY) };
    running_instance().map(|host| host.post(WM_SHOW, 0, 0)).is_some()
}

pub fn quit_running() -> bool {
    running_instance().map(|host| host.post(WM_CLOSE, 0, 0)).is_some()
}

/// Copy `text` into a fixed buffer, always leaving a terminating NUL.
fn copy_into(buffer: &mut [u16], text: &str) {
    let last = buffer.len() - 1;
    buffer.fill(0);
    for (slot, unit) in buffer[..last].iter_mut().zip(text.encode_utf16()) {
        *slot = unit;
    }
}

fn tray_data(window: HWND) -> NOTIFYICONDATAW {
    NOTIFYICONDATAW {
        cbSize: size_of::<NOTIFYICONDATAW>() as u32,
        hWnd: window,
        uID: TRAY_ID,
        ..Default::default()
    }
}

fn add_tray_icon(window: HWND) {
    let mut icon = tray_data(window);
    icon.uFlags = NIF_ICON | NIF_MESSAGE | NIF_TIP | NIF_SHOWTIP;
    icon.uCallbackMessage = WM_TRAY;
    copy_into(&mut icon.szTip, "RustyDash");
    // SAFETY: resource 1 is the icon embedded by build.rs.
    unsafe {
        icon.hIcon = LoadIconW(GetModuleHandleW(null()), std::ptr::without_provenance(1));
        Shell_NotifyIconW(NIM_ADD, &icon);
    }
}

fn register_hotkey(window: HWND, modifiers: u32, key: u32) {
    // SAFETY: called on the thread that owns `window`.
    let ok = unsafe {
        UnregisterHotKey(window, HOTKEY_ID);
        RegisterHotKey(window, HOTKEY_ID, modifiers | MOD_NOREPEAT, key)
    };
    if ok == 0 {
        send(Event::HotkeyUnavailable);
    }
}

fn send(event: Event) {
    if let Some(state) = STATE.get() {
        (state.callbacks.event)(event);
    }
}

fn run(hotkey: Hotkey, taskbar_button: bool, callbacks: Callbacks, ready: &Sender<WindowId>) {
    let (class, restarted) = (wide(CLASS), wide("TaskbarCreated"));
    // SAFETY: standard window creation and message loop; the strings outlive it.
    unsafe {
        let taskbar_created = RegisterWindowMessageW(restarted.as_ptr());
        if STATE.set(State { callbacks, taskbar_created }).is_err() {
            return;
        }
        let instance = GetModuleHandleW(null());
        let definition = WNDCLASSW {
            lpfnWndProc: Some(window_proc),
            hInstance: instance,
            lpszClassName: class.as_ptr(),
            ..Default::default()
        };
        RegisterClassW(&definition);
        // A normal hidden window, not a message-only one: those miss the
        // "TaskbarCreated" broadcast sent when Explorer restarts.
        let window = CreateWindowExW(
            0,
            class.as_ptr(),
            class.as_ptr(),
            WS_OVERLAPPED,
            0,
            0,
            0,
            0,
            null_mut(),
            null_mut(),
            instance,
            null(),
        );
        if window.is_null() {
            return;
        }
        let _ = ready.send(window as WindowId);
        add_tray_icon(window);
        register_hotkey(window, hotkey.modifiers, hotkey.key);
        AddClipboardFormatListener(window);
        let class = wide(BUTTON_CLASS);
        let definition = WNDCLASSW {
            lpfnWndProc: Some(button_proc),
            hInstance: instance,
            hIcon: LoadIconW(instance, std::ptr::without_provenance(1)),
            lpszClassName: class.as_ptr(),
            ..Default::default()
        };
        RegisterClassW(&definition);
        show_button(taskbar_button);

        let mut message = std::mem::zeroed();
        while GetMessageW(&mut message, null_mut(), 0, 0) > 0 {
            DispatchMessageW(&message);
        }
    }
}

/// The taskbar has no supported way to add a plain button, so this is a window
/// that stays minimized: its button is there, and clicking it asks the window to
/// open, which it answers by opening the launcher instead.
fn show_button(shown: bool) {
    let existing = BUTTON.load(Ordering::Relaxed);
    if shown == (existing != 0) {
        return;
    }
    // SAFETY: runs on the host thread, which owns the window and its class.
    unsafe {
        if !shown {
            BUTTON.store(0, Ordering::Relaxed);
            DestroyWindow(existing as HWND);
            return;
        }
        let (class, title) = (wide(BUTTON_CLASS), wide(&tr("Search (RustyDash)")));
        let window = CreateWindowExW(
            WS_EX_APPWINDOW,
            class.as_ptr(),
            title.as_ptr(),
            WS_OVERLAPPED | WS_CAPTION | WS_SYSMENU | WS_MINIMIZEBOX,
            0,
            0,
            0,
            0,
            null_mut(),
            null_mut(),
            GetModuleHandleW(null()),
            null(),
        );
        if !window.is_null() {
            BUTTON.store(window as isize, Ordering::Relaxed);
            ShowWindow(window, SW_SHOWMINNOACTIVE);
        }
    }
}

unsafe extern "system" fn button_proc(window: HWND, message: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    match message {
        WM_SYSCOMMAND if matches!(wparam as u32 & 0xFFF0, SC_RESTORE | SC_MAXIMIZE | SC_MINIMIZE) => {
            send(Event::TaskbarButton);
        }
        // Never open, whoever asks.
        WM_QUERYOPEN => {}
        // "Close window" on the button.
        WM_CLOSE => send(Event::Quit),
        // SAFETY: forwards the arguments this procedure received.
        _ => return unsafe { DefWindowProcW(window, message, wparam, lparam) },
    }
    0
}

unsafe extern "system" fn window_proc(window: HWND, message: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    match message {
        WM_HOTKEY => send(Event::Toggle),
        WM_SHOW => send(Event::Show),
        WM_SET_HOTKEY => register_hotkey(window, wparam as u32, lparam as u32),
        WM_SET_BUTTON => show_button(wparam != 0),
        WM_CLIPBOARDUPDATE => {
            if let Some(state) = STATE.get() {
                (state.callbacks.clipboard_changed)(window as WindowId);
            }
        }
        WM_TRAY => match lparam as u32 {
            WM_LBUTTONUP => send(Event::Show),
            WM_RBUTTONUP | WM_CONTEXTMENU => show_menu(window),
            _ => {}
        },
        // `--quit` and installers close this window; the app then exits.
        WM_CLOSE => send(Event::Quit),
        WM_DESTROY => {
            // SAFETY: no preconditions.
            unsafe { PostQuitMessage(0) };
        }
        _ if STATE.get().is_some_and(|s| s.taskbar_created == message) => add_tray_icon(window),
        // SAFETY: forwards the arguments this procedure received.
        _ => return unsafe { DefWindowProcW(window, message, wparam, lparam) },
    }
    0
}

fn show_menu(window: HWND) {
    let startup = shell::startup_enabled();
    let button = BUTTON.load(Ordering::Relaxed) != 0;
    let layout = if is_arabic() { TPM_LAYOUTRTL } else { 0 };
    let checked = |on| if on { MF_CHECKED } else { 0 };
    let items = [
        (1, "Open RustyDash", 0),
        (0, "", MF_SEPARATOR),
        (7, "Settings", 0),
        (2, "Rebuild index", 0),
        (3, "Edit configuration", 0),
        (4, "Start with Windows", checked(startup)),
        (6, "Search button on the taskbar", checked(button)),
        (0, "", MF_SEPARATOR),
        (5, "Quit", 0),
    ];
    // SAFETY: the menu is created, shown and destroyed on this thread.
    let chosen = unsafe {
        let menu = CreatePopupMenu();
        for (id, label, flags) in items {
            let label = wide(&tr(label));
            AppendMenuW(menu, MF_STRING | flags, id, label.as_ptr());
        }
        let mut pointer = POINT::default();
        GetCursorPos(&mut pointer);
        // Without this the menu would not close on an outside click.
        SetForegroundWindow(window);
        let chosen = TrackPopupMenu(
            menu,
            TPM_RETURNCMD | TPM_NONOTIFY | layout,
            pointer.x,
            pointer.y,
            0,
            window,
            null(),
        );
        DestroyMenu(menu);
        chosen
    };
    match chosen {
        1 => send(Event::Show),
        2 => send(Event::RebuildIndex),
        3 => send(Event::EditConfig),
        4 => send(Event::SetStartup(!startup)),
        5 => send(Event::Quit),
        6 => send(Event::SetTaskbarButton(!button)),
        7 => send(Event::Preferences),
        _ => {}
    }
}

#[cfg(test)]
mod tests {
    use super::copy_into;

    #[test]
    fn fixed_buffers_stay_terminated() {
        let mut buffer = [7u16; 4];
        copy_into(&mut buffer, "abcdef");
        assert_eq!(buffer, [97, 98, 99, 0]);
        copy_into(&mut buffer, "x");
        assert_eq!(buffer, [120, 0, 0, 0]);
    }
}
