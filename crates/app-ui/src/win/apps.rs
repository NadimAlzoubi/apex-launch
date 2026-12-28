//! Everything that can be started by name. The installed applications, desktop
//! and Store alike, come from `shell:AppsFolder`: the list the Start menu shows,
//! with its localized names.

use std::path::{Path, PathBuf};

use core_engine::index::App;
use core_engine::tools;
use windows::Win32::Foundation::PROPERTYKEY;
use windows::Win32::Storage::EnhancedStorage::{PKEY_Link_Arguments, PKEY_Link_TargetParsingPath};
use windows::Win32::System::Com::{COINIT_APARTMENTTHREADED, CoInitializeEx, CoTaskMemFree};
use windows::Win32::UI::Shell::{
    BHID_EnumItems, FOLDERID_AppsFolder, IEnumShellItems, IShellItem, IShellItem2, KF_FLAG_DEFAULT,
    SHGetKnownFolderItem, SIGDN, SIGDN_NORMALDISPLAY, SIGDN_PARENTRELATIVEPARSING,
};
use windows::core::{Interface, PWSTR};

/// Call from a worker thread; it takes a moment and initialises COM.
pub fn all() -> Vec<App> {
    let installed = installed().unwrap_or_else(|e| {
        super::log(&format!("app list unavailable: {e}"));
        Vec::new()
    });
    let windows = std::env::var_os("SystemRoot").map_or_else(|| PathBuf::from(r"C:\Windows"), PathBuf::from);
    let path = std::env::var_os("PATH").unwrap_or_default();
    tools::complete(installed, &windows, tools::registered(), std::env::split_paths(&path))
}

fn installed() -> windows::core::Result<Vec<App>> {
    // SAFETY: COM is initialised on this thread before any COM object is used.
    let mut apps = unsafe {
        let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
        let folder: IShellItem = SHGetKnownFolderItem(&FOLDERID_AppsFolder, KF_FLAG_DEFAULT, None)?;
        let items: IEnumShellItems = folder.BindToHandler(None, &BHID_EnumItems)?;
        let mut apps = Vec::new();
        loop {
            let mut next = [None];
            items.Next(&mut next, None)?;
            let [Some(item)] = next else { break };
            if let (Ok(name), Ok(target)) =
                (display_name(&item, SIGDN_NORMALDISPLAY), display_name(&item, SIGDN_PARENTRELATIVEPARSING))
            {
                let program = property(&item, &PKEY_Link_TargetParsingPath)
                    .filter(|p| p.get(1..3) == Some(":\\") && Path::new(p).is_file());
                let arguments = property(&item, &PKEY_Link_Arguments).unwrap_or_default();
                apps.push(App { name, target, program, arguments, ..App::default() });
            }
        }
        apps
    };
    // Uninstallers sit in the Start menu too; one stray Enter should not run one.
    apps.retain(|app| !app.name.to_lowercase().starts_with("uninstall"));
    Ok(apps)
}

fn display_name(item: &IShellItem, form: SIGDN) -> windows::core::Result<String> {
    // SAFETY: the returned string is owned by this function.
    unsafe { take(item.GetDisplayName(form)?) }
}

fn property(item: &IShellItem, key: &PROPERTYKEY) -> Option<String> {
    let item: IShellItem2 = item.cast().ok()?;
    // SAFETY: the returned string is owned by this function.
    unsafe { take(item.GetString(key).ok()?).ok() }
}

/// Copy a string returned by COM and free it.
///
/// # Safety
/// `text` must be a string that the caller has to free.
unsafe fn take(text: PWSTR) -> windows::core::Result<String> {
    // SAFETY: valid per the contract above, and freed exactly once.
    unsafe {
        let copy = text.to_string();
        CoTaskMemFree(Some(text.0.cast()));
        Ok(copy?)
    }
}
