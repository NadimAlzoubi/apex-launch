//! Opening things, allowlisted system actions, and startup registration.

use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::ptr::{null, null_mut};

use core_engine::actions::Action;
use core_engine::index::{App, Source};
use core_engine::os;
use windows::Win32::System::Com::{CLSCTX_INPROC_SERVER, CoCreateInstance, CoTaskMemFree};
use windows::Win32::System::Com::{COINIT_APARTMENTTHREADED, CoInitializeEx};
use windows::Win32::UI::Shell::Common::COMDLG_FILTERSPEC;
use windows::Win32::UI::Shell::{
    FILEOPENDIALOGOPTIONS, FOS_ALLOWMULTISELECT, FOS_FILEMUSTEXIST, FOS_FORCEFILESYSTEM, FOS_OVERWRITEPROMPT,
    FOS_PICKFOLDERS, FileOpenDialog, FileSaveDialog, IFileOpenDialog, IFileSaveDialog, OAIF_EXEC, OPENASINFO,
    SHOpenWithDialog, SIGDN_FILESYSPATH,
};
use windows::core::PCWSTR;
use windows_sys::Win32::Foundation::{ERROR_CANCELLED, ERROR_SUCCESS, GetLastError, HWND};
use windows_sys::Win32::System::Power::SetSuspendState;
use windows_sys::Win32::System::Registry::{
    HKEY_CURRENT_USER, REG_SZ, RRF_RT_REG_SZ, RegDeleteKeyValueW, RegGetValueW, RegSetKeyValueW,
};
use windows_sys::Win32::System::Shutdown::{EWX_LOGOFF, ExitWindowsEx, LockWorkStation};
use windows_sys::Win32::System::Threading::{GetExitCodeProcess, INFINITE, WaitForSingleObject};
use windows_sys::Win32::UI::Shell::{
    ILCreateFromPathW, ILFree, SEE_MASK_NOASYNC, SEE_MASK_NOCLOSEPROCESS, SHELLEXECUTEINFOW,
    SHERB_NOCONFIRMATION, SHEmptyRecycleBinW, SHOpenFolderAndSelectItems, ShellExecuteExW, ShellExecuteW,
};
use windows_sys::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;

use super::renamed::OLD_NAME;
use super::{WindowId, wide};

const RUN_KEY: &str = r"Software\Microsoft\Windows\CurrentVersion\Run";
const RUN_VALUE: &str = "RustyDash";

/// Run shell work on its own COM thread, so that a slow network path or a
/// security prompt never freezes the window. `failed` gets a message on error.
pub fn in_background(
    work: impl FnOnce() -> Result<(), String> + Send + 'static,
    failed: impl FnOnce(&str) + Send + 'static,
) {
    std::thread::spawn(move || {
        // SAFETY: first COM call on this new thread; the thread then ends.
        let _ = unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED) };
        if let Err(message) = work() {
            failed(&message);
        }
    });
}

/// One program start, document or address, as ShellExecute takes it.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Launch {
    file: String,
    arguments: String,
    folder: Option<String>,
    /// Ask for administrator rights, with the prompt belonging to this window.
    admin: Option<WindowId>,
}

impl Launch {
    fn new(file: impl Into<String>) -> Self {
        Self { file: file.into(), ..Self::default() }
    }

    fn with(mut self, arguments: impl Into<String>) -> Self {
        self.arguments = arguments.into();
        self
    }

    pub fn elevate(mut self, window: WindowId) -> Self {
        self.admin = Some(window);
        self
    }

    pub fn run(&self) -> Result<(), String> {
        let file = &self.file;
        let operation = wide(if self.admin.is_some() { "runas" } else { "open" });
        let (target, arguments) = (wide(file), wide(&self.arguments));
        let folder = self.folder.as_deref().map(wide);
        // SAFETY: every string is NUL-terminated and outlives the call.
        let (code, error) = unsafe {
            let code = ShellExecuteW(
                self.admin.unwrap_or_default() as HWND,
                operation.as_ptr(),
                target.as_ptr(),
                if self.arguments.is_empty() { null() } else { arguments.as_ptr() },
                folder.as_ref().map_or(null(), |f| f.as_ptr()),
                SW_SHOWNORMAL,
            ) as usize;
            (code, GetLastError())
        };
        match code {
            33.. => Ok(()),
            // "No" at the administrator prompt is an answer, not a failure.
            _ if self.admin.is_some() && error == ERROR_CANCELLED => Ok(()),
            2 | 3 => Err(format!("Not found: {file}")),
            5 => Err(format!("Access denied: {file}")),
            31 => Err(format!("No app is associated with {file}")),
            _ => Err(format!("Windows could not open {file} (code {code})")),
        }
    }
}

pub fn program(file: &str, arguments: &str) -> Launch {
    Launch::new(file).with(arguments)
}

/// Run one of the fixed tasks in a second, elevated copy of this program and
/// wait for it. `window` owns the administrator prompt.
pub fn run_task_elevated(arguments: &[String], window: WindowId) -> Result<(), String> {
    let own = std::env::current_exe().map_err(|e| e.to_string())?;
    let arguments: Vec<String> = arguments.iter().map(|a| os::quote(a)).collect();
    let (verb, file) = (wide("runas"), wide(&own.to_string_lossy()));
    let arguments = wide(&format!("--task {}", arguments.join(" ")));
    let mut info = SHELLEXECUTEINFOW {
        cbSize: size_of::<SHELLEXECUTEINFOW>() as u32,
        fMask: SEE_MASK_NOCLOSEPROCESS | SEE_MASK_NOASYNC,
        hwnd: window as HWND,
        lpVerb: verb.as_ptr(),
        lpFile: file.as_ptr(),
        lpParameters: arguments.as_ptr(),
        nShow: SW_SHOWNORMAL,
        ..Default::default()
    };
    // SAFETY: the strings are NUL-terminated and outlive the call; the process
    // handle is checked and closed.
    let code = unsafe {
        if ShellExecuteExW(&mut info) == 0 {
            return Err(match GetLastError() {
                ERROR_CANCELLED => "Not done: administrator rights were declined".into(),
                code => os::describe(code),
            });
        }
        let process = os::Handle::new(info.hProcess).ok_or("The administrator task did not start")?;
        let mut code = 1;
        WaitForSingleObject(process.0, INFINITE);
        GetExitCodeProcess(process.0, &mut code);
        code
    };
    match code {
        0 => Ok(()),
        1 => Err("The administrator task failed".into()),
        code => Err(os::describe(code)),
    }
}

fn execute(file: &str, arguments: Option<&str>) -> Result<(), String> {
    Launch::new(file).with(arguments.unwrap_or_default()).run()
}

fn extension(path: &str) -> String {
    Path::new(path).extension().map_or_else(String::new, |e| e.to_string_lossy().to_lowercase())
}

/// Does this program need a console window? Reads the PE header.
fn is_console_program(path: &str) -> bool {
    let read = || -> std::io::Result<u16> {
        let mut file = std::fs::File::open(path)?;
        let mut start = [0; 4];
        file.seek(SeekFrom::Start(0x3C))?;
        file.read_exact(&mut start)?;
        let mut subsystem = [0; 2];
        file.seek(SeekFrom::Start(u64::from(u32::from_le_bytes(start)) + 0x5C))?;
        file.read_exact(&mut subsystem)?;
        Ok(u16::from_le_bytes(subsystem))
    };
    read().is_ok_and(|subsystem| subsystem == 3)
}

/// How to start an app in the normal way.
pub fn start(app: &App) -> Launch {
    let mut launch = match app.source {
        Source::Installed => return Launch::new(format!("shell:AppsFolder\\{}", app.target)),
        Source::Setting | Source::Folder => return Launch::new(&app.target),
        Source::Tool => Launch::new(&app.target),
        Source::Command => command(&app.target, ""),
    };
    launch.folder = std::env::var("USERPROFILE").ok();
    launch
}

/// A program with typed arguments, as the Windows "Run" dialog takes them.
pub fn start_with(file: &str, arguments: &str) -> Launch {
    let mut launch = command(file, arguments);
    launch.folder = std::env::var("USERPROFILE").ok();
    launch
}

/// Console programs such as `ipconfig` close as soon as they are done, so run
/// them in a prompt that stays open.
fn command(path: &str, arguments: &str) -> Launch {
    let script = matches!(&*extension(path), "cmd" | "bat");
    // A percent sign would be expanded, even within quotes.
    if (script || is_console_program(path)) && !path.contains('%') {
        Launch::new(system_path("cmd.exe")).with(match arguments {
            "" => format!("/k \"\"{path}\"\""),
            more => format!("/k \"\"{path}\" {more}\""),
        })
    } else {
        Launch::new(path).with(arguments)
    }
}

/// How to start an app so that it can run as administrator. `None` for Store
/// apps and Settings pages, which cannot.
pub fn start_elevated(app: &App) -> Option<Launch> {
    if app.source == Source::Command {
        return Some(command(&app.target, ""));
    }
    elevated(app.program.as_deref()?, &app.arguments)
}

/// The same for a file; `None` for documents.
pub fn elevated(path: &str, arguments: &str) -> Option<Launch> {
    match &*extension(path) {
        "exe" | "cmd" | "bat" | "lnk" => Some(Launch::new(path).with(arguments)),
        // Documents have no "runas"; elevate the program that opens them.
        "msc" => Some(Launch::new(system_path("mmc.exe")).with(format!("\"{path}\" {arguments}").trim())),
        "cpl" => Some(Launch::new(system_path("control.exe")).with(format!("\"{path}\""))),
        "msi" => Some(Launch::new(system_path("msiexec.exe")).with(format!("/i \"{path}\""))),
        _ => None,
    }
}

pub fn open_file(path: &str) -> Launch {
    Launch::new(path)
}

pub fn powershell_in(folder: &str) -> Launch {
    let mut launch = Launch::new(system_path(r"WindowsPowerShell\v1.0\powershell.exe"));
    launch.folder = Some(folder.into());
    launch
}

/// Ask which program to open a file with.
pub fn open_with(path: &str) -> Result<(), String> {
    let path = wide(path);
    let info =
        OPENASINFO { pcszFile: PCWSTR(path.as_ptr()), pcszClass: PCWSTR::null(), oaifInFlags: OAIF_EXEC };
    // An error here means the dialog was cancelled.
    // SAFETY: `path` is NUL-terminated and outlives the modal dialog.
    let _ = unsafe { SHOpenWithDialog(None, &info) };
    Ok(())
}

/// Let the user choose a folder; `None` when they cancel. Call in the
/// background: it returns when the dialog has closed.
pub fn pick_folder(owner: WindowId) -> Option<String> {
    let owner = windows::Win32::Foundation::HWND(owner as _);
    // SAFETY: COM is initialised on this thread; the string is copied and freed.
    unsafe {
        let dialog: IFileOpenDialog = CoCreateInstance(&FileOpenDialog, None, CLSCTX_INPROC_SERVER).ok()?;
        let options = dialog.GetOptions().ok()?;
        dialog.SetOptions(options | FOS_PICKFOLDERS | FOS_FORCEFILESYSTEM).ok()?;
        dialog.Show(Some(owner)).ok()?;
        let path = dialog.GetResult().ok()?.GetDisplayName(SIGDN_FILESYSPATH).ok()?;
        let text = path.to_string().ok();
        CoTaskMemFree(Some(path.as_ptr().cast()));
        text
    }
}

/// Let the user choose files. `kinds` are a name and patterns such as `*.pdf`.
/// Call in the background, like [`pick_folder`].
pub fn pick_files(owner: WindowId, many: bool, kinds: Option<(&str, &str)>) -> Vec<PathBuf> {
    let owner = windows::Win32::Foundation::HWND(owner as _);
    let kinds = kinds.map(|(name, patterns)| (wide(name), wide(patterns)));
    // SAFETY: COM is initialised on this thread; the texts outlive the dialog,
    // and the paths are copied and freed.
    let chosen = || unsafe {
        let dialog: IFileOpenDialog = CoCreateInstance(&FileOpenDialog, None, CLSCTX_INPROC_SERVER)?;
        let many = if many { FOS_ALLOWMULTISELECT } else { FILEOPENDIALOGOPTIONS(0) };
        dialog.SetOptions(dialog.GetOptions()? | FOS_FORCEFILESYSTEM | FOS_FILEMUSTEXIST | many)?;
        if let Some((name, patterns)) = &kinds {
            let filter =
                COMDLG_FILTERSPEC { pszName: PCWSTR(name.as_ptr()), pszSpec: PCWSTR(patterns.as_ptr()) };
            dialog.SetFileTypes(&[filter])?;
        }
        dialog.Show(Some(owner))?;
        let items = dialog.GetResults()?;
        let mut paths = Vec::new();
        for at in 0..items.GetCount()? {
            let path = items.GetItemAt(at)?.GetDisplayName(SIGDN_FILESYSPATH)?;
            paths.extend(path.to_string().map(PathBuf::from));
            CoTaskMemFree(Some(path.as_ptr().cast()));
        }
        windows::core::Result::Ok(paths)
    };
    chosen().unwrap_or_default()
}

/// Let the user name a new file. Call in the background, like [`pick_folder`].
pub fn pick_place(owner: WindowId, name: &str, extension: &str) -> Option<PathBuf> {
    let owner = windows::Win32::Foundation::HWND(owner as _);
    let (name, kind, pattern) = (
        wide(&format!("{name}.{extension}")),
        wide(&extension.to_uppercase()),
        wide(&format!("*.{extension}")),
    );
    let extension = wide(extension);
    // SAFETY: COM is initialised on this thread; the texts outlive the dialog,
    // and the path is copied and freed.
    let chosen = || unsafe {
        let dialog: IFileSaveDialog = CoCreateInstance(&FileSaveDialog, None, CLSCTX_INPROC_SERVER)?;
        dialog.SetOptions(dialog.GetOptions()? | FOS_FORCEFILESYSTEM | FOS_OVERWRITEPROMPT)?;
        dialog.SetFileTypes(&[COMDLG_FILTERSPEC {
            pszName: PCWSTR(kind.as_ptr()),
            pszSpec: PCWSTR(pattern.as_ptr()),
        }])?;
        dialog.SetDefaultExtension(PCWSTR(extension.as_ptr()))?;
        dialog.SetFileName(PCWSTR(name.as_ptr()))?;
        dialog.Show(Some(owner))?;
        let path = dialog.GetResult()?.GetDisplayName(SIGDN_FILESYSPATH)?;
        let text = path.to_string().ok().map(PathBuf::from);
        CoTaskMemFree(Some(path.as_ptr().cast()));
        windows::core::Result::Ok(text)
    };
    chosen().ok().flatten()
}

/// Where browsers save files.
#[cfg(any(feature = "tool-phone", feature = "tool-download"))]
pub fn downloads() -> Option<PathBuf> {
    own_folder(&windows::Win32::UI::Shell::FOLDERID_Downloads)
}

/// Where Windows has the user's folders now; they can be moved.
#[cfg(feature = "tool-phone")]
pub fn own_folders() -> Vec<(&'static str, PathBuf)> {
    use windows::Win32::UI::Shell::{
        FOLDERID_Desktop, FOLDERID_Documents, FOLDERID_Downloads, FOLDERID_Music, FOLDERID_Pictures,
        FOLDERID_Videos,
    };
    let folders = [
        ("desktop", FOLDERID_Desktop),
        ("downloads", FOLDERID_Downloads),
        ("documents", FOLDERID_Documents),
        ("pictures", FOLDERID_Pictures),
        ("videos", FOLDERID_Videos),
        ("music", FOLDERID_Music),
    ];
    folders.iter().filter_map(|(key, id)| Some((*key, own_folder(id)?))).collect()
}

#[cfg(any(feature = "tool-phone", feature = "tool-download"))]
fn own_folder(id: &windows::core::GUID) -> Option<PathBuf> {
    use windows::Win32::UI::Shell::{KF_FLAG_DEFAULT, SHGetKnownFolderPath};
    // SAFETY: the path is copied and freed.
    unsafe {
        let path = SHGetKnownFolderPath(id, KF_FLAG_DEFAULT, None).ok()?;
        let text = path.to_string().ok();
        CoTaskMemFree(Some(path.as_ptr().cast()));
        text.map(PathBuf::from)
    }
}

/// Open the containing folder with the item selected.
pub fn reveal(path: &str) -> Result<(), String> {
    let text = wide(path);
    // SAFETY: the id list is checked for null, used once, and freed.
    unsafe {
        let item = ILCreateFromPathW(text.as_ptr());
        if item.is_null() {
            return Err(format!("Not found: {path}"));
        }
        let result = SHOpenFolderAndSelectItems(item, 0, null(), 0);
        ILFree(item);
        if result < 0 { Err(format!("Could not open the folder of {path}")) } else { Ok(()) }
    }
}

/// Programs come from System32 by full path, so a planted copy elsewhere on
/// the search path cannot be started instead.
fn system_path(program: &str) -> String {
    os::system_program(program)
}

fn system(program: &str, arguments: Option<&str>) -> Result<(), String> {
    execute(&system_path(program), arguments)
}

/// Run a system action. Actions about the app itself are handled by the app.
pub fn run(action: Action) -> Result<(), String> {
    // SAFETY (all blocks): plain calls without pointer arguments.
    let ok = match action {
        Action::LockScreen => unsafe { LockWorkStation() != 0 },
        Action::Sleep => unsafe { SetSuspendState(false, false, false) },
        Action::SignOut => unsafe { ExitWindowsEx(EWX_LOGOFF, 0) != 0 },
        Action::EmptyRecycleBin => {
            // An already empty bin is reported as an error; both mean "empty".
            unsafe { SHEmptyRecycleBinW(null_mut(), null(), SHERB_NOCONFIRMATION) };
            true
        }
        Action::Restart => return system("shutdown.exe", Some("/r /t 0")),
        Action::ShutDown => return system("shutdown.exe", Some("/s /t 0")),
        Action::OpenSettings => return execute("ms-settings:", None),
        Action::OpenTaskManager => return system("Taskmgr.exe", None),
        Action::OpenControlPanel => return system("control.exe", None),
        Action::OpenDeviceManager => return system("devmgmt.msc", None),
        Action::OpenTerminal => return system(r"WindowsPowerShell\v1.0\powershell.exe", None),
        Action::RebuildIndex
        | Action::ClearClipboardHistory
        | Action::ClearSearchHistory
        | Action::Preferences
        | Action::EditConfig
        | Action::ReloadConfig
        | Action::Quit => return Err("handled by the app".into()),
    };
    if ok { Ok(()) } else { Err(format!("Windows refused: {}", action.info().title)) }
}

pub fn edit_config() -> Result<(), String> {
    system("notepad.exe", Some(&format!("\"{}\"", super::config_path().display())))
}

pub fn startup_enabled() -> bool {
    let (key, value) = (wide(RUN_KEY), wide(RUN_VALUE));
    // SAFETY: only asks whether the value exists; no output buffer.
    unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            key.as_ptr(),
            value.as_ptr(),
            RRF_RT_REG_SZ,
            null_mut(),
            null_mut(),
            null_mut(),
        ) == ERROR_SUCCESS
    }
}

/// Add or remove the per-user "Run" entry for this executable.
pub fn set_startup(enabled: bool) -> Result<(), String> {
    let (key, value, old) = (wide(RUN_KEY), wide(RUN_VALUE), wide(OLD_NAME));
    // SAFETY: both strings are NUL-terminated. Usually there is no such value.
    unsafe { RegDeleteKeyValueW(HKEY_CURRENT_USER, key.as_ptr(), old.as_ptr()) };
    if !enabled {
        if startup_enabled() {
            // SAFETY: both strings are NUL-terminated.
            unsafe { RegDeleteKeyValueW(HKEY_CURRENT_USER, key.as_ptr(), value.as_ptr()) };
        }
        return Ok(());
    }
    let program = std::env::current_exe().map_err(|e| e.to_string())?;
    let command = wide(&format!("\"{}\" --hidden", program.display()));
    // SAFETY: the byte length covers `command` including its NUL.
    let result = unsafe {
        RegSetKeyValueW(
            HKEY_CURRENT_USER,
            key.as_ptr(),
            value.as_ptr(),
            REG_SZ,
            command.as_ptr().cast(),
            size_of_val(command.as_slice()) as u32,
        )
    };
    if result == ERROR_SUCCESS { Ok(()) } else { Err(format!("could not register startup (error {result})")) }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn console_programs_keep_their_window() {
        let ipconfig = system_path("ipconfig.exe");
        let launch = command(&ipconfig, "");
        assert_eq!(launch.file, system_path("cmd.exe"));
        assert_eq!(launch.arguments, format!("/k \"\"{ipconfig}\"\""));
        assert_eq!(command(&ipconfig, "/all").arguments, format!("/k \"\"{ipconfig}\" /all\""));
        assert_eq!(command(&system_path("mspaint.exe"), "a.png").arguments, "a.png");
    }

    #[test]
    fn elevation_goes_through_a_program() {
        assert_eq!(elevated(r"C:\a b\x.EXE", "/s").unwrap(), Launch::new(r"C:\a b\x.EXE").with("/s"));
        assert_eq!(
            elevated(r"C:\s.msc", "").unwrap(),
            Launch::new(system_path("mmc.exe")).with("\"C:\\s.msc\"")
        );
        assert_eq!(elevated(r"C:\report.pdf", ""), None);
        let settings = App { target: "ms-settings:".into(), source: Source::Setting, ..App::default() };
        assert_eq!(start_elevated(&settings), None);
    }
}
