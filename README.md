# apex-launch

An offline launcher and instant file search for Windows, in one `.exe`.
Press **Alt+Space** or click the magnifier on the taskbar, type, press **Enter**.

It makes no network connections: no telemetry, no web results, no updates, no
WebView2, no runtime to install. It is written in Rust with a native UI
(egui), and bundles its fonts, including Arabic.

![Searching for cmd finds Command Prompt, with an option to run it as administrator](docs/screenshot.png)

<p dir="rtl" align="right">مشغّل برامج وبحث فوري عن الملفات في Windows، يعمل دون إنترنت ويدعم العربية: البحث بالأسماء العربية، والكتابة من اليمين إلى اليسار، وتصحيح النص المكتوب بلغة لوحة المفاتيح الخطأ.</p>

## Using it

| Type | To get |
| --- | --- |
| `report 2026` | Apps, folders, files and commands, fuzzy matched |
| `cmd`, `services.msc`, `wifi`, `بلوتوث` | Windows tools and Settings pages, by file name, English or Arabic name |
| `ipconfig` | Any program on `PATH`. Console programs run in a prompt that stays open |
| `projects report` | Words may also name the folder a file is in |
| `ؤةي` | `cmd`: when nothing is found, the other keyboard layout is tried (Arabic/English) |
| `D:\`, `~\Desktop`, `%APPDATA%\` | Browse a folder. `Tab` continues into the selected one |
| the title of an open window | Switch to it |
| `pdf:invoice`, `code:router`, `dir:photos` | One kind of file. Also `doc:` `img:` `audio:` `video:` `zip:` `app:` |
| `ext:xlsx,csv budget` | Specific extensions |
| `(1200 + 15%) / 4` | A calculation. Start with `=` to force one |
| `10 km to mi`, `100 usd to eur` | A conversion. Currency needs rates in the configuration |
| `> lock`, `> restart` | A command from a fixed list. Risky ones ask first |
| `cb:` or `cb:token` | Clipboard history |
| `;sig` | A snippet |
| `;sig=Best regards,\nSam` | Save a snippet (`\n` is a new line) |

| Key | Action |
| --- | --- |
| `Up` `Down`, `Ctrl+1`..`9` | Select, or run a result directly |
| `Enter` | Open, or paste a clip or snippet into the previous window |
| `Ctrl+Shift+Enter` | Run a program as administrator |
| `Ctrl+K`, or right-click | All options: open with, copy the file, PowerShell in its folder, close a window, … |
| `Ctrl+Enter` | Open the containing folder |
| `Shift+Enter` | Copy a clip or snippet without pasting |
| `Ctrl+C` | Copy the path, result or clip |
| `Tab` / `Shift+Tab` | Switch category |
| `Ctrl+P` / `Ctrl+S` / `Shift+Del` | Pin a clip / save it as a snippet / remove it from the list |
| `Esc`, or click elsewhere | Close |

The taskbar button can be turned off from the menu of the tray icon, or with
`taskbar_button = false`.

Settings are in `%APPDATA%\apex-launch\config.toml`, created with comments on
first start. Apply changes with `> Reload configuration`.

## Building

You need Rust 1.95 or later and the Visual Studio Build Tools (C++ workload).

```powershell
.\scripts\build-release.ps1            # test, lint, build dist\apex-launch.exe
.\scripts\setup-windows.ps1 -Install   # install for the current user
```

- [Building without internet access](docs/offline-build.md)
- [Signing and internal certificates](docs/signing.md)
- [Replacing Windows Search](docs/windows-search-replacement.md)

## Layout

| Path | Contents |
| --- | --- |
| `crates/core-engine` | Index, ranking, routing, math, storage, configuration. No UI code |
| `crates/app-ui` | Window, tray, hotkey, clipboard, Windows integration |
| `scripts` | Build, vendoring, signing, installation |

To add a conversion, implement `core_engine::convert::Converter` and register
it in `Registry::with_defaults`.

## How the index stays current

On NTFS drives the change journal (USN) is read once per second, so changes
made while the app was closed are found at the next start without a rescan.
Standard users can do this too: Windows hides the file names from them, so the
app re-lists the affected folder instead. On other drives, or if the journal is
unavailable, it watches folders and rescans at every start.

By default your user folder and every other fixed drive are indexed, without
hidden files. Set `roots` to change that.

## Privacy

Clipboard history is stored **unencrypted** in
`%LOCALAPPDATA%\apex-launch\apex.db`, readable by your Windows account. Text
that password managers mark as private is not recorded, but not every program
marks its secrets. Turn the history off with `enabled = false` under
`[clipboard]`.

## Known limits

- The window needs OpenGL 2.0 or later. Some virtual machines and remote
  sessions without a graphics driver do not have it; the app says so at start.
- The glass look is drawn by the app. It does not blur the windows behind it.
- Store apps and Settings pages cannot run as administrator; Windows does not
  offer it.
- The taskbar button is a window that stays minimized, so it appears in Alt+Tab.
- Screen readers cannot read the results yet.

## License

[MIT](LICENSE). Fonts: IBM Plex, under the [SIL Open Font License](crates/app-ui/assets/fonts/OFL-IBM-Plex.txt).
