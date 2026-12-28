<#
.SYNOPSIS
  Trust (or stop trusting) the internal signing certificate on this computer.
.DESCRIPTION
  Adds the public .cer to LocalMachine\Root and LocalMachine\TrustedPublisher.
  Needs administrator rights. For many computers use GPO or MDM instead; see
  docs\signing.md.
#>
[CmdletBinding(SupportsShouldProcess)]
param([string]$CertificatePath, [switch]$Remove)

. (Join-Path $PSScriptRoot 'common.ps1')

if (-not $CertificatePath) { $CertificatePath = Join-Path $Root 'certs\apex-launch-internal.cer' }
$certificate = New-Object Security.Cryptography.X509Certificates.X509Certificate2 (
    (Resolve-Path -LiteralPath $CertificatePath).Path)
if ($certificate.HasPrivateKey) { throw 'This file contains a private key. Deploy only the public .cer.' }
$usages = $certificate.Extensions | Where-Object { $_.Oid.Value -eq '2.5.29.37' } |
    ForEach-Object { $_.EnhancedKeyUsages } | ForEach-Object { $_.Value }
if (@($usages) -join ',' -ne '1.3.6.1.5.5.7.3.3') {
    throw 'Refusing: this certificate is not restricted to code signing.'
}
if (-not $WhatIfPreference -and -not (Test-Administrator)) { throw 'Run this script as administrator.' }

foreach ($store in 'Root', 'TrustedPublisher') {
    $location = "Cert:\LocalMachine\$store"
    $entry = Join-Path $location $certificate.Thumbprint
    if ($Remove) {
        if ((Test-Path $entry) -and $PSCmdlet.ShouldProcess($entry, 'Remove')) { Remove-Item -Path $entry }
    } elseif ($PSCmdlet.ShouldProcess($location, "Import $($certificate.Subject) $($certificate.Thumbprint)")) {
        Import-Certificate -FilePath $CertificatePath -CertStoreLocation $location | Out-Null
    }
}
