# The installer

`dist\rustydash-<version>-setup.exe` is one offline file, in English and
Arabic. It installs for the current user, so it needs no administrator rights.

## Build

Install [Inno Setup](https://jrsoftware.org) 6.5 or later, or pass its
`ISCC.exe` with `-Compiler` (or the `ISCC` environment variable). Then:

```powershell
.\scripts\build-release.ps1 -Offline
.\scripts\sign-release.ps1 -Internal              # or a CA certificate
.\scripts\build-installer.ps1
.\scripts\sign-release.ps1 -Internal -Installer
```

The order matters: the installer contains the program, so sign that first.
Leave out both signing steps for an unsigned build; Windows then warns about an
unknown publisher.

## What it offers

| Option | Task name | Default |
| --- | --- | --- |
| Start with Windows | `startup` | On |
| Start menu shortcut | `startmenu` | On |
| Desktop shortcut | `desktop` | Off |
| Add to your `PATH` | `path` | Off |
| Show how to pin to the taskbar | `pin` | On |

On a first installation it also asks for the shortcut key and whether to keep a
clipboard history. If the installer runs in Arabic, so does the program;
otherwise it follows the language of Windows. An existing `config.toml` keeps these choices; only the
startup setting follows the installer.

## Replacing apex-launch

Up to version 0.8.0 the program was called apex-launch. The installer finds it by
its uninstall entry, repeats the choices made for it, and removes it once the new
program is in place. RustyDash moves the settings and data folders to its own
name when it first starts. A taskbar pin of the old program has to be made again,
and phones have to be let through the firewall again.

## Pinning to the taskbar

Windows 10 and 11 reserve pinning for the user: there is no supported way for an
installer to do it, and the workarounds break with updates. So the installer
starts RustyDash, whose golden peak then shows on the taskbar, and explains:
right-click it and choose "Pin to taskbar".

Organizations can pin it for everyone with a taskbar layout policy
(`LayoutModification.xml`, or the *Start layout* policy), pointing at the Start
menu shortcut.

## Without questions

```powershell
rustydash-0.10.1-setup.exe /VERYSILENT /TASKS="startup,startmenu,path" /HOTKEY="Ctrl+Space" /CLIPBOARD=off
```

`/NOSTART` does not start the program afterwards. `/HOTKEY` accepts
`Alt+Space`, `Ctrl+Space`, `Ctrl+Shift+Space` and `Win+Shift+Space`. Run it as
the user it is for.

The update button of the program uses `/VERYSILENT /SUPPRESSMSGBOXES /NORESTART /UPDATE`.
With `/UPDATE`, "Start with Windows" stays as it is set in the program, and the
window opens again at the end, also when nothing was installed.

## Uninstall

From Settings > Apps, or with `unins000.exe /VERYSILENT` in the program
folder. It removes the program, shortcuts, startup entry and `PATH` entry. It
asks before deleting settings, clipboard history, snippets and notes; a silent
uninstall keeps them.

If you hid the Windows search with `scripts\setup-windows.ps1`, undo that first
with `-Uninstall`: only that script knows the original settings.
