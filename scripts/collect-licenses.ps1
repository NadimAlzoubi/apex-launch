<#
.SYNOPSIS
  Collect the license texts of everything inside apex-launch.exe.
.DESCRIPTION
  Works offline, from the vendored crates or the Cargo cache. Every package
  that contains the program has to include these files.
#>
[CmdletBinding()]
param([Parameter(Mandatory)][string]$Destination)

. (Join-Path $PSScriptRoot 'common.ps1')
$utf8 = New-Object Text.UTF8Encoding $false

New-Item -ItemType Directory -Force -Path $Destination | Out-Null
Push-Location $Root
$encoding = [Console]::OutputEncoding
try {
    [Console]::OutputEncoding = $utf8
    $tree = Invoke-Native cargo @('tree', '--locked', '--offline', '-p', 'app-ui', '--target', 'x86_64-pc-windows-msvc',
        '-e', 'normal', '--prefix', 'none', '--no-dedupe', '-f', '{p}|{l}')
    # The metadata is too large for ConvertFrom-Json in Windows PowerShell.
    Add-Type -AssemblyName System.Web.Extensions
    $json = New-Object Web.Script.Serialization.JavaScriptSerializer
    $json.MaxJsonLength = [int]::MaxValue
    $json.RecursionLimit = 1000
    $metadata = $json.DeserializeObject((Invoke-Native cargo @('metadata', '--locked', '--offline', '--format-version', '1')) -join '')
} finally {
    [Console]::OutputEncoding = $encoding
    Pop-Location
}
$packages = @{}
foreach ($package in $metadata['packages']) { $packages["$($package['name']) $($package['version'])"] = $package }

function Find-LicenseFile($Package) {
    Get-ChildItem -LiteralPath (Split-Path $Package['manifest_path']) -Recurse -File |
        Where-Object { $_.Name -match '^(licen[sc]e|copying|notice|copyright|unlicense|ofl)' -and $_.Extension -in '', '.txt', '.md', '.mit', '.apache', '.html' }
}

$list = @()
$without = @()
$texts = [ordered]@{}
foreach ($line in $tree | Sort-Object -Unique) {
    if ($line -notmatch '^(\S+) v(\S+).*\|(.*)$') { continue }
    $name = $Matches[1]
    $id = "$name $($Matches[2])"
    $license = $Matches[3]
    $package = $packages[$id]
    if ($name -in 'app-ui', 'core-engine') { continue }
    if (-not $package) { throw "No metadata for $id" }
    $list += "$id  [$license]  $($package['repository'])"
    $files = @(Find-LicenseFile $package)
    if (-not $files -and $license -notmatch 'MIT') {
        # Libraries from one repository share its license; only some publish the file.
        $sibling = $metadata['packages'] | Where-Object {
            $package['repository'] -and $_['repository'] -eq $package['repository'] -and $_['license'] -eq $package['license'] -and (Find-LicenseFile $_)
        } | Select-Object -First 1
        if ($sibling) { $files = @(Find-LicenseFile $sibling) }
    }
    if (-not $files) {
        if ($license -notmatch 'MIT') { throw "$id has no license file and does not offer the MIT License." }
        $authors = ($package['authors'] -join ', ') -replace ' <[^>]*>', ''
        if (-not $authors) { $authors = "The $name authors" }
        $without += "$id  Copyright (c) $authors"
    }
    foreach ($file in $files) {
        $text = [IO.File]::ReadAllText($file.FullName, $utf8).Replace("`r`n", "`n").Trim()
        if (-not $texts.Contains($text)) { $texts[$text] = @() }
        if ($texts[$text] -notcontains $id) { $texts[$text] += $id }
    }
}

$mit = ([IO.File]::ReadAllText((Join-Path $Root 'LICENSE')).Replace("`r`n", "`n") -split "`n`n", 3)[2]
$rule = '=' * 78
$out = @(
    'apex-launch contains the following open-source libraries, unmodified.'
    'Source code of each: https://crates.io/crates/NAME/VERSION'
    'The Rust standard library is covered by RUST-STANDARD-LIBRARY.html. SQLite, bundled by'
    'libsqlite3-sys, is in the public domain. Network vendor names come from the public'
    'registry of the IEEE Registration Authority.', ''
) + $list
if ($without) {
    $out += '', 'These publish no license file with the library. All of them offer the MIT License,',
        'under which they are used here:', ''
    $out += $without
    $out += '', 'MIT License', '', $mit
}
foreach ($text in $texts.Keys) { $out += $rule, ($texts[$text] -join ', '), $rule, '', $text, '' }
[IO.File]::WriteAllText((Join-Path $Destination 'THIRD-PARTY-LICENSES.txt'), (($out -join "`n") -replace "`r?`n", "`r`n"), $utf8)

Copy-Item -LiteralPath (Join-Path $Root 'LICENSE') -Destination (Join-Path $Destination 'LICENSE.txt') -Force
Copy-Item -LiteralPath (Join-Path $Root 'crates\app-ui\assets\fonts\OFL-IBM-Plex.txt') -Destination $Destination -Force
$sysroot = Invoke-Native rustc @('--print', 'sysroot')
$standard = Join-Path $sysroot 'share\doc\rust\COPYRIGHT-library.html'
if (-not (Test-Path -LiteralPath $standard)) { throw "$standard is missing. Install the rust-docs component or the standalone Rust installer." }
Copy-Item -LiteralPath $standard -Destination (Join-Path $Destination 'RUST-STANDARD-LIBRARY.html') -Force
Write-Host "Collected the licenses of $($list.Count) libraries"
