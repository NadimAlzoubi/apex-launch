<#
.SYNOPSIS
  Build dist\apex-launch-<version>-setup.exe from dist\apex-launch.exe.
.DESCRIPTION
  Works offline. Needs Inno Setup 6.5 or later (https://jrsoftware.org).
  Sign the program first and the installer afterwards:

    .\scripts\build-release.ps1 -Offline
    .\scripts\sign-release.ps1 -Internal
    .\scripts\build-installer.ps1
    .\scripts\sign-release.ps1 -Internal -Installer
.PARAMETER Compiler
  Path of ISCC.exe, when it is not found automatically.
.PARAMETER Define
  More preprocessor values, for testing: 'AppName=apex-test'.
#>
[CmdletBinding()]
param([string]$Compiler, [string[]]$Define = @(), [string]$OutputFolder)

. (Join-Path $PSScriptRoot 'common.ps1')

function Find-InnoSetup([string]$Path) {
    foreach ($candidate in @($Path, $env:ISCC)) {
        if ($candidate) {
            if (Test-Path -LiteralPath $candidate -PathType Leaf) { return (Resolve-Path -LiteralPath $candidate).Path }
            throw "ISCC.exe not found at '$candidate'"
        }
    }
    $onPath = Get-Command ISCC.exe -ErrorAction SilentlyContinue
    if ($onPath) { return $onPath.Source }
    foreach ($folder in $env:ProgramFiles, ${env:ProgramFiles(x86)}, (Join-Path $env:LOCALAPPDATA 'Programs')) {
        $found = Get-ChildItem -Path (Join-Path $folder 'Inno Setup *\ISCC.exe') -ErrorAction SilentlyContinue |
            Sort-Object FullName -Descending | Select-Object -First 1
        if ($found) { return $found.FullName }
    }
    throw 'Inno Setup was not found. Install it from https://jrsoftware.org, or pass -Compiler <path of ISCC.exe>.'
}

if (-not (Test-Path -LiteralPath $ExePath)) { throw "$ExePath is missing. Run scripts\build-release.ps1 first." }
$iscc = Find-InnoSetup $Compiler
$version = (Get-Item -LiteralPath $ExePath).VersionInfo.ProductVersion
if ((Get-AuthenticodeSignature -LiteralPath $ExePath).Status -eq 'NotSigned') {
    Write-Warning 'dist\apex-launch.exe is not signed, so the installed program will not be either.'
}

$licenses = Join-Path $Root 'target\licenses'
& (Join-Path $PSScriptRoot 'collect-licenses.ps1') -Destination $licenses

$arguments = @('/Qp', "/DAppVersion=$version", "/DLicenses=$licenses") + ($Define | ForEach-Object { "/D$_" })
if ($OutputFolder) { $arguments += "/O$OutputFolder" }
Invoke-Native $iscc ($arguments + (Join-Path $Root 'installer\apex-launch.iss'))
if (-not $OutputFolder) {
    Write-Checksums
    Write-Host "Built dist\apex-launch-$version-setup.exe"
}
