//! Small safe wrappers around the Windows calls that several modules need.

use std::ffi::c_void;
use std::path::PathBuf;
use std::ptr::{null, null_mut};

use windows_sys::Win32::Foundation::{CloseHandle, ERROR_SUCCESS, GetLastError, HANDLE, SYSTEMTIME};
use windows_sys::Win32::Security::{
    GetSidSubAuthority, GetSidSubAuthorityCount, GetTokenInformation, TOKEN_ELEVATION, TOKEN_MANDATORY_LABEL,
    TOKEN_QUERY, TokenElevation, TokenIntegrityLevel,
};
use windows_sys::Win32::System::Registry::{
    HKEY, HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE, KEY_READ, KEY_SET_VALUE, KEY_WOW64_32KEY, KEY_WOW64_64KEY,
    REG_BINARY, REG_EXPAND_SZ, REG_SZ, RegCloseKey, RegCreateKeyExW, RegEnumKeyExW, RegEnumValueW,
    RegOpenKeyExW, RegQueryValueExW, RegSetValueExW,
};
use windows_sys::Win32::System::SystemInformation::GetLocalTime;
use windows_sys::Win32::System::Threading::{
    GetCurrentProcess, OpenProcess, OpenProcessToken, PROCESS_QUERY_LIMITED_INFORMATION,
};

pub fn wide(text: &str) -> Vec<u16> {
    text.encode_utf16().chain([0]).collect()
}

/// The text before the first NUL.
pub fn narrow(units: &[u16]) -> String {
    let end = units.iter().position(|u| *u == 0).unwrap_or(units.len());
    String::from_utf16_lossy(&units[..end])
}

/// # Safety
/// `text` is null or points to a NUL-terminated string.
pub unsafe fn from_pointer(text: *const u16) -> String {
    if text.is_null() {
        return String::new();
    }
    // SAFETY: stops at the terminating NUL that the caller vouches for.
    unsafe {
        let length = (0..).take_while(|&i| *text.add(i) != 0).count();
        String::from_utf16_lossy(std::slice::from_raw_parts(text, length))
    }
}

pub fn last_error() -> u32 {
    // SAFETY: no preconditions.
    unsafe { GetLastError() }
}

/// What Windows says about an error code.
pub fn describe(code: u32) -> String {
    let text = std::io::Error::from_raw_os_error(code as i32).to_string();
    text.split(" (os error").next().unwrap_or_default().trim_end_matches('.').to_owned()
}

/// A kernel handle, closed when dropped.
pub struct Handle(pub HANDLE);

impl Handle {
    pub fn new(handle: HANDLE) -> Option<Self> {
        (!handle.is_null() && handle as isize != -1).then_some(Self(handle))
    }
}

impl Drop for Handle {
    fn drop(&mut self) {
        // SAFETY: owned and valid by construction.
        unsafe { CloseHandle(self.0) };
    }
}

/// Is this process running with administrator rights?
pub fn is_elevated() -> bool {
    let mut token = null_mut();
    let mut elevation = TOKEN_ELEVATION::default();
    let mut size = 0;
    // SAFETY: the buffer is one TOKEN_ELEVATION, and the token is closed.
    unsafe {
        if OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token) == 0 {
            return false;
        }
        let token = Handle(token);
        GetTokenInformation(
            token.0,
            TokenElevation,
            (&raw mut elevation).cast(),
            size_of::<TOKEN_ELEVATION>() as u32,
            &mut size,
        ) != 0
            && elevation.TokenIsElevated != 0
    }
}

/// How much a process may do. Windows lets none act on one with more.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Rights {
    /// Kept in a sandbox, like the pages of a browser.
    Restricted,
    Normal,
    Administrator,
    System,
}

/// `None` when Windows does not tell, as about most of its own services.
pub fn rights(pid: u32) -> Option<Rights> {
    let mut token = null_mut();
    // The label, and behind it the identifier it points to.
    let mut buffer = [0u64; 16];
    let mut size = 0;
    // SAFETY: handles are checked and closed; the size describes the buffer,
    // and the identifier that Windows wrote into it is read before it goes.
    let level = unsafe {
        let process = Handle::new(OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid))?;
        if OpenProcessToken(process.0, TOKEN_QUERY, &mut token) == 0 {
            return None;
        }
        let token = Handle(token);
        let room = size_of_val(&buffer) as u32;
        let buffer = buffer.as_mut_ptr();
        if GetTokenInformation(token.0, TokenIntegrityLevel, buffer.cast(), room, &mut size) == 0 {
            return None;
        }
        let label = (*buffer.cast::<TOKEN_MANDATORY_LABEL>()).Label.Sid;
        let last = u32::from(*GetSidSubAuthorityCount(label)).checked_sub(1)?;
        *GetSidSubAuthority(label, last)
    };
    Some(match level {
        0x4000.. => Rights::System,
        0x3000.. => Rights::Administrator,
        0x2000.. => Rights::Normal,
        _ => Rights::Restricted,
    })
}

pub fn windows_folder() -> PathBuf {
    std::env::var_os("SystemRoot").map_or_else(|| PathBuf::from(r"C:\Windows"), PathBuf::from)
}

/// Programs are started from System32 by full path, so a planted copy
/// elsewhere on the search path cannot run instead.
pub fn system_program(name: &str) -> String {
    windows_folder().join("System32").join(name).to_string_lossy().into_owned()
}

/// Fill with random bytes that nobody can guess.
pub fn random(bytes: &mut [u8]) -> Result<(), String> {
    use windows_sys::Win32::Security::Cryptography::{BCRYPT_USE_SYSTEM_PREFERRED_RNG, BCryptGenRandom};
    // SAFETY: writes as many bytes as the slice has.
    let status = unsafe {
        BCryptGenRandom(
            std::ptr::null_mut(),
            bytes.as_mut_ptr(),
            bytes.len() as u32,
            BCRYPT_USE_SYSTEM_PREFERRED_RNG,
        )
    };
    if status == 0 { Ok(()) } else { Err("Windows has no random numbers".into()) }
}

/// Put off the moment when Windows goes to sleep by itself.
#[cfg(feature = "tool-phone")]
pub fn stay_awake() {
    use windows_sys::Win32::System::Power::{ES_SYSTEM_REQUIRED, SetThreadExecutionState};
    // SAFETY: no preconditions; without ES_CONTINUOUS it only counts once.
    unsafe { SetThreadExecutionState(ES_SYSTEM_REQUIRED) };
}

/// Local wall-clock time.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Moment {
    pub year: u16,
    pub month: u16,
    pub day: u16,
    pub hour: u16,
    pub minute: u16,
    pub second: u16,
}

impl Moment {
    pub fn now() -> Self {
        let mut t = SYSTEMTIME::default();
        // SAFETY: writes one SYSTEMTIME.
        unsafe { GetLocalTime(&mut t) };
        Self {
            year: t.wYear,
            month: t.wMonth,
            day: t.wDay,
            hour: t.wHour,
            minute: t.wMinute,
            second: t.wSecond,
        }
    }

    pub fn date(&self) -> String {
        format!("{:04}-{:02}-{:02}", self.year, self.month, self.day)
    }

    pub fn time(&self) -> String {
        format!("{:02}:{:02}", self.hour, self.minute)
    }

    /// Usable in a file name.
    pub fn stamp(&self) -> String {
        format!("{}-{:02}{:02}{:02}", self.date().replace('-', ""), self.hour, self.minute, self.second)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Hive {
    User,
    Machine,
    /// The view that 32-bit programs see.
    Machine32,
}

impl Hive {
    fn root(self) -> (HKEY, u32) {
        match self {
            Self::User => (HKEY_CURRENT_USER, 0),
            Self::Machine => (HKEY_LOCAL_MACHINE, KEY_WOW64_64KEY),
            Self::Machine32 => (HKEY_LOCAL_MACHINE, KEY_WOW64_32KEY),
        }
    }
}

/// An open registry key.
pub struct Key(HKEY);

impl Drop for Key {
    fn drop(&mut self) {
        // SAFETY: owned and valid by construction.
        unsafe { RegCloseKey(self.0) };
    }
}

pub struct Value {
    pub name: String,
    pub kind: u32,
    pub data: Vec<u8>,
}

impl Value {
    /// The text as stored, with `%VARIABLES%` not expanded.
    pub fn text(&self) -> Option<String> {
        if !matches!(self.kind, REG_SZ | REG_EXPAND_SZ) {
            return None;
        }
        let units: Vec<u16> = self.data.as_chunks::<2>().0.iter().map(|b| u16::from_le_bytes(*b)).collect();
        Some(narrow(&units))
    }
}

impl Key {
    pub fn open(hive: Hive, path: &str) -> Option<Self> {
        let (root, view) = hive.root();
        let path = wide(path);
        let mut key = null_mut();
        // SAFETY: `path` is NUL-terminated; `key` receives an owned handle.
        let code = unsafe { RegOpenKeyExW(root, path.as_ptr(), 0, KEY_READ | view, &mut key) };
        (code == ERROR_SUCCESS).then_some(Self(key))
    }

    pub fn value(&self, name: &str) -> Option<Value> {
        let wide_name = wide(name);
        let (mut kind, mut size) = (0, 0u32);
        // SAFETY: first asks for the size, then reads at most that many bytes.
        unsafe {
            let read = |kind: &mut u32, data: *mut u8, size: &mut u32| {
                RegQueryValueExW(self.0, wide_name.as_ptr(), null(), kind, data, size)
            };
            if read(&mut kind, null_mut(), &mut size) != ERROR_SUCCESS {
                return None;
            }
            let mut data = vec![0u8; size as usize];
            if read(&mut kind, data.as_mut_ptr(), &mut size) != ERROR_SUCCESS {
                return None;
            }
            data.truncate(size as usize);
            Some(Value { name: name.into(), kind, data })
        }
    }

    pub fn values(&self) -> Vec<Value> {
        let mut found = Vec::new();
        // The longest name the registry allows.
        let mut name = vec![0u16; 16_384];
        for index in 0.. {
            let mut length = name.len() as u32;
            // SAFETY: the buffer and its length match; no data is requested.
            let code = unsafe {
                RegEnumValueW(
                    self.0,
                    index,
                    name.as_mut_ptr(),
                    &mut length,
                    null(),
                    null_mut(),
                    null_mut(),
                    null_mut(),
                )
            };
            if code != ERROR_SUCCESS {
                break;
            }
            found.extend(self.value(&String::from_utf16_lossy(&name[..length as usize])));
        }
        found
    }

    pub fn subkeys(&self) -> Vec<String> {
        let mut found = Vec::new();
        let mut name = [0u16; 256];
        for index in 0.. {
            let mut length = name.len() as u32;
            // SAFETY: the buffer and its length match.
            let code = unsafe {
                RegEnumKeyExW(
                    self.0,
                    index,
                    name.as_mut_ptr(),
                    &mut length,
                    null(),
                    null_mut(),
                    null_mut(),
                    null_mut(),
                )
            };
            if code != ERROR_SUCCESS {
                break;
            }
            found.push(String::from_utf16_lossy(&name[..length as usize]));
        }
        found
    }
}

/// Write one binary value, creating the key when needed.
pub fn set_binary(hive: Hive, path: &str, name: &str, data: &[u8]) -> Result<(), u32> {
    let (root, view) = hive.root();
    let (path, name) = (wide(path), wide(name));
    let mut key = null_mut();
    // SAFETY: both strings are NUL-terminated, and the length describes `data`.
    unsafe {
        let code = RegCreateKeyExW(
            root,
            path.as_ptr(),
            0,
            null(),
            0,
            KEY_SET_VALUE | view,
            null(),
            &mut key,
            null_mut(),
        );
        if code != ERROR_SUCCESS {
            return Err(code);
        }
        let key = Key(key);
        match RegSetValueExW(key.0, name.as_ptr(), 0, REG_BINARY, data.as_ptr(), data.len() as u32) {
            ERROR_SUCCESS => Ok(()),
            code => Err(code),
        }
    }
}

/// Replace `%NAME%`; unknown names stay as they are.
pub fn expand_variables(text: &str, variable: impl Fn(&str) -> Option<String>) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(start) = rest.find('%') {
        out.push_str(&rest[..start]);
        let after = &rest[start + 1..];
        match after.find('%').and_then(|end| Some((end, variable(&after[..end])?))) {
            Some((end, value)) => {
                out.push_str(&value);
                rest = &after[end + 1..];
            }
            None => {
                out.push('%');
                rest = after;
            }
        }
    }
    out + rest
}

/// Call a Windows function that fills a buffer and reports the size it needs.
/// `read` gets the buffer and its size in bytes and returns an error code.
pub fn grow(mut read: impl FnMut(*mut c_void, &mut u32) -> u32) -> Result<Vec<u64>, u32> {
    const RETRY: [u32; 3] = [122, 234, 111]; // insufficient buffer, more data, overflow
    let mut size = 16 * 1024u32;
    for _ in 0..8 {
        // u64 elements give the alignment every returned structure needs.
        let mut buffer = vec![0u64; (size as usize).div_ceil(8)];
        let mut needed = (buffer.len() * 8) as u32;
        match read(buffer.as_mut_ptr().cast(), &mut needed) {
            ERROR_SUCCESS => return Ok(buffer),
            code if RETRY.contains(&code) => size = needed.max(size) + 4096,
            code => return Err(code),
        }
    }
    Err(122)
}

/// One argument quoted the way Windows programs split their command line.
pub fn quote(argument: &str) -> String {
    if !argument.is_empty() && !argument.contains([' ', '\t', '"']) {
        return argument.into();
    }
    let mut out = String::from('"');
    let mut slashes = 0;
    for c in argument.chars() {
        match c {
            '\\' => slashes += 1,
            '"' => {
                // Backslashes before a quote count double, plus one for it.
                out.extend(std::iter::repeat_n('\\', slashes + 1));
                slashes = 0;
            }
            _ => slashes = 0,
        }
        out.push(c);
    }
    out.extend(std::iter::repeat_n('\\', slashes));
    out.push('"');
    out
}

/// Room for more files where this folder is, and the size of that drive.
pub fn room(path: &std::path::Path) -> (u64, u64) {
    let path = wide(&path.to_string_lossy());
    let (mut free, mut size) = (0, 0);
    // SAFETY: the path is NUL-terminated.
    unsafe {
        windows_sys::Win32::Storage::FileSystem::GetDiskFreeSpaceExW(
            path.as_ptr(),
            &mut free,
            &mut size,
            null_mut(),
        )
    };
    (free, size)
}

/// Room for more files where this folder is.
pub fn free_bytes(path: &std::path::Path) -> u64 {
    room(path).0
}

/// Move a file or a folder to the Recycle Bin.
pub fn recycle(path: &std::path::Path) -> bool {
    use windows_sys::Win32::UI::Shell::{
        FO_DELETE, FOF_ALLOWUNDO, FOF_NOCONFIRMATION, FOF_NOERRORUI, FOF_SILENT, FOF_WANTNUKEWARNING,
        SHFILEOPSTRUCTW, SHFileOperationW,
    };
    // A list of names, ended by an empty one.
    let mut from = wide(&path.to_string_lossy());
    from.push(0);
    let mut operation = SHFILEOPSTRUCTW {
        wFunc: FO_DELETE,
        pFrom: from.as_ptr(),
        // Still warns when a drive has no Recycle Bin.
        fFlags: (FOF_ALLOWUNDO | FOF_NOCONFIRMATION | FOF_NOERRORUI | FOF_SILENT | FOF_WANTNUKEWARNING)
            as u16,
        ..Default::default()
    };
    // SAFETY: `from` is doubly NUL-terminated and outlives the call.
    let code = unsafe { SHFileOperationW(&mut operation) };
    code == 0 && operation.fAnyOperationsAborted == 0
}

/// Windows deletes for good where there is no Recycle Bin.
pub fn has_bin(path: &std::path::Path) -> bool {
    use windows_sys::Win32::Storage::FileSystem::GetDriveTypeW;
    const FIXED: u32 = 3;
    // A folder may lead to another drive.
    let parent = path.parent().and_then(|p| std::fs::canonicalize(p).ok());
    let here = parent.as_deref().unwrap_or(path).to_string_lossy();
    let root = here.strip_prefix(r"\\?\").unwrap_or(&here).get(..3).map(wide);
    // SAFETY: the path is NUL-terminated.
    root.is_some_and(|root| unsafe { GetDriveTypeW(root.as_ptr()) } == FIXED)
}

/// Put `new` in the place of `old`, which keeps its permissions and the day it
/// was made. There is no moment in which neither of them is there.
pub fn replace(new: &std::path::Path, old: &std::path::Path) -> std::io::Result<()> {
    use windows_sys::Win32::Foundation::{ERROR_SHARING_VIOLATION, ERROR_UNABLE_TO_REMOVE_REPLACED};
    use windows_sys::Win32::Storage::FileSystem::{REPLACEFILE_IGNORE_MERGE_ERRORS, ReplaceFileW};
    let (to, from) = (wide(&old.to_string_lossy()), wide(&new.to_string_lossy()));
    let (none, unused) = (std::ptr::null(), std::ptr::null());
    // SAFETY: both paths are NUL-terminated, and the others may be left out.
    let is_done = unsafe {
        ReplaceFileW(to.as_ptr(), from.as_ptr(), none, REPLACEFILE_IGNORE_MERGE_ERRORS, unused, unused)
    };
    if is_done != 0 {
        return Ok(());
    }
    let error = std::io::Error::last_os_error();
    match error.raw_os_error().map(|e| e as u32) {
        Some(ERROR_SHARING_VIOLATION | ERROR_UNABLE_TO_REMOVE_REPLACED) => {
            Err(std::io::Error::from_raw_os_error(ERROR_SHARING_VIOLATION as i32))
        }
        // Some drives do not know this.
        _ => std::fs::rename(new, old),
    }
}

/// Let a file have holes. Without this, Windows writes zeros over everything
/// before a block that is written far into a new file, which can take minutes.
/// Drives that cannot do it (FAT) only lose that advantage.
#[cfg(feature = "tool-download")]
pub fn allow_holes(file: &std::fs::File) -> bool {
    use std::os::windows::io::AsRawHandle;
    use windows_sys::Win32::System::IO::DeviceIoControl;
    use windows_sys::Win32::System::Ioctl::FSCTL_SET_SPARSE;
    let mut returned = 0;
    // SAFETY: the handle is open for as long as `file` is borrowed. This code
    // takes no input and gives no output, so null buffers of size 0 are right.
    unsafe {
        DeviceIoControl(
            file.as_raw_handle(),
            FSCTL_SET_SPARSE,
            null(),
            0,
            null_mut(),
            0,
            &mut returned,
            null_mut(),
        ) != 0
    }
}

/// 1536 -> "1.5 KB"
pub fn size(bytes: u64) -> String {
    const UNITS: [&str; 5] = ["B", "KB", "MB", "GB", "TB"];
    let mut value = bytes as f64;
    let mut unit = 0;
    while value >= 1000.0 && unit < UNITS.len() - 1 {
        value /= 1024.0;
        unit += 1;
    }
    if unit == 0 || value >= 100.0 {
        format!("{value:.0} {}", UNITS[unit])
    } else {
        format!("{value:.1} {}", UNITS[unit])
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sizes() {
        assert_eq!([0, 999, 1536, 5 << 30].map(size), ["0 B", "999 B", "1.5 KB", "5.0 GB"]);
        assert_eq!(size(300 << 20), "300 MB");
    }

    #[test]
    fn variables() {
        let known = |name: &str| (name == "A").then(|| "x%".to_owned());
        assert_eq!(expand_variables("%A%\\b", known), "x%\\b");
        assert_eq!(expand_variables("100%", known), "100%");
        assert_eq!(expand_variables("%no%A%", known), "%nox%");
    }

    #[test]
    fn quoting_survives_the_windows_rules() {
        assert_eq!(quote("plain"), "plain");
        assert_eq!(quote(""), "\"\"");
        assert_eq!(quote("a b"), "\"a b\"");
        assert_eq!(quote(r"C:\a b\"), r#""C:\a b\\""#);
        assert_eq!(quote(r#"say "hi""#), r#""say \"hi\"""#);
    }

    #[test]
    fn rights_of_processes() {
        let ours = rights(std::process::id()).unwrap();
        assert_eq!(ours >= Rights::Administrator, is_elevated());
        assert!(Rights::System > Rights::Administrator && Rights::Administrator > Rights::Normal);
        assert_eq!(rights(u32::MAX), None);
    }

    #[test]
    fn registry_and_time_can_be_read() {
        let key = Key::open(Hive::Machine, r"SOFTWARE\Microsoft\Windows NT\CurrentVersion").unwrap();
        assert!(key.value("ProductName").unwrap().text().unwrap().contains("Windows"));
        assert!(!key.subkeys().is_empty() && !key.values().is_empty());
        assert!(Moment::now().year >= 2026);
    }
}
