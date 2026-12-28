# Building without internet access

Prepare everything once on a connected Windows PC, carry it over, and build.

## 1. On the connected PC

**Crates.** Install Rust, open the project folder and run:

```powershell
.\scripts\vendor-deps.ps1
```

This fills `vendor\` with the source of every dependency at the versions in
`Cargo.lock` and writes `.cargo\vendor.toml`, which points Cargo there. Cargo
checks each file against the checksums in `Cargo.lock`.

**Rust.** Download the standalone installer (`.msi`) for
`x86_64-pc-windows-msvc` from
<https://forge.rust-lang.org/infra/other-installation-methods.html>. It
includes Cargo and Clippy and needs no network. For reproducible builds use
the version named in `dist\BUILD-INFO.txt`.

**Visual Studio Build Tools.** They provide the linker, the C compiler (for
SQLite) and the Windows SDK. Download `vs_BuildTools.exe` and create an
offline copy:

```powershell
.\vs_BuildTools.exe --layout D:\vs-offline --lang en-US `
    --add Microsoft.VisualStudio.Workload.VCTools --includeRecommended
```

**Inno Setup**, only for the installer: download it from
<https://jrsoftware.org>. It needs no network either.

Carry over the project folder with `vendor\` and `.cargo\`, the `.msi`, and
`D:\vs-offline`.

## 2. On the offline PC

```powershell
D:\vs-offline\vs_BuildTools.exe --noWeb --add Microsoft.VisualStudio.Workload.VCTools --includeRecommended
# install the Rust .msi, open a new PowerShell window, then:
.\scripts\build-release.ps1 -Offline
```

`-Offline` passes `--locked --offline` to Cargo, so the build stops rather than
use the network or change a version.

The script also checks that slim builds compile. `-Features` chooses the optional
tools (see the README).

`dist\` then holds `apex-launch.exe`, `BUILD-INFO.txt` and `SHA256SUMS.txt`.
The `.exe` needs nothing else on the target PC, including the Visual C++
runtime. Icon, version details and manifest are embedded by
`crates\app-ui\build.rs` without `rc.exe`.

## Reproducible builds

The release profile uses one codegen unit, fat LTO and `/Brepro`, and replaces
local folder names in the binary. The same compiler, linker, C compiler and
`Cargo.lock` give the same code, data and resources. The file hash can still
differ: the linker stores a build ID (20 bytes in the PE and debug headers)
that varied between two otherwise identical builds in testing. Compare the
sections, not only the hash. Different Visual Studio versions give different
files.

## Without installing Visual Studio

LLVM can stand in for the Microsoft compiler and linker, with the Microsoft
libraries from [xwin](https://github.com/Jake-Shadle/xwin) (you accept
Microsoft's license terms by using it). Set, in the shell that builds:

```
CARGO_TARGET_X86_64_PC_WINDOWS_MSVC_LINKER = rust-lld
CC_x86_64_pc_windows_msvc                  = clang-cl
AR_x86_64_pc_windows_msvc                  = llvm-lib
LIB     = <xwin>\crt\lib\x86_64;<xwin>\sdk\lib\um\x86_64;<xwin>\sdk\lib\ucrt\x86_64
INCLUDE = <xwin>\crt\include;<xwin>\sdk\include\ucrt;<xwin>\sdk\include\um;<xwin>\sdk\include\shared
```
