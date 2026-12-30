# Replacing Windows Search

apex-launch works next to Windows, not inside it. It does not inject code into
Explorer or patch system files, so Windows updates do not break it. The setup
script turns off the visible parts of the built-in search with documented
settings and can restore them.

## Install

To install without scripts, use the [installer](installer.md). The script below
can also hide the Windows search.

Try it with `-WhatIf` first to see each change without making it.

```powershell
.\scripts\setup-windows.ps1 -Install -HideSearchBox -DisableWinS
```

If scripts are blocked, start them with
`powershell -ExecutionPolicy Bypass -File .\scripts\setup-windows.ps1 -Install`.

| Option | Changes | Administrator |
| --- | --- | --- |
| `-Install` | Copies the program to `%LOCALAPPDATA%\Programs\apex-launch`, adds a Start menu shortcut, starts it with Windows | No |
| `-NoStartup` | Leaves out the start with Windows | No |
| `-HideSearchBox` | Hides the taskbar search box: `HKCU\...\CurrentVersion\Search`, `SearchboxTaskbarMode` = 0 | No |
| `-DisableWinS` | Frees Win+S: adds `S` to `HKCU\...\Explorer\Advanced`, `DisabledHotkeys` | No |
| `-DisableSearchUI` | Policy "Fully disable Search UI": `HKLM\SOFTWARE\Policies\Microsoft\Windows\Windows Search`, `DisableSearch` = 1. Windows 11 22H2 or later | Yes |
| `-DisableIndexingService` | Stops the Windows Search service (`WSearch`) | Yes |

Sign out and in again for the search changes to appear.

Think twice about `-DisableIndexingService`: search inside Explorer becomes
slow and Outlook search may stop working. apex-launch does not need it off.

When you elevate with a *different* administrator account, the per-user
options apply to that account. Run the per-user options as yourself and the
other two separately.

### By hand

- Windows 11: Settings > Personalization > Taskbar > Search > Hide.
- Windows 10: right-click the taskbar > Search > Hidden.
- Start with Windows: right-click the apex-launch tray icon.

### Many computers

Copy `apex-launch.exe` with your deployment tool, then set the same registry
values with Group Policy Preferences or MDM. Start it at sign-in with
`apex-launch.exe --hidden`.

## What stays

Pressing the Windows key and typing still opens the search of the Start menu.
No supported setting redirects that to another program. `-DisableSearchUI`
turns it off where the policy is supported.

## The taskbar button

apex-launch shows a golden peak on the taskbar, a natural replacement for the
hidden search box. Click it to open the launcher, and again to close it. To
keep its place, right-click it and choose "Pin to taskbar". "Close window"
there quits apex-launch. To remove the button, right-click the tray icon and
clear "Search button on the taskbar".

## The hotkey

The default is Alt+Space, which otherwise opens the window menu of the active
program. Change it in `config.toml`:

```toml
hotkey = "Ctrl+Shift+Space"
```

If another program already owns the hotkey (PowerToys Run also uses
Alt+Space), a notification says so. The tray icon keeps working.

## Uninstall

```powershell
.\scripts\setup-windows.ps1 -Uninstall               # keeps your data
.\scripts\setup-windows.ps1 -Uninstall -RemoveData   # deletes it too
```

This stops the program, removes it with its shortcut and startup entry, and
restores every Windows setting to its value before installation. Run it as
administrator if you used one of the administrator options.
