<#
.SYNOPSIS
  Test, lint and build dist\apex-launch.exe.
.PARAMETER Offline
  Forbid all network access. Needs vendored crates (scripts\vendor-deps.ps1)
  or a filled Cargo cache.
.PARAMETER SkipTests
  Skip cargo test, clippy and the checks of slim builds.
.PARAMETER Features
  Build only these optional tools, for example 'tool-qr','tool-lock'. An empty
  string leaves all of them out. Without this parameter all are included.
.EXAMPLE
  .\scripts\build-release.ps1 -Offline
#>
[CmdletBinding()]
param([switch]$Offline, [switch]$SkipTests, [AllowEmptyString()][string[]]$Features)

. (Join-Path $PSScriptRoot 'common.ps1')

$target = 'x86_64-pc-windows-msvc'
if (-not (Get-Command cargo -ErrorAction SilentlyContinue)) {
    throw 'cargo was not found. See docs\offline-build.md for installing Rust, also without internet access.'
}
$network = if ($Offline) { @('--locked', '--offline') } else { @('--locked') }

Push-Location $Root
try {
    if (-not $SkipTests) {
        Invoke-Native cargo (@('test', '--workspace') + $network)
        $ErrorActionPreference = 'Continue'
        cargo clippy --version *> $null
        $hasClippy = $LASTEXITCODE -eq 0
        $ErrorActionPreference = 'Stop'
        if ($hasClippy) {
            Invoke-Native cargo (@('clippy', '--workspace', '--all-targets') + $network + @('--', '-D', 'warnings', '-A', 'linker-messages'))
        } else {
            Write-Warning 'clippy is not installed; lint check skipped (rustup component add clippy).'
        }
        # Every optional tool has to compile without the others.
        $tools = @(Select-String -Path 'crates\core-engine\Cargo.toml' -Pattern '^(tool-[a-z0-9-]+)\s*=' | ForEach-Object { $_.Matches[0].Groups[1].Value })
        Invoke-Native cargo (@('check', '--quiet', '--workspace', '--no-default-features') + $network)
        foreach ($tool in $tools) {
            Invoke-Native cargo (@('check', '--quiet', '-p', 'core-engine', '--no-default-features', '--features', $tool) + $network)
        }
        Write-Host "Slim builds compile: no optional tools, and each of $($tools.Count) alone"
    }

    # Replace machine-specific folders in the binary, so that it neither leaks
    # them nor differs between build machines.
    $cargoHome = if ($env:CARGO_HOME) { $env:CARGO_HOME } else { Join-Path $env:USERPROFILE '.cargo' }
    $flags = @("--remap-path-prefix=$Root=/apex-launch", "--remap-path-prefix=$cargoHome=/cargo")
    $quoted = ($flags | ForEach-Object { "'$_'" }) -join ', '
    New-Item -ItemType Directory -Force -Path (Join-Path $Root 'target') | Out-Null
    $flagsFile = Join-Path $Root 'target\release-flags.toml'
    # Cargo appends this list to the rustflags in .cargo\config.toml.
    [IO.File]::WriteAllText($flagsFile, "[target.$target]`nrustflags = [$quoted]`n")
    $choice = @()
    if ($PSBoundParameters.ContainsKey('Features')) {
        $choice = @('--no-default-features')
        $wanted = @($Features | Where-Object { $_ })
        if ($wanted) { $choice += '--features', ($wanted -join ',') }
    }
    Invoke-Native cargo (@('build', '--release', '-p', 'app-ui', '--config', $flagsFile) + $choice + $network)

    New-Item -ItemType Directory -Force -Path $Dist | Out-Null
    Copy-Item -LiteralPath (Join-Path $Root "target\$target\release\apex-launch.exe") -Destination $ExePath -Force

    $info = @(
        "apex-launch $((Get-Item $ExePath).VersionInfo.ProductVersion)"
        "target:         $target"
        "optional tools: $(if ($choice) { if ($wanted) { $wanted -join ', ' } else { 'none' } } else { 'all' })"
        "rustc:          $(rustc --version)"
        "cargo:          $(cargo --version)"
        "Cargo.lock:     sha256 $((Get-FileHash (Join-Path $Root 'Cargo.lock') -Algorithm SHA256).Hash.ToLower())"
        "unsigned .exe:  sha256 $((Get-FileHash $ExePath -Algorithm SHA256).Hash.ToLower())"
        ''
        'To reproduce: same rustc, linker, C compiler and Cargo.lock, then'
        'scripts\build-release.ps1. Code, data and resources come out the same, but'
        'the linker build ID, and so the file hash, can differ (docs\offline-build.md).'
    )
    [IO.File]::WriteAllText((Join-Path $Dist 'BUILD-INFO.txt'), (($info -join "`r`n") + "`r`n"))
    Write-Checksums
} finally {
    Pop-Location
}
Write-Host ''
Write-Host ("Built {0} ({1:N1} MB), not signed yet." -f $ExePath, ((Get-Item $ExePath).Length / 1MB))
Write-Host 'Next: scripts\sign-release.ps1 (see docs\signing.md)'
