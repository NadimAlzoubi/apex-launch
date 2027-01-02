# RustyDash

<a href="README.ar.md"><img src="docs/button-arabic.svg" alt="اقرأ بالعربية" height="36"></a>

An offline launcher, instant file search and toolbox for Windows, in one `.exe`:
PDF tools, bulk renaming, files, scans and text between phone and PC, and the
drives, files, films and screen of this PC on the phone.
Press **Alt+Space** or click the golden peak on the taskbar, type, press **Enter**.

It needs no internet: no telemetry, no web results, no WebView2, no runtime to
install, and it looks for a newer version only when you press the button for that.
Only the network tools you start (`ping`, `scan`, `smb`, `ssh`, `get`), the phone
page while it is open or a phone is trusted, and network folders you search contact
other computers. It is written in Rust with a native UI
(egui) in English or Arabic, light or dark, and bundles its fonts.

![Searching for cmd finds Command Prompt and a file, with a preview of the file beside the results](docs/screenshot.png)

<p dir="rtl" align="right">مشغّل برامج وبحث فوري عن الملفات في Windows، يعمل دون إنترنت، وواجهته بالعربية أو الإنجليزية. يدعم البحث بالأسماء العربية، والكتابة من اليمين إلى اليسار، وتصحيح النص المكتوب بلغة لوحة المفاتيح الخطأ. وفيه أدوات PDF كاملة، وإعادة تسمية جماعية، وتبادل الملفات والنصوص مع الهاتف برمز QR، واستخدام الهاتف ماسحًا ضوئيًا، وعرض شاشة الكمبيوتر على الهاتف والتحكم بها.</p>

**[Download the installer](https://github.com/NadimAlzoubi/rustydash/releases/latest)**
for Windows 10 or 11 (64-bit), or see the [website](https://nadim.pro/rustydash). It is not code-signed, so Windows may warn before
it starts: choose *More info*, then *Run anyway*.

Up to version 0.8.0 this program was called **apex-launch**. The RustyDash installer
replaces it and keeps your settings, history and unfinished downloads.

## Using it

| Type | To get |
| --- | --- |
| `report 2026` | Apps, folders, files and commands, fuzzy matched |
| `cmd`, `services.msc`, `wifi`, `بلوتوث` | Windows tools and Settings pages, by file name, English or Arabic name |
| `ipconfig /all`, `"C:\a b\setup.exe" /quiet` | Anything the Windows "Run" dialog accepts: programs on `PATH` or registered with Windows, with arguments. Console programs run in a prompt that stays open |
| `ncpa.cpl`, `shell:startup`, `ms-settings:display` | Control Panel pages, consoles, special folders and Settings pages |
| `port 8080`, `pw 24`, `disk D:\` | A [tool](#tools). `?` lists all of them |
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
| `;sig=Best regards,\nSam` | Save a snippet (`\n` is a new line). `{{date}}`, `{{time}}` and `{{clipboard}}` are filled in when you use it |

| Key | Action |
| --- | --- |
| `Up` `Down`, `Ctrl+1`..`9` | Select, or run a result directly |
| `Enter` | Open, or paste a clip or snippet into the previous window |
| `Ctrl+Shift+Enter` | Run a program as administrator |
| `Ctrl+K`, or right-click | All options: open with, copy the file, PowerShell in its folder, close a window, … |
| `Ctrl+Enter` | Open the containing folder |
| `Shift+Enter` | Copy a clip or snippet without pasting |
| `Ctrl+C` | Copy the path, result or clip |
| `Tab` | Options of a tool result; otherwise the next category (`Shift+Tab`: previous) |
| `Ctrl+P` / `Ctrl+S` / `Shift+Del` | Pin a clip / save it as a snippet / remove it from the list |
| `Ctrl+H`, or the clock | Earlier searches |
| `Ctrl+E` | Show or hide the preview |
| `Ctrl+T`, or the pin | Keep the window open and on top until you press it again |
| `Ctrl+,`, or the gear | Settings |
| `Ctrl+O`, `Ctrl+V` | On the pages for files and phones: add files, or paste copied ones |
| `Esc`, or click elsewhere | Close. The pages for files and phones stay when you click elsewhere, so that you can drag files in |

Drag the title bar to move the window and its edges to resize it; it opens there
again next time. Closing or minimizing only hides it: the text, category, results
and selection are still there when you open it. `Ctrl+A` and typing starts over.
A tool that was still working when the window closed starts again. To end the
program, use *Quit* in the menu of the tray icon.

### Preview

When the window is wide enough, the selected file is shown beside the results:
pictures and videos as a thumbnail, the beginning of text, code, Office and PDF
files, and what a folder contains. Clips and snippets are shown in full. The
mouse wheel scrolls it. Files that OneDrive keeps online only are not downloaded
for it.

### Searching one folder

`Ctrl+F` opens the **In folder** tab, which searches a folder you choose, also one
that is not indexed, such as a USB drive or a network share (`\\server\share`).
Results appear while the folder is still being read; after that every letter is
answered from memory. *Search in this folder* under `Ctrl+K` does the same for a
folder in the results.

| Filter | Choices |
| --- | --- |
| Look for | Files and folders, files only, folders only |
| Subfolders | On, or only the folder itself |
| Inside files | Finds text in the files: text and code in UTF-8, UTF-16 or Windows-1256, Word, Excel, PowerPoint, OpenDocument and PDF |
| Type | `pdf:` `doc:` `code:` `img:` `audio:` `video:` `zip:`, or `ext:xlsx,csv` |
| Size | `size:>10mb`, `size:<100kb`, `size:1mb-5mb` |
| Date | `date:today`, `date:week`, `date:30d`, `date:2026`, `date:>2026-06` |
| Sort | Best match, newest, largest, name |

`*.log` and `"exact text"` work too. Inside the tab, `Ctrl+F` lists the filters,
`Ctrl+L` changes the folder and `F5` reads it again.

#### Saved indexes

With *Subfolders* on, **Create an index for this path** beside the path keeps what was
read, with sizes and dates, on your PC. Later searches there, and in any folder below,
are answered at once instead of reading everything again. You can have as many as you
like, and creating one goes on while the window is hidden.

An index that you use is renewed in the background when it has become old: after a few
minutes for a folder that is read quickly, after a day at most for a slow one. `F5` does
it at once. If the drive or server is away, the old index goes on answering.

Click the button again, or press `Ctrl+F`, to update or delete an index or to see all of
them with their sizes. Deleting one never touches the folder itself.

### PDF tools

Type `pdf` for all of them, or `pdf merge`, `pdf sign` and so on. `Ctrl+K` on a
PDF file in the results has them too. Drag files onto the page, paste them, or
choose them.

| | |
| --- | --- |
| Whole files | Merge, split, compress, repair |
| Pages | Organize by their pictures (move, turn, remove), extract, remove, rotate, crop, number |
| Convert | PDF to JPG or PNG, pictures to PDF, PDF to Word or text |
| Sign and protect | Signature or stamp, watermark (also Arabic), add or remove a password |

Everything happens on your PC. The result is always a new file next to the
original, which is never changed. Passwords use AES-256. A signature is a picture
on the page, not a digital certificate; a photo of it on white paper is enough.

### Renaming many files

`rename`, or `Ctrl+K` on a file or folder. The pattern can contain `{name}`, `{n}`,
`{date}` and `{folder}`; words can be replaced as well. Old and new names are
shown side by side before anything happens, no file is ever overwritten, and
`rename` offers to undo the last batch, also after a restart.

### Phone

`phone` shows a QR code. Scan it with the camera of a phone on the same Wi-Fi,
and a page opens there, without an app:

- **Files** in both directions. What the phone sends arrives in
  `Downloads\RustyDash`.
- **Scan**: photograph pages; each is straightened and cleaned, and all of them
  arrive as one PDF.
- **Text** in both directions, such as a link or a number.
- **Search** the indexed files of this PC, and tap one to copy it. Films, music
  and pictures open in the page, and you can jump to any point of a film. What
  plays depends on the phone: MP4 nearly always, MKV sometimes, AVI and WMV
  rarely. Off until you switch on *Find files of this PC from the phone*.
- **All drives and folders**, and everything you do with files: see
  [Files of this PC on the phone](#files-of-this-pc-on-the-phone).
- **Downloads**: paste the address of a file, and this PC downloads it. Follow,
  pause and continue it from the phone.

The address in the code contains a random secret, works only while that page is
open in RustyDash, and ends after 15 minutes without a phone. The code follows when
this PC changes networks.

**The code alone does not let anybody in.** A phone that is not trusted also needs the
password that you set on the same page. Without a password, RustyDash asks on the PC
and shows a number; press *Allow* if the phone shows the same one. After five wrong
passwords or refusals, the code is closed.

The connection is **encrypted** (TLS 1.2, done by Windows). The browser shows a warning
first, because no company vouches for a PC at home: choose *Advanced*, then *Proceed*.
Some browsers ask again after a while. Do this only for your own PC in a network that
you trust: the warning is also what you would see if somebody in the network pretended
to be your PC.

As long as no phone is connected, RustyDash looks for the reason and shows it on
the page together with what helps, until it is solved:

- The Windows firewall does not let phones in, blocks RustyDash, or blocks everything.
- No other device answers. Many guest and public networks keep their devices
  apart: connect the PC with a cable, use the hotspot of the phone, or turn off
  *AP isolation* in the router.
- The code leads to the adapter of a VPN or a virtual machine, or a VPN blocks the
  local network.
- Possible reasons: a VPN that is on, and weak Wi-Fi.

It looks at this PC at once, and asks the addresses nearby whether anybody is there
after 20 seconds without a phone, or when you choose *The page does not open?*.
Nothing is sent to the internet. What is wrong on the phone itself it cannot see.

### Files of this PC on the phone

Two switches on the `phone` page, both off at first, turn the tab *Files* on the
phone into a file manager for this PC:

| Switch | What the phone can do |
| --- | --- |
| *Show all drives and folders on the phone* | Open every drive and folder that you can open, and copy files from there |
| *Change files from the phone* | Also [edit files](#editing-files-on-the-phone), copy, move, rename, delete, add folders, upload into any folder, and open files on the PC |

- **Start**: drives with their free space, your folders, folders you pinned, and
  the newest pictures and films, large files and the last 7 days.
- **Filters**: type, size, date and hidden files. Sort by name, date, size or type.
- **Search** in the folder, its subfolders, or inside its files. Saved indexes
  are used here too.
- **Look at it**: a list, or a grid with small pictures. Pictures with a swipe to
  the next one, PDF pages, text, music, and films with speed, 10-second jumps,
  subtitles from a `.srt` or `.vtt` file beside the film, and the place where you
  stopped.
- **Several at once**: press and hold, tap the others, then download them as one
  ZIP file, copy, move or delete them. Long work shows its progress and can be
  stopped.

Deleting moves files to the Recycle Bin. Where there is none, such as on a USB or
network drive, the phone cannot delete. Nothing is overwritten. Windows, installed
programs, whole drives and your own main folders, such as Documents, cannot be
changed.

Some things are closed to every phone, whatever you switch on:

- **Places from which something starts by itself**: nothing can be put into
  `AppData` with its *Startup* folder, `ProgramData`, the PowerShell folders in
  Documents, or settings such as `.ssh` and `.gitconfig`.
- **Passwords and keys**: the data of RustyDash, browser profiles, `.ssh` and
  similar folders cannot be opened, copied or downloaded, and stay out of ZIP files.
- **Starting programs**: only pictures, music, films, documents, text and archives
  open on the PC. Office files with macros and anything unknown do not.

Every phone that was let in, or is trusted, can do all of this. Turn the switches off
when you do not need them.

### Editing files on the phone

With *Change files from the phone* switched on, a file opens in an editor made for
its kind. Without it, the same files can be read.

| File | On the phone |
| --- | --- |
| Text and code | Colours, line numbers, find and replace, undo. The encoding and the line ends stay as they were. Markdown also as a page. Up to 4 MB |
| Word (`.docx`) | The document with its formatting, tables and pictures. Change text, bold, lists, alignment and more |
| Excel (`.xlsx`) | All sheets with their formats. Change cells and formulas; what depends on them is calculated again |
| PowerPoint (`.pptx`) | The slides as they look. Change the text in shapes and tables |
| SQLite (`.db`, `.sqlite`) | The [database page](#sqlite-databases), for the phone |

- The previous version goes to the Recycle Bin with the first change. If the file
  was changed on the PC in the meantime, you are asked before anything is saved.
- Only what you changed is written into an Office file. Everything else in it stays
  as it was, also what the phone does not show.
- Not possible on the phone: headers, footers, comments and text boxes in Word;
  inserting rows or columns between others, and charts, in Excel; adding or removing
  slides in PowerPoint. Formulas it does not know are calculated by Excel when the
  file is opened there.
- Old Office files (`.doc`, `.xls`, `.ppt`) cannot be edited.

### Trusted phones

Switch on *Trusted phones in “your Wi-Fi”* on the same page, scan the code once,
and tap *Trust this phone*. RustyDash then asks on the PC and shows a number; press
*Allow* if your phone shows the same one. Without that, nobody becomes trusted, even
with the code. Then add the page to the home screen of the phone:
its icon opens the page from then on, without a code, whenever this PC is on and
RustyDash runs in the background.

- It works only in networks where you switched it on, at TCP port 47815.
- Every phone has a secret of its own, 32 random characters in the address behind
  the icon. The list on the page shows when each was last used, and the cross
  next to it ends its access at once.
- Whoever has that address gets in without a password, so trust only phones that
  have a screen lock, and switch it on only at home or in another network you trust.
- Phones that were trusted before the connection was encrypted have to be trusted
  again.
- The icon uses the name of this PC if the phone understands it, and its address
  otherwise. If the router then gives this PC another address, scan again.
- A trusted phone sees the screen of this PC only while you allow that here.

### This PC on the phone

Switch on *See and control this PC from the phone* on the `phone` page, and the page
on the phone gets a tab *Screen*. It shows this PC live: the whole screen, or one
window chosen from a list. The switch stays on until you turn it off. The phone can
then control the PC:

| On the phone | On the PC |
| --- | --- |
| Tap, tap twice | Click, double click |
| Hold, then let go | Right click |
| Hold, then move | Drag |
| One finger | Scroll |
| Two fingers | Enlarge and move the picture, only on the phone |

*Mouse* turns the picture into a trackpad with a pointer. There is also the
phone's keyboard in any language, a panel of keys (`Ctrl`, `Alt`, `Win`,
arrows, `F1` to `F12`, volume and playback), a way to copy the selection to the
phone, and buttons that minimise, resize and close windows.

- The phone needs the password or your *Allow*, as above. A phone that is connected
  stays connected when you leave the page in RustyDash, until it is away for 15
  minutes. Turning the switch off ends it at once. One phone at a time.
- Windows of programs that run as administrator can be seen but not controlled.
  The administrator prompt and the lock screen are not shown.
- A minimised window has no picture until it is opened again. Protected films
  are black. There is no sound, and it is not made for games.
- The PC does not go to sleep while the phone shows it.

### SQLite databases

`sqlite D:\shop.db` opens a database on its own page. Type a part of its name to
search for it, or nothing to choose the file.

- Tables and views with their rows. Search in them, and sort by a column.
- Change a value, add a row, or delete one. Columns that are required are marked.
- Run SQL statements. Several together either all work or change nothing.
- Save a table as CSV, JSON or SQL, or the whole database as SQL. Values such as
  pictures can be saved as files.
- The database as it was goes to the Recycle Bin before the first change. On a drive
  without one, the message after saving says that there is no copy.

### Tools

Type the name, then what it should work on. Anything that ends a program,
deletes, or changes the system asks first, with "Cancel" selected. Windows
shows its administrator prompt only for changes that need it.

| Type | To get | Feature flag |
| --- | --- | --- |
| `pdf` | [PDF tools](#pdf-tools) | `tool-pdf` |
| `get https://…` (`download`) | [Download a file](#downloads) over several connections | `tool-download` |
| `rename` | [Rename many files](#renaming-many-files) | |
| `phone` (`send`, `receive`, `remote`) | [Exchange with a phone](#phone), [edit files](#editing-files-on-the-phone) there, and [control this PC](#this-pc-on-the-phone) | `tool-phone` |
| `sqlite D:\shop.db` (`db`) | [Look into a database](#sqlite-databases), change and export it | |
| `port 8080` | The program using a port. `Enter` copies its PID, `Tab` offers to end it | |
| `diag chrome`, `diag 1234` | One running program on one page: its folder, rights, services, ports, what started it and what it started. `Tab` ends it, alone or with what it started. Also under `Tab` in `port`, `lock`, `net` and `svc` | |
| `ip` | Addresses, adapters, gateway, DNS. `Enter` copies | |
| `speed` | Download and upload now, with a graph, on every connection, with or without internet. Also in small at the top of the window; click it, or turn it off in the settings | `tool-net-live` |
| `net` (`netstat`) | Live upload and download, busiest programs. Per-program numbers are estimates | `tool-net-live` |
| `ping host`, `ssh alias` | Latency here in the bar; SSH in a terminal | |
| `arp`, `scan` | Known devices, or a search of the local network: IP, MAC, vendor, conflicts | `tool-scan` |
| `smb \\server\share` | Test, open or disconnect a share | `tool-smb` |
| `lock D:\file.xlsx` | Which program keeps a file or folder open | `tool-lock` |
| `svc spooler` | Start, stop or restart a service | |
| `startup` | What starts with Windows. Turn entries off or show them | |
| `spool` | Clear a stuck print queue | |
| `print report.pdf` | Send a file to a printer | |
| `shutdown 30m`, `sleep 1h`, `cancel` | Scheduled power actions | |
| `pw 24` | Random passwords (20 characters by default), kept out of clipboard histories | |
| `note text` | Save a note with the time | |
| `qr text` | A QR code to scan or copy | `tool-qr` |
| `img2pdf D:\Scans` | Merge images into one PDF | `tool-img2pdf` |
| `disk D:\` | Free space and largest folders | `tool-disk` |
| `dupes D:\Photos` | Duplicate files, compared by size and then SHA-256 | `tool-dupes` |
| `empty D:\Projects` | Find and delete empty folders | |
| `clean temp` | Remove temp files and caches; shows the size first | |
| `bench E:` | Read and write speed of a drive | `tool-bench` |
| `env`, `pathcheck` | Environment variables; duplicate and broken `PATH` entries | |
| `hosts` | Show or edit the hosts file, with a backup before each edit | |
| `com`, `usb` | Serial ports and USB devices | `tool-devices` |
| `?` (`hotkey`, `cheet`) | All of this inside the app | |

A tool is created when you type its name and stopped when the window closes;
its last result stays in the list. Nothing measures while the window is hidden. Only a PDF
or renaming job, a download, and the phone page, continue while the window is hidden.

### Downloads

`get https://example.com/file.zip` downloads into the Downloads folder. `get`
alone opens the list, where `Ctrl+V` adds a copied address. A SHA-256 after the
address is compared with the finished file.

- **Several connections**: it starts with 6 and adds more, up to 32, as long as
  that makes the download clearly faster. If it does not, or if the server refuses,
  it goes back. The settings also offer a fixed 6, 16 or 32. All downloads
  together have 32 connections, shared fairly.
  A connection that has finished takes over half of the longest rest of another
  one, or all of it when that one has stalled.
- **Continuing**: every 2 seconds it is recorded what is safely on the disk.
  After a pause, a lost connection or a restart, the download goes on from there,
  if the size and the `ETag` or date on the server are still the same. Otherwise
  it starts again. After a restart, downloads wait in the list until you continue them.
- **Polite**: it waits longer after each failure, for as long as the server asks,
  and with fewer connections if the server refuses some.
- **Safe**: the file is called `.part` until it is complete, never replaces
  another one, and is marked as coming from the internet, so that Windows checks
  programs before they start.

Servers without ranges send the file over one connection, which cannot be
continued. Pages that need a login in the browser do not work. The code is in
[`download`](crates/core-engine/src/download/mod.rs), one file for each layer.

### Settings

The settings page (`Ctrl+,`, or the menu of the tray icon) covers the language,
theme, colors, shortcut, start with Windows, taskbar button, preview, connections for
downloads, what phones may do, histories and the indexed folders. Changes apply at once. Language and theme follow Windows
until you choose one.

Everything is kept in `%APPDATA%\RustyDash\config.toml`, which has comments and
a few more options. The settings page leaves your comments in place. After editing
the file yourself, apply it with `> Reload configuration`. For example:

```toml
hotkey = "Ctrl+Space"
startup = true
max_results = 40
language = "ar"

[appearance]
theme = "light"
accent = "#7C8CFF"
reduced_motion = "system"

[index]
roots = ['C:\Users\me', 'D:\Projects']

[clipboard]
enabled = false

[currency]
base = "USD"
as_of = "2026-12-01"
rates = { EUR = 0.9, SAR = 3.75 }

[tools]
notes_file = 'D:\Support\notes.txt'
```

## Building

You need Rust 1.95 or later and the Visual Studio Build Tools (C++ workload).

```powershell
.\scripts\build-release.ps1            # test, lint, build dist\rustydash.exe
.\scripts\setup-windows.ps1 -Install   # install for the current user
.\scripts\build-installer.ps1          # or: an installer to share, dist\rustydash-<version>-setup.exe
```

For a smaller program, choose the optional tools (the feature flags above):

```powershell
.\scripts\build-release.ps1 -Features tool-qr,tool-lock   # only these two
.\scripts\build-release.ps1 -Features ''                  # none
cargo build --release -p app-ui --no-default-features --features tool-qr
```

- [Building without internet access](docs/offline-build.md)
- [The installer](docs/installer.md)
- [Signing and internal certificates](docs/signing.md)
- [Replacing Windows Search](docs/windows-search-replacement.md)

## Layout

| Path | Contents |
| --- | --- |
| `crates/core-engine` | Index, ranking, routing, math, storage, configuration, tools (`toolbox`), PDF and renaming (`desk`), phone server (`phone`), screen and control (`remote`), open windows (`windows`). No UI code |
| `crates/app-ui` | Window, tray, hotkey, clipboard, Windows integration |
| `scripts` | Build, vendoring, signing, installation |
| `installer` | Inno Setup script |
| `website` | The website, one file. Its download link and checksum name a release, so update them with each one |

To add a conversion, implement `core_engine::convert::Converter` and register
it in `Registry::with_defaults`. To add a tool, write a function that takes an
`Ask` and returns an `Output`, and list it in `toolbox::SPECS`.

## How the index stays current

On NTFS drives the change journal (USN) is read once per second (every five
seconds while the window is closed, and at once when it opens), so changes
made while the app was closed are found at the next start without a rescan.
Standard users can do this too: Windows hides the file names from them, so the
app re-lists the affected folder instead. On other drives, or if the journal is
unavailable, it watches folders and rescans at every start.

By default your user folder and every other fixed drive are indexed, without
hidden files. Set `roots` to change that.

### Updates

*Check for updates*, at the bottom of the settings page, asks GitHub for the
newest version. *Update now* downloads its installer, compares it with the SHA-256
that GitHub publishes for it, and installs it without questions: the window closes for a
moment and opens again. Settings stay as they are, and unfinished downloads wait
in the list. Nothing is asked or downloaded unless you press the button. A copy
that was not installed with the installer only offers the page with the new one.

## Privacy

Clipboard history, snippets and searches are stored **encrypted** in
`%LOCALAPPDATA%\RustyDash\rustydash.db`, and so are the addresses of unfinished
downloads. The key is protected by your Windows account: other users, and whoever has
a copy of the disk, cannot read them. Programs that run under your own account
could. Notes, the list of files you opened and the indexes are not encrypted. Text
that password managers mark as private is not recorded, but not every program
marks its secrets. Turn the history off with `enabled = false` under
`[clipboard]`.

Searches that led to something are kept in the same place, the last 50. Passwords, download addresses,
notes and QR texts typed for the tools are not among them. Names of trusted
phones, and hashes of their secrets and of the password for other phones, are in `phones.toml` in the same folder. `> Clear search history`
deletes them, and `search_history = false` stops recording.

Indexes of folders that you saved hold names, sizes and dates, not contents. They are in
`folder-indexes` in the same folder until you delete them.

## Known limits

- The window needs OpenGL 2.0 or later. Some virtual machines and remote
  sessions without a graphics driver do not have it; the app says so at start.
- Store apps and Settings pages cannot run as administrator; Windows does not
  offer it.
- The taskbar button is a window that stays minimized, so it appears in Alt+Tab.
- Windows does not let programs pin themselves to the taskbar. The installer shows
  how to do it.
- A scheduled `sleep` needs RustyDash to keep running. A scheduled `shutdown`
  does not: Windows itself carries it out.
- Searching inside files does not cover scanned pages, encrypted PDF files, old
  Office formats (`.doc`, `.xls`), or files that OneDrive keeps online only.
- PDF to Word takes over the text, not the layout or pictures, and scanned pages
  have no text to take. Word and Excel files cannot be turned into PDF.
- The Arabic interface keeps the names of apps, Windows tools and typed commands
  as they are.
- `scan` only finds devices on your own network segment.
- Screen readers cannot read the results yet.

## License

[MIT](LICENSE). Fonts: IBM Plex, under the [SIL Open Font License](crates/app-ui/assets/fonts/OFL-IBM-Plex.txt).
