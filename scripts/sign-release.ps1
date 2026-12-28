<#
.SYNOPSIS
  Sign and verify dist\apex-launch.exe or the installer, then refresh
  SHA256SUMS.txt.
.DESCRIPTION
  Enterprise / CA mode, one of:
    -PfxPath code.pfx                     asks for the password
    -Thumbprint <sha1> [-MachineStore]    certificate store, smart card or HSM
                                          whose provider lists its certificate
    -CertificateFile code.cer -Csp <provider> -KeyContainer <name>
                                          HSM or token by provider and key name
  Offline mode:
    -Internal                             certificate from create-internal-cert.ps1
.PARAMETER Installer
  Sign the newest dist\apex-launch-*-setup.exe instead of the program. Build it
  after signing the program, so that it contains the signed one.
.PARAMETER TimestampUrl
  RFC 3161 server. Optional: when it cannot be reached the signature stays
  valid, but only until the certificate expires.
.PARAMETER RequireTimestamp
  Fail instead of continuing without a timestamp.
.PARAMETER SignTool
  Path of signtool.exe, when it is not found automatically.
.EXAMPLE
  .\scripts\sign-release.ps1 -Thumbprint A1B2... -TimestampUrl http://timestamp.digicert.com
.EXAMPLE
  .\scripts\sign-release.ps1 -Internal
#>
[CmdletBinding(DefaultParameterSetName = 'Internal')]
param(
    [Parameter(Mandatory, ParameterSetName = 'Pfx')][string]$PfxPath,
    [Parameter(ParameterSetName = 'Pfx')][securestring]$PfxPassword,
    [Parameter(Mandatory, ParameterSetName = 'Store')][string]$Thumbprint,
    [Parameter(ParameterSetName = 'Store')][switch]$MachineStore,
    [Parameter(Mandatory, ParameterSetName = 'Csp')][string]$CertificateFile,
    [Parameter(Mandatory, ParameterSetName = 'Csp')][string]$Csp,
    [Parameter(Mandatory, ParameterSetName = 'Csp')][string]$KeyContainer,
    [Parameter(Mandatory, ParameterSetName = 'Internal')][switch]$Internal,
    [switch]$Installer,
    [string]$TimestampUrl,
    [switch]$RequireTimestamp,
    [string]$SignTool
)

. (Join-Path $PSScriptRoot 'common.ps1')

$File = $ExePath
if ($Installer) {
    $newest = Get-ChildItem -Path (Join-Path $Dist 'apex-launch-*-setup.exe') | Sort-Object LastWriteTime -Descending | Select-Object -First 1
    if (-not $newest) { throw 'There is no installer in dist. Run scripts\build-installer.ps1 first.' }
    $File = $newest.FullName
}
if (-not (Test-Path -LiteralPath $File)) { throw "$File is missing. Run scripts\build-release.ps1 first." }
if ($RequireTimestamp -and -not $TimestampUrl) { throw '-RequireTimestamp needs -TimestampUrl.' }

$tool = Find-SignTool $SignTool
if ($tool) {
    Write-Host "Using $tool"
} else {
    Write-Warning ('signtool.exe was not found (Windows SDK "Signing Tools for Desktop Apps"). ' +
        'Falling back to PowerShell''s built-in Authenticode support.')
    if ($PSCmdlet.ParameterSetName -eq 'Csp') { throw 'Signing through a CSP needs signtool.exe. Pass -SignTool.' }
}

$mode = $PSCmdlet.ParameterSetName
$imported = $null
try {
    switch ($mode) {
        'Internal' {
            $cer = Join-Path $Root 'certs\apex-launch-internal.cer'
            if (-not (Test-Path -LiteralPath $cer)) { throw 'No internal certificate. Run scripts\create-internal-cert.ps1 first.' }
            $Thumbprint = (New-Object Security.Cryptography.X509Certificates.X509Certificate2 $cer).Thumbprint
        }
        'Pfx' {
            # Goes through the certificate store because "signtool /p" would
            # show the password to every process on this computer.
            if (-not $PfxPassword) { $PfxPassword = Read-Host "Password for $PfxPath" -AsSecureString }
            $before = @(Get-ChildItem Cert:\CurrentUser\My | ForEach-Object Thumbprint)
            $certificate = Import-PfxCertificate -FilePath $PfxPath -Password $PfxPassword -CertStoreLocation Cert:\CurrentUser\My |
                Where-Object HasPrivateKey | Select-Object -First 1
            if (-not $certificate) { throw "$PfxPath contains no private key." }
            $Thumbprint = $certificate.Thumbprint
            if ($before -notcontains $Thumbprint) { $imported = $Thumbprint }
        }
        'Csp' { $Thumbprint = (New-Object Security.Cryptography.X509Certificates.X509Certificate2 (Resolve-Path $CertificateFile).Path).Thumbprint }
    }
    $Thumbprint = ($Thumbprint -replace '[^0-9a-fA-F]', '').ToUpper()
    $store = if ($MachineStore) { 'Cert:\LocalMachine\My' } else { 'Cert:\CurrentUser\My' }

    if ($mode -ne 'Csp') {
        $certificate = Get-Item -Path (Join-Path $store $Thumbprint) -ErrorAction SilentlyContinue
        if (-not $certificate) { throw "No certificate $Thumbprint in $store." }
        if ($certificate.NotAfter -lt (Get-Date)) { throw "The certificate expired on $($certificate.NotAfter)." }
    }

    if ($tool) {
        $arguments = @('sign', '/fd', 'SHA256', '/d', 'apex-launch')
        if ($mode -eq 'Csp') {
            $arguments += @('/f', $CertificateFile, '/csp', $Csp, '/kc', $KeyContainer)
        } else {
            $arguments += @('/sha1', $Thumbprint)
            if ($MachineStore) { $arguments += '/sm' }
        }
        Invoke-Native $tool ($arguments + $File)
        if ($TimestampUrl) {
            # A separate step, so that an unreachable server costs only the timestamp.
            try {
                Invoke-Native $tool @('timestamp', '/tr', $TimestampUrl, '/td', 'SHA256', $File)
            } catch {
                if ($RequireTimestamp) { throw }
                Write-Warning "No timestamp: $TimestampUrl could not be used. The signature ends with the certificate."
            }
        }
    } else {
        $options = @{ FilePath = $File; Certificate = $certificate; HashAlgorithm = 'SHA256' }
        if ($TimestampUrl) { $options.TimestampServer = $TimestampUrl }
        $result = Set-AuthenticodeSignature @options
        if (-not $result.SignerCertificate) { throw "Signing failed: $($result.StatusMessage)" }
        if ($TimestampUrl -and -not $result.TimeStamperCertificate) {
            if ($RequireTimestamp) { throw 'No timestamp was added.' }
            Write-Warning 'No timestamp was added.'
        }
    }
} finally {
    if ($imported) { Remove-Item -Path "Cert:\CurrentUser\My\$imported" -DeleteKey }
}

# --- Verify -----------------------------------------------------------------

# 1. Integrity and signer. Works offline and without trusting the certificate.
$signature = Get-AuthenticodeSignature -LiteralPath $File
if ($signature.Status -in 'HashMismatch', 'NotSigned') { throw "Verification failed: $($signature.StatusMessage)" }
if ($signature.SignerCertificate.Thumbprint -ne $Thumbprint) { throw 'Verification failed: signed by a different certificate.' }
Write-Host "Integrity: file hash matches the signature of $($signature.SignerCertificate.Subject)"

# 2. Trust, by the policy Windows applies to downloads and installers.
if ($tool) {
    $ErrorActionPreference = 'Continue'
    & $tool verify /pa /v $File
    $trusted = $LASTEXITCODE -eq 0
    $ErrorActionPreference = 'Stop'
} else {
    $trusted = $signature.Status -eq 'Valid'
}
if ($trusted) {
    Write-Host 'Trust: this computer trusts the signature.'
} elseif ($mode -eq 'Internal') {
    Write-Warning ('The signature is intact, but this computer does not trust the internal certificate. ' +
        'Deploy certs\apex-launch-internal.cer to LocalMachine\Root (docs\signing.md). ' +
        'Computers without it will keep warning about this program.')
} else {
    throw 'Windows does not trust this signature. Check that the CA chain is installed.'
}
Write-Checksums
