# Shared helpers. Dot-sourced by the other scripts.

$ErrorActionPreference = 'Stop'
$Root = Split-Path -Parent $PSScriptRoot
$Dist = Join-Path $Root 'dist'
$ExePath = Join-Path $Dist 'apex-launch.exe'

function Invoke-Native {
    # Run a program and stop the script when it fails.
    param([Parameter(Mandatory)][string]$Program, [string[]]$Arguments = @())
    # Windows PowerShell turns stderr lines into errors under 'Stop'; the exit
    # code is what counts here.
    $ErrorActionPreference = 'Continue'
    & $Program @Arguments
    if ($LASTEXITCODE -ne 0) { throw "$(Split-Path -Leaf $Program) failed with exit code $LASTEXITCODE" }
}

function Test-Administrator {
    $identity = [Security.Principal.WindowsIdentity]::GetCurrent()
    (New-Object Security.Principal.WindowsPrincipal $identity).IsInRole(
        [Security.Principal.WindowsBuiltInRole]::Administrator)
}

function Find-SignTool {
    # Order: explicit path, SIGNTOOL variable, PATH, installed SDKs (newest first).
    param([string]$Path)
    foreach ($candidate in @($Path, $env:SIGNTOOL)) {
        if ($candidate) {
            if (Test-Path -LiteralPath $candidate -PathType Leaf) { return (Resolve-Path -LiteralPath $candidate).Path }
            throw "signtool.exe not found at '$candidate'"
        }
    }
    $onPath = Get-Command signtool.exe -ErrorAction SilentlyContinue
    if ($onPath) { return $onPath.Source }

    $kits = @()
    foreach ($key in 'HKLM:\SOFTWARE\Microsoft\Windows Kits\Installed Roots',
                     'HKLM:\SOFTWARE\WOW6432Node\Microsoft\Windows Kits\Installed Roots') {
        $value = (Get-ItemProperty -Path $key -ErrorAction SilentlyContinue).KitsRoot10
        if ($value) { $kits += $value }
    }
    $kits += Join-Path ${env:ProgramFiles(x86)} 'Windows Kits\10'
    $arch = if ($env:PROCESSOR_ARCHITECTURE -eq 'ARM64') { 'arm64' } else { 'x64' }
    $found = foreach ($kit in $kits | Select-Object -Unique) {
        Get-ChildItem -Path (Join-Path $kit "bin\*\$arch\signtool.exe") -ErrorAction SilentlyContinue
        Get-ChildItem -Path (Join-Path $kit "bin\$arch\signtool.exe") -ErrorAction SilentlyContinue
        Get-ChildItem -Path (Join-Path $kit 'App Certification Kit\signtool.exe') -ErrorAction SilentlyContinue
    }
    $found | Sort-Object { [version]$_.VersionInfo.FileVersionRaw } -Descending |
        Select-Object -First 1 -ExpandProperty FullName
}

function Write-Checksums {
    # sha256sum format: "<hash> *<file>". Runs after signing too, because
    # signing changes the file.
    $lines = Get-ChildItem -LiteralPath $Dist -File | Where-Object Name -ne 'SHA256SUMS.txt' | Sort-Object Name |
        ForEach-Object { '{0} *{1}' -f (Get-FileHash -LiteralPath $_.FullName -Algorithm SHA256).Hash.ToLower(), $_.Name }
    [IO.File]::WriteAllText((Join-Path $Dist 'SHA256SUMS.txt'), (($lines -join "`n") + "`n"))
    Write-Host "Wrote dist\SHA256SUMS.txt"
}
