<#
.SYNOPSIS
  Create an internal code-signing certificate for offline or air-gapped use.
.DESCRIPTION
  The private key stays in your Windows certificate store (Cert:\CurrentUser\My)
  and cannot be exported unless you pass -PfxPath. The public part is written
  to certs\apex-launch-internal.cer.

  Only computers that trust that .cer accept the signature. Every other
  computer keeps showing "Unknown publisher" or SmartScreen warnings.
.PARAMETER PfxPath
  Also write a password-protected backup of the private key. You are asked for
  the password. Whoever has this file can sign as you.
.EXAMPLE
  .\scripts\create-internal-cert.ps1 -Subject 'CN=Contoso IT Code Signing'
#>
[CmdletBinding()]
param(
    [string]$Subject = 'CN=apex-launch Internal Code Signing',
    [ValidateRange(1, 10)][int]$Years = 3,
    [string]$PfxPath,
    [switch]$Force
)

. (Join-Path $PSScriptRoot 'common.ps1')

$folder = Join-Path $Root 'certs'
$cer = Join-Path $folder 'apex-launch-internal.cer'
if ((Test-Path -LiteralPath $cer) -and -not $Force) {
    throw "$cer already exists. Computers may already trust it. Use -Force to replace it with a new certificate."
}

$parameters = @{
    Type              = 'CodeSigningCert'
    Subject           = $Subject
    KeyAlgorithm      = 'RSA'
    KeyLength         = 3072
    HashAlgorithm     = 'SHA256'
    KeyUsage          = 'DigitalSignature'
    NotAfter          = (Get-Date).AddYears($Years)
    CertStoreLocation = 'Cert:\CurrentUser\My'
    KeyExportPolicy   = if ($PfxPath) { 'Exportable' } else { 'NonExportable' }
    # Not a CA: although it is installed as a trusted root, this certificate
    # cannot issue others, for example for impersonating web sites.
    TextExtension     = @('2.5.29.19={critical}{text}CA=false')
}
$certificate = New-SelfSignedCertificate @parameters

New-Item -ItemType Directory -Force -Path $folder | Out-Null
Export-Certificate -Cert $certificate -FilePath $cer | Out-Null
if ($PfxPath) {
    $password = Read-Host 'Password for the .pfx backup' -AsSecureString
    Export-PfxCertificate -Cert $certificate -FilePath $PfxPath -Password $password | Out-Null
    Write-Warning "$PfxPath contains the private key. Keep it offline and never commit it."
}

Write-Host "Created $($certificate.Subject), valid until $($certificate.NotAfter.ToString('yyyy-MM-dd'))"
Write-Host "Thumbprint: $($certificate.Thumbprint)"
Write-Host "Public certificate: $cer"
Write-Host ''
Write-Host 'Next: scripts\sign-release.ps1 -Internal'
Write-Host 'Then, on each computer, as administrator: scripts\trust-internal-cert.ps1'
