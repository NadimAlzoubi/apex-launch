<#
.SYNOPSIS
  Copy all crates into .\vendor, so that the project builds without a network.
.DESCRIPTION
  Run once on a connected machine, then carry the whole project folder over.
  Delete .\vendor and .cargo\vendor.toml to return to crates.io.
#>
[CmdletBinding()]
param()

. (Join-Path $PSScriptRoot 'common.ps1')

Push-Location $Root
try {
    $config = Join-Path $Root '.cargo\vendor.toml'
    # Must be gone while vendoring, or Cargo would read from the old copy.
    if (Test-Path -LiteralPath $config) { Remove-Item -LiteralPath $config }
    Invoke-Native cargo @('vendor', '--locked', '--quiet', 'vendor') | Out-Null
    [IO.File]::WriteAllText($config, @'
# Written by scripts/vendor-deps.ps1.
[source.crates-io]
replace-with = "vendored-sources"

[source.vendored-sources]
directory = "vendor"
'@)
    Invoke-Native cargo @('metadata', '--locked', '--offline', '--format-version', '1') | Out-Null
} finally {
    Pop-Location
}
Write-Host 'Vendored. Offline builds now work: scripts\build-release.ps1 -Offline'
