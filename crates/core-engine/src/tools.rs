//! Windows tools, Settings pages and programs on `PATH`: things people start
//! by name that the Start menu list lacks or calls something else.

use std::collections::HashSet;
use std::path::{Path, PathBuf};

use crate::index::{App, Source};

/// Name, file below the Windows folder, and other names separated by `|`.
const TOOLS: &[(&str, &str, &str)] = &[
    ("Command Prompt", r"System32\cmd.exe", "cmd|command line|console|dos|terminal|موجه الاوامر|سطر الاوامر"),
    (
        "Windows PowerShell",
        r"System32\WindowsPowerShell\v1.0\powershell.exe",
        "powershell|terminal|console|shell|باورشيل|طرفية",
    ),
    ("Registry Editor", "regedit.exe", "regedit|registry|محرر التسجيل|الريجستري|ريجستري"),
    ("Task Manager", r"System32\Taskmgr.exe", "taskmgr|processes|ادارة المهام|مدير المهام"),
    ("Control Panel", r"System32\control.exe", "control|لوحة التحكم"),
    ("Device Manager", r"System32\devmgmt.msc", "devmgmt.msc|drivers|hardware|ادارة الاجهزة|تعريفات"),
    ("Services", r"System32\services.msc", "services.msc|خدمات"),
    ("Disk Management", r"System32\diskmgmt.msc", "diskmgmt.msc|partitions|ادارة الاقراص|تقسيم القرص"),
    ("Computer Management", r"System32\compmgmt.msc", "compmgmt.msc|ادارة الكمبيوتر"),
    ("Event Viewer", r"System32\eventvwr.msc", "eventvwr.msc|logs|عارض الاحداث"),
    ("Task Scheduler", r"System32\taskschd.msc", "taskschd.msc|schedule|جدولة المهام"),
    ("Performance Monitor", r"System32\perfmon.msc", "perfmon.msc|مراقب الاداء"),
    ("Resource Monitor", r"System32\resmon.exe", "resmon|مراقب الموارد"),
    ("Local Group Policy Editor", r"System32\gpedit.msc", "gpedit.msc|group policy|سياسة المجموعة"),
    ("Local Security Policy", r"System32\secpol.msc", "secpol.msc"),
    ("Local Users and Groups", r"System32\lusrmgr.msc", "lusrmgr.msc"),
    ("User Certificates", r"System32\certmgr.msc", "certmgr.msc|certificates|شهادات"),
    ("Windows Firewall with Advanced Security", r"System32\wf.msc", "wf.msc|firewall|جدار الحماية"),
    ("System Configuration", r"System32\msconfig.exe", "msconfig|boot|تكوين النظام"),
    ("System Information", r"System32\msinfo32.exe", "msinfo32|specs|معلومات النظام|مواصفات الجهاز"),
    ("DirectX Diagnostic Tool", r"System32\dxdiag.exe", "dxdiag|graphics|كرت الشاشة"),
    ("About Windows", r"System32\winver.exe", "winver|version|اصدار ويندوز"),
    ("Disk Cleanup", r"System32\cleanmgr.exe", "cleanmgr|تنظيف القرص"),
    ("Defragment and Optimize Drives", r"System32\dfrgui.exe", "dfrgui|defrag|الغاء التجزئة"),
    ("System Restore", r"System32\rstrui.exe", "rstrui|restore point|استعادة النظام"),
    (
        "Advanced System Settings",
        r"System32\SystemPropertiesAdvanced.exe",
        "environment variables|env|path|sysdm.cpl|متغيرات البيئة|خصائص النظام",
    ),
    ("Network Connections", r"System32\ncpa.cpl", "ncpa.cpl|adapters|اتصالات الشبكة"),
    ("Programs and Features", r"System32\appwiz.cpl", "appwiz.cpl|uninstall|ازالة البرامج"),
    ("Power Options", r"System32\powercfg.cpl", "powercfg.cpl|خيارات الطاقة"),
    ("Sound Control Panel", r"System32\mmsys.cpl", "mmsys.cpl|audio devices|اجهزة الصوت"),
    ("Internet Options", r"System32\inetcpl.cpl", "inetcpl.cpl|proxy"),
    ("Mouse Properties", r"System32\main.cpl", "main.cpl|pointer|خصائص الماوس"),
    ("Remote Desktop Connection", r"System32\mstsc.exe", "mstsc|rdp|سطح المكتب البعيد"),
    ("Snipping Tool", r"System32\SnippingTool.exe", "snippingtool|screenshot|لقطة شاشة|قص الشاشة"),
    ("Notepad", r"System32\notepad.exe", "notepad|text editor|المفكرة|مفكرة"),
    ("Calculator", r"System32\calc.exe", "calc|الة حاسبة|حاسبة"),
    ("Paint", r"System32\mspaint.exe", "mspaint|draw|الرسام|رسام"),
    ("Character Map", r"System32\charmap.exe", "charmap|symbols|خريطة الاحرف|رموز"),
    ("On-Screen Keyboard", r"System32\osk.exe", "osk|لوحة مفاتيح على الشاشة"),
    ("Magnifier", r"System32\Magnify.exe", "magnify|zoom|مكبر الشاشة"),
    ("Steps Recorder", r"System32\psr.exe", "psr|مسجل الخطوات"),
    ("Volume Mixer", r"System32\SndVol.exe", "sndvol|خالط الصوت"),
    ("Windows Memory Diagnostic", r"System32\MdSched.exe", "mdsched|ram test|فحص الذاكرة"),
    ("File Explorer", "explorer.exe", "explorer|my computer|this pc|مستكشف الملفات|جهاز الكمبيوتر"),
];

/// Name, page after `ms-settings:`, and other names separated by `|`.
const SETTINGS: &[(&str, &str, &str)] = &[
    ("Settings", "", "preferences|options|اعدادات|ضبط"),
    ("Display settings", "display", "screen|resolution|brightness|monitor|الشاشة|دقة الشاشة|سطوع"),
    ("Night light settings", "nightlight", "blue light|الاضاءة الليلية"),
    ("Sound settings", "sound", "volume|speaker|microphone|الصوت|سماعة|ميكروفون"),
    ("Notifications settings", "notifications", "focus|اشعارات"),
    ("Power & sleep settings", "powersleep", "battery|الطاقة|السكون"),
    ("Storage settings", "storagesense", "disk space|التخزين|مساحة القرص"),
    ("About this PC", "about", "device name|specs|حول الكمبيوتر|مواصفات الجهاز"),
    ("Bluetooth & devices settings", "bluetooth", "بلوتوث"),
    ("Printers & scanners", "printers", "طابعة|طابعات"),
    ("Mouse settings", "mousetouchpad", "pointer|الماوس|الفارة"),
    ("Network status", "network-status", "internet|الشبكة|الانترنت"),
    ("Wi-Fi settings", "network-wifi", "wifi|wireless|واي فاي|وايفاي"),
    ("VPN settings", "network-vpn", "في بي ان"),
    ("Proxy settings", "network-proxy", "بروكسي"),
    ("Mobile hotspot", "network-mobilehotspot", "نقطة اتصال"),
    ("Background settings", "personalization-background", "wallpaper|خلفية سطح المكتب|خلفية"),
    ("Colors settings", "colors", "dark mode|theme|الوضع الداكن|الالوان"),
    ("Lock screen settings", "lockscreen", "شاشة القفل"),
    ("Taskbar settings", "taskbar", "شريط المهام"),
    ("Fonts settings", "fonts", "خطوط"),
    (
        "Installed apps",
        "appsfeatures",
        "uninstall|remove program|apps & features|التطبيقات|حذف برنامج|ازالة البرامج",
    ),
    ("Default apps", "defaultapps", "default browser|التطبيقات الافتراضية"),
    ("Startup apps", "startupapps", "autostart|بدء التشغيل"),
    ("Your account info", "yourinfo", "user|حسابي"),
    ("Sign-in options", "signinoptions", "password|pin|كلمة المرور"),
    ("Other users", "otherusers", "family|المستخدمين"),
    ("Date & time settings", "dateandtime", "clock|timezone|التاريخ والوقت|الساعة"),
    ("Language & keyboard settings", "regionlanguage", "input|اللغة|لوحة المفاتيح"),
    ("Windows Update", "windowsupdate", "updates|تحديث ويندوز|تحديثات"),
    ("Windows Security", "windowsdefender", "antivirus|defender|virus|الحماية|مكافحة الفيروسات"),
    ("Recovery settings", "recovery", "reset this pc|استرداد|اعادة ضبط"),
    ("Troubleshoot settings", "troubleshoot", "fix problems|استكشاف الاخطاء"),
    ("Activation settings", "activation", "product key|تنشيط ويندوز|تفعيل"),
    ("Camera privacy", "privacy-webcam", "webcam|الكاميرا"),
    ("Microphone privacy", "privacy-microphone", "الميكروفون"),
];

fn words(keywords: &str) -> Vec<String> {
    keywords.split('|').map(String::from).collect()
}

/// The tools that exist on this PC, and the Settings pages.
fn built_in(windows: &Path) -> Vec<App> {
    let tools = TOOLS.iter().filter_map(|(name, file, keywords)| {
        let path = windows.join(file);
        let target = path.is_file().then(|| path.to_string_lossy().into_owned())?;
        Some(App {
            name: (*name).into(),
            program: Some(target.clone()),
            target,
            keywords: words(keywords),
            source: Source::Tool,
            ..App::default()
        })
    });
    let settings = SETTINGS.iter().map(|(name, page, keywords)| App {
        name: (*name).into(),
        target: format!("ms-settings:{page}"),
        keywords: words(keywords),
        source: Source::Setting,
        ..App::default()
    });
    tools.chain(settings).collect()
}

/// Programs in the given folders. The first of several with one name wins, as
/// it does at a command prompt.
fn commands(folders: impl Iterator<Item = PathBuf>) -> Vec<App> {
    let mut names = HashSet::new();
    let mut found = Vec::new();
    // A relative entry would depend on the current folder; never search it.
    for folder in folders.filter(|f| f.is_absolute()) {
        let Ok(files) = std::fs::read_dir(folder) else { continue };
        for path in files.flatten().map(|f| f.path()) {
            let extension = path.extension().and_then(|e| e.to_str()).unwrap_or_default();
            if !["exe", "cmd", "bat"].iter().any(|e| extension.eq_ignore_ascii_case(e)) {
                continue;
            }
            let (Some(stem), Some(target)) = (path.file_stem().and_then(|s| s.to_str()), path.to_str())
            else {
                continue;
            };
            if names.insert(stem.to_lowercase()) {
                found.push(App {
                    name: stem.into(),
                    target: target.into(),
                    program: Some(target.into()),
                    source: Source::Command,
                    ..App::default()
                });
            }
        }
    }
    found
}

/// Everything that can be started by name: the installed apps first, each
/// other program only when nothing before it starts the same thing.
pub fn complete(installed: Vec<App>, windows: &Path, path: impl Iterator<Item = PathBuf>) -> Vec<App> {
    let mut apps = installed;
    for app in &mut apps {
        // "winword" should find Word. With arguments, the program is only a
        // host for something else, such as a console opening a script.
        if app.arguments.is_empty()
            && let Some(stem) = app.program.as_deref().and_then(|p| Path::new(p).file_stem())
        {
            app.keywords.push(stem.to_string_lossy().into_owned());
        }
    }
    let same_program = |a: &App, b: &App| {
        a.arguments.is_empty()
            && a.program.as_ref().zip(b.program.as_ref()).is_some_and(|(a, b)| a.eq_ignore_ascii_case(b))
    };
    for tool in built_in(windows) {
        let twin = apps.iter_mut().find(|app| {
            app.source == Source::Installed
                && (same_program(app, &tool) || app.name.eq_ignore_ascii_case(&tool.name))
        });
        match twin {
            Some(app) => app.keywords.extend(tool.keywords),
            None => apps.push(tool),
        }
    }
    let known: HashSet<String> = apps
        .iter()
        .filter(|a| a.arguments.is_empty())
        .filter_map(|a| a.program.as_ref().map(|p| p.to_lowercase()))
        .collect();
    let commands = commands(path);
    apps.extend(commands.into_iter().filter(|c| !known.contains(&c.target.to_lowercase())));
    apps
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::filters::parse;
    use crate::index::Index;
    use std::collections::HashMap;

    /// A made-up Windows folder, so the test does not depend on this PC.
    fn index(test: &str) -> (Index, PathBuf) {
        let root = std::env::temp_dir().join(format!("apex-tools-{test}-{}", std::process::id()));
        let system = root.join("System32");
        std::fs::create_dir_all(&system).unwrap();
        for file in ["cmd.exe", "services.msc", "ipconfig.exe", "notes.txt", "mstsc.exe"] {
            std::fs::write(system.join(file), "").unwrap();
        }
        let installed = vec![
            App {
                name: "Remote Desktop".into(),
                target: "rdp-id".into(),
                program: Some(system.join("MSTSC.exe").to_string_lossy().into()),
                ..App::default()
            },
            App {
                name: "Build shell".into(),
                target: "build-id".into(),
                program: Some(system.join("cmd.exe").to_string_lossy().into()),
                arguments: "/k build.bat".into(),
                ..App::default()
            },
        ];
        let mut index = Index::default();
        index.set_apps(complete(installed, &root, [system, PathBuf::from("relative")].into_iter()));
        (index, root)
    }

    fn first(index: &Index, query: &str) -> Option<String> {
        let (filter, text) = parse(query);
        index.search(&text, &filter, 10, &HashMap::new()).first().map(|h| h.name.clone())
    }

    #[test]
    fn tools_are_found_by_file_name_and_in_arabic() {
        let (index, root) = index("names");
        for query in ["cmd", "CMD", "command", "موجه الأوامر", "الاوامر"] {
            assert_eq!(first(&index, query).as_deref(), Some("Command Prompt"), "{query}");
        }
        assert_eq!(first(&index, "services.msc").as_deref(), Some("Services"));
        assert_eq!(first(&index, "الإعدادات").as_deref(), Some("Settings"));
        assert_eq!(first(&index, "wifi").as_deref(), Some("Wi-Fi settings"));
        // Not on this made-up PC.
        assert_ne!(first(&index, "regedit").as_deref(), Some("Registry Editor"));
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn one_entry_per_program() {
        let (index, root) = index("merge");
        let (filter, text) = parse("mstsc");
        let hits = index.search(&text, &filter, 10, &HashMap::new());
        assert_eq!(hits.iter().map(|h| &*h.name).collect::<Vec<_>>(), ["Remote Desktop"]);
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn path_programs_need_their_real_beginning() {
        let (index, root) = index("path");
        assert_eq!(first(&index, "ipconf").as_deref(), Some("ipconfig"));
        assert_ne!(first(&index, "config").as_deref(), Some("ipconfig"));
        assert_ne!(first(&index, "notes").as_deref(), Some("notes"));
        std::fs::remove_dir_all(root).unwrap();
    }
}
