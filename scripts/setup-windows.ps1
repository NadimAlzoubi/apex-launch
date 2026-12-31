<#
.SYNOPSIS
  Install or remove RustyDash for the current user, and optionally hide the
  built-in Windows search. Everything it changes is restored by -Uninstall.
.PARAMETER Install
  Copy the program to %LOCALAPPDATA%\Programs\RustyDash, add a Start menu
  shortcut, and start it with Windows.
.PARAMETER Uninstall
  Remove all of that and restore the original Windows settings.
.PARAMETER NoStartup
  Do not start with Windows.
.PARAMETER HideSearchBox
  Hide the search box or icon on the taskbar.
.PARAMETER DisableWinS
  Turn off the Win+S shortcut.
.PARAMETER DisableSearchUI
  Set the policy "Fully disable Search UI" for all users. Windows 11 22H2 and
  later; needs administrator rights.
.PARAMETER DisableIndexingService
  Stop and disable the Windows Search service for all users. Also affects
  search in Explorer and Outlook. Needs administrator rights.
.PARAMETER RemoveData
  With -Uninstall: also delete the configuration, clipboard history, snippets
  and index.
.EXAMPLE
  .\scripts\setup-windows.ps1 -Install -HideSearchBox -DisableWinS
.EXAMPLE
  .\scripts\setup-windows.ps1 -Install -HideSearchBox -WhatIf
#>
[CmdletBinding(SupportsShouldProcess, DefaultParameterSetName = 'Install')]
param(
    [Parameter(Mandatory, ParameterSetName = 'Install')][switch]$Install,
    [Parameter(Mandatory, ParameterSetName = 'Uninstall')][switch]$Uninstall,
    [Parameter(ParameterSetName = 'Install')][string]$Source,
    [Parameter(ParameterSetName = 'Install')][switch]$NoStartup,
    [Parameter(ParameterSetName = 'Install')][switch]$HideSearchBox,
    [Parameter(ParameterSetName = 'Install')][switch]$DisableWinS,
    [Parameter(ParameterSetName = 'Install')][switch]$DisableSearchUI,
    [Parameter(ParameterSetName = 'Install')][switch]$DisableIndexingService,
    [Parameter(ParameterSetName = 'Uninstall')][switch]$RemoveData
)

. (Join-Path $PSScriptRoot 'common.ps1')

$programFolder = Join-Path $env:LOCALAPPDATA 'Programs\RustyDash'
$program = Join-Path $programFolder 'rustydash.exe'
$shortcut = Join-Path ([Environment]::GetFolderPath('Programs')) 'RustyDash.lnk'
$dataFolders = @((Join-Path $env:APPDATA 'RustyDash'), (Join-Path $env:LOCALAPPDATA 'RustyDash'))
# Original settings, so that uninstalling restores rather than guesses.
$backupFile = Join-Path $programFolder 'original-settings.json'

$searchKey = 'HKCU:\Software\Microsoft\Windows\CurrentVersion\Search'
$explorerKey = 'HKCU:\Software\Microsoft\Windows\CurrentVersion\Explorer\Advanced'
$policyKey = 'HKLM:\SOFTWARE\Policies\Microsoft\Windows\Windows Search'

function Get-Backup {
    if (Test-Path -LiteralPath $backupFile) {
        return @(Get-Content -LiteralPath $backupFile -Raw | ConvertFrom-Json | ForEach-Object { $_ })
    }
    return @()
}

function Save-Original($entry) {
    # Keep the first value seen: later runs would record our own change.
    $backup = @(Get-Backup)
    if ($backup | Where-Object { $_.Key -eq $entry.Key -and $_.Name -eq $entry.Name }) { return }
    New-Item -ItemType Directory -Force -Path $programFolder | Out-Null
    ConvertTo-Json -InputObject @($backup + $entry) | Set-Content -LiteralPath $backupFile -Encoding UTF8
}

function Get-RegistryValue([string]$Key, [string]$Name) {
    (Get-ItemProperty -LiteralPath $Key -Name $Name -ErrorAction SilentlyContinue).$Name
}

function Set-Setting([string]$Key, [string]$Name, $Value, [string]$Type) {
    if (-not $PSCmdlet.ShouldProcess("$Key\$Name", "Set to '$Value'")) { return }
    Save-Original ([pscustomobject]@{ Key = $Key; Name = $Name; Type = $Type; Value = Get-RegistryValue $Key $Name })
    if (-not (Test-Path -LiteralPath $Key)) { New-Item -Path $Key -Force | Out-Null }
    New-ItemProperty -LiteralPath $Key -Name $Name -Value $Value -PropertyType $Type -Force | Out-Null
}

function Wait-Unlocked {
    # Windows keeps an .exe locked for a moment after its process has ended.
    for ($attempt = 0; $attempt -lt 75; $attempt++) {
        try {
            [IO.File]::Open($program, 'Open', 'ReadWrite', 'None').Close()
            return
        } catch { Start-Sleep -Milliseconds 200 }
    }
    throw "$program is still in use. Quit RustyDash from its tray icon and try again."
}

function Move-OldProgram {
    # Up to version 0.8.0 the program had another name. Its settings and data
    # are taken over by the program itself.
    $oldFolder = Join-Path $env:LOCALAPPDATA 'Programs\apex-launch'
    $old = Join-Path $oldFolder 'apex-launch.exe'
    if (-not (Test-Path -LiteralPath $old) -or (Test-Path -LiteralPath $programFolder)) { return }
    if (Test-Path -LiteralPath (Join-Path $oldFolder 'unins000.exe')) {
        throw 'apex-launch was installed with its installer. Use the installer of RustyDash, which replaces it.'
    }
    if (-not $PSCmdlet.ShouldProcess($oldFolder, 'Replace')) { return }
    Start-Process -FilePath $old -ArgumentList '--quit' -Wait
    for ($attempt = 0; (Test-Path -LiteralPath $old) -and $attempt -lt 75; $attempt++) {
        Remove-Item -LiteralPath $old -Force -ErrorAction SilentlyContinue
        Start-Sleep -Milliseconds 200
    }
    # Holds original-settings.json, which uninstalling needs.
    Move-Item -LiteralPath $oldFolder -Destination $programFolder
    $oldLink = Join-Path ([Environment]::GetFolderPath('Programs')) 'apex-launch.lnk'
    if (Test-Path -LiteralPath $oldLink) { Remove-Item -LiteralPath $oldLink }
}

function Stop-Program {
    if ((Test-Path -LiteralPath $program) -and $PSCmdlet.ShouldProcess('RustyDash', 'Stop')) {
        Start-Process -FilePath $program -ArgumentList '--quit' -Wait
        Wait-Unlocked
    }
}

if ($Install) {
    if (-not $Source) { $Source = $ExePath }
    if (-not (Test-Path -LiteralPath $Source)) { throw "$Source is missing. Run scripts\build-release.ps1 first, or pass -Source." }
    if (($DisableSearchUI -or $DisableIndexingService) -and -not $WhatIfPreference -and -not (Test-Administrator)) {
        throw '-DisableSearchUI and -DisableIndexingService change the whole computer. Run PowerShell as administrator.'
    }

    Move-OldProgram
    Stop-Program
    if ($PSCmdlet.ShouldProcess($program, 'Install')) {
        New-Item -ItemType Directory -Force -Path $programFolder | Out-Null
        Copy-Item -LiteralPath $Source -Destination $program -Force
        $link = (New-Object -ComObject WScript.Shell).CreateShortcut($shortcut)
        $link.TargetPath = $program
        $link.Description = 'Offline launcher and instant search'
        $link.Save()
    }
    $startup = if ($NoStartup) { 'off' } else { 'on' }
    if ($PSCmdlet.ShouldProcess('Start with Windows', $startup)) {
        # The program updates config.toml and the registry together.
        $process = Start-Process -FilePath $program -ArgumentList '--set-startup', $startup -Wait -PassThru
        if ($process.ExitCode -ne 0) { Write-Warning 'The startup setting could not be changed. Check config.toml for errors.' }
    }

    if ($HideSearchBox) { Set-Setting $searchKey 'SearchboxTaskbarMode' 0 'DWord' }
    if ($DisableWinS) {
        $letters = [string](Get-RegistryValue $explorerKey 'DisabledHotkeys')
        if ($letters -notmatch 'S') { Set-Setting $explorerKey 'DisabledHotkeys' ($letters + 'S') 'String' }
    }
    if ($DisableSearchUI) { Set-Setting $policyKey 'DisableSearch' 1 'DWord' }
    if ($DisableIndexingService -and $PSCmdlet.ShouldProcess('Windows Search service', 'Stop and disable')) {
        $mode = (Get-CimInstance Win32_Service -Filter "Name='WSearch'").StartMode
        Save-Original ([pscustomobject]@{ Key = 'Service'; Name = 'WSearch'; Type = 'StartMode'; Value = $mode })
        Stop-Service -Name WSearch -Force
        Set-Service -Name WSearch -StartupType Disabled
    }

    if ($PSCmdlet.ShouldProcess($program, 'Start')) { Start-Process -FilePath $program -ArgumentList '--hidden' }
    if ($HideSearchBox -or $DisableWinS -or $DisableSearchUI) {
        Write-Host 'Sign out and in again (or restart Explorer) for all Windows search changes to appear.'
    }
    if (-not $WhatIfPreference) { Write-Host 'Installed. Press Alt+Space to open RustyDash.' }
    return
}

# --- Uninstall --------------------------------------------------------------

$backup = @(Get-Backup)
if (($backup | Where-Object { $_.Key -like 'HKLM:*' -or $_.Key -eq 'Service' }) -and -not $WhatIfPreference -and -not (Test-Administrator)) {
    throw 'Computer-wide settings were changed during installation. Run PowerShell as administrator to restore them.'
}
Stop-Program
if ((Test-Path -LiteralPath $program) -and $PSCmdlet.ShouldProcess('Start with Windows', 'off')) {
    Start-Process -FilePath $program -ArgumentList '--set-startup', 'off' -Wait
    Wait-Unlocked
}
foreach ($entry in $backup) {
    if (-not $PSCmdlet.ShouldProcess("$($entry.Key)\$($entry.Name)", 'Restore')) { continue }
    if ($entry.Key -eq 'Service') {
        $type = if ($entry.Value -eq 'Auto') { 'Automatic' } else { $entry.Value }
        Set-Service -Name $entry.Name -StartupType $type
        if ($type -eq 'Automatic') { Start-Service -Name $entry.Name }
    } elseif ($null -eq $entry.Value) {
        Remove-ItemProperty -LiteralPath $entry.Key -Name $entry.Name -ErrorAction SilentlyContinue
    } else {
        New-ItemProperty -LiteralPath $entry.Key -Name $entry.Name -Value $entry.Value -PropertyType $entry.Type -Force | Out-Null
    }
}
foreach ($path in @($shortcut, $programFolder) + $(if ($RemoveData) { $dataFolders })) {
    if ((Test-Path -LiteralPath $path) -and $PSCmdlet.ShouldProcess($path, 'Delete')) {
        Remove-Item -LiteralPath $path -Recurse -Force
    }
}
if (-not $WhatIfPreference) {
    Write-Host 'RustyDash was removed. Sign out and in again for all Windows search settings to return.'
    if (-not $RemoveData) { Write-Host "Your data was kept in: $($dataFolders -join ', ')" }
}
