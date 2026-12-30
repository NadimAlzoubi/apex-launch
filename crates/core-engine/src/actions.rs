//! The fixed allowlist behind the `>` prefix.
//!
//! Whatever is typed after `>` only ever selects one of these entries. Typed
//! commands, as in the Windows "Run" dialog, are a separate result (without
//! `>`), and the ones that end work or erase data ask first.

use crate::rank::Ranker;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Action {
    LockScreen,
    Sleep,
    SignOut,
    Restart,
    ShutDown,
    EmptyRecycleBin,
    OpenSettings,
    OpenTaskManager,
    OpenControlPanel,
    OpenDeviceManager,
    OpenTerminal,
    RebuildIndex,
    ClearClipboardHistory,
    Preferences,
    ClearSearchHistory,
    EditConfig,
    ReloadConfig,
    Quit,
}

pub struct ActionInfo {
    pub action: Action,
    pub title: &'static str,
    pub detail: &'static str,
    keywords: &'static str,
    /// The question to ask first. `Some` for anything that loses data or work.
    pub confirm: Option<&'static str>,
}

/// The question and button for a typed command that ends work or erases data.
pub fn command_risk(program: &str) -> Option<(&'static str, &'static str)> {
    let name = program.rsplit(['\\', '/']).next()?.to_ascii_lowercase();
    Some(match name.split('.').next()? {
        "shutdown" => ("Run this shutdown command?", "Run"),
        "logoff" => ("Sign out? Unsaved work will be lost.", "Sign out"),
        "taskkill" | "tskill" => ("End these processes? Unsaved work will be lost.", "End"),
        "format" => ("Format a drive? Everything on it will be erased.", "Format"),
        "diskpart" | "cipher" | "vssadmin" | "wbadmin" | "bcdedit" | "reg" | "sc" => {
            ("Run this command? It can change or erase important data.", "Run")
        }
        _ => return None,
    })
}

const fn info(
    action: Action,
    title: &'static str,
    detail: &'static str,
    keywords: &'static str,
    confirm: Option<&'static str>,
) -> ActionInfo {
    ActionInfo { action, title, detail, keywords, confirm }
}

pub const ACTIONS: &[ActionInfo] = &[
    info(Action::LockScreen, "Lock screen", "Lock this PC", "قفل الشاشة", None),
    info(
        Action::Sleep,
        "Sleep",
        "Put this PC to sleep",
        "suspend سكون السكون",
        Some("Put this PC to sleep now?"),
    ),
    info(
        Action::SignOut,
        "Sign out",
        "End your Windows session",
        "logout log off خروج تسجيل",
        Some("Sign out? Unsaved work in open apps will be lost."),
    ),
    info(
        Action::Restart,
        "Restart",
        "Restart this PC",
        "reboot إعادة تشغيل التشغيل",
        Some("Restart this PC? Unsaved work in open apps will be lost."),
    ),
    info(
        Action::ShutDown,
        "Shut down",
        "Turn off this PC",
        "shutdown power off إيقاف التشغيل",
        Some("Shut down this PC? Unsaved work in open apps will be lost."),
    ),
    info(
        Action::EmptyRecycleBin,
        "Empty Recycle Bin",
        "Permanently delete its contents",
        "trash سلة المحذوفات إفراغ",
        Some("Empty the Recycle Bin? Its files will be permanently deleted."),
    ),
    info(Action::OpenSettings, "Windows Settings", "Open Settings", "preferences إعدادات ويندوز", None),
    info(
        Action::OpenTaskManager,
        "Task Manager",
        "Open Task Manager",
        "processes taskmgr إدارة المهام",
        None,
    ),
    info(Action::OpenControlPanel, "Control Panel", "Open Control Panel", "لوحة التحكم", None),
    info(
        Action::OpenDeviceManager,
        "Device Manager",
        "Open Device Manager",
        "drivers hardware إدارة الأجهزة تعريفات",
        None,
    ),
    info(
        Action::OpenTerminal,
        "Terminal",
        "Open Windows PowerShell",
        "powershell console shell سطر الأوامر",
        None,
    ),
    info(
        Action::RebuildIndex,
        "Rebuild index",
        "Scan all configured folders again",
        "refresh reindex فهرس إعادة الفهرسة",
        None,
    ),
    info(
        Action::ClearClipboardHistory,
        "Clear clipboard history",
        "Delete saved clips; pinned clips stay",
        "delete clips حافظة مسح سجل الحافظة",
        Some("Delete all clips that are not pinned? This cannot be undone."),
    ),
    info(
        Action::ClearSearchHistory,
        "Clear search history",
        "Forget what was searched for",
        "delete searches مسح سجل البحث",
        Some("Forget all earlier searches? This cannot be undone."),
    ),
    info(
        Action::Preferences,
        "apex-launch settings",
        "Language, colors, shortcut and folders",
        "preferences options language theme إعدادات اللغة المظهر",
        None,
    ),
    info(
        Action::EditConfig,
        "Edit configuration",
        "Open config.toml",
        "settings preferences toml تعديل ملف الإعدادات",
        None,
    ),
    info(
        Action::ReloadConfig,
        "Reload configuration",
        "Apply changes to config.toml",
        "refresh settings إعادة تحميل الإعدادات",
        None,
    ),
    info(Action::Quit, "Quit apex-launch", "Stop the background process", "exit close إنهاء", None),
];

impl Action {
    pub fn info(self) -> &'static ActionInfo {
        ACTIONS.iter().find(|i| i.action == self).expect("every action is listed")
    }
}

impl Action {
    /// Opens a Windows tool that a normal search finds as well.
    pub fn opens_tool(self) -> bool {
        matches!(
            self,
            Self::OpenSettings
                | Self::OpenTaskManager
                | Self::OpenControlPanel
                | Self::OpenDeviceManager
                | Self::OpenTerminal
        )
    }
}

/// Allowlisted actions matching `query`, best first. Empty lists everything.
pub fn search(query: &str) -> Vec<(&'static ActionInfo, u32)> {
    let mut ranker = Ranker::new(query);
    let mut found: Vec<_> = ACTIONS
        .iter()
        .filter_map(|info| {
            let title = ranker.score(info.title);
            let keyword = info.keywords.split(' ').filter_map(|k| ranker.score(k)).max();
            title.max(keyword.map(|s| s.saturating_sub(30))).map(|score| (info, score))
        })
        .collect();
    found.sort_by_key(|(_, score)| std::cmp::Reverse(*score));
    found
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn everything_destructive_asks_first() {
        for action in [
            Action::Sleep,
            Action::SignOut,
            Action::Restart,
            Action::ShutDown,
            Action::EmptyRecycleBin,
            Action::ClearClipboardHistory,
        ] {
            assert!(action.info().confirm.is_some(), "{action:?}");
        }
    }

    #[test]
    fn arbitrary_commands_match_nothing() {
        assert!(search("del /s /q c:\\").is_empty());
        assert!(search("cmd.exe /c calc").is_empty());
    }

    #[test]
    fn finds_by_title_and_keyword() {
        assert_eq!(search("lock")[0].0.action, Action::LockScreen);
        assert_eq!(search("reboot")[0].0.action, Action::Restart);
        assert_eq!(search("إيقاف")[0].0.action, Action::ShutDown);
        assert_eq!(search("").len(), ACTIONS.len());
    }

    #[test]
    fn risky_commands_ask() {
        for risky in [r"C:\Windows\System32\shutdown.exe", "TASKKILL.EXE", r"C:\Windows\System32\format.com"]
        {
            assert!(command_risk(risky).is_some(), "{risky}");
        }
        for harmless in [r"C:\Windows\System32\ipconfig.exe", r"C:\shutdown\notepad.exe", "shell:sendto"] {
            assert!(command_risk(harmless).is_none(), "{harmless}");
        }
    }
}
