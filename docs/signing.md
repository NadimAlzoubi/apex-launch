# Signing

Build first (`scripts\build-release.ps1`), then sign. Signing refreshes
`dist\SHA256SUMS.txt`, because it changes the file.

If you build an installer, sign the program, then build the installer, then sign
that by adding `-Installer` to the same command. See [installer.md](installer.md).

`sign-release.ps1` looks for `signtool.exe` in this order: `-SignTool`, the
`SIGNTOOL` environment variable, `PATH`, then installed Windows SDKs, newest
first. Without it, the script uses PowerShell's own signing, which covers
every mode except `-Csp`.

## With a certificate from a CA

```powershell
# Certificate store, smart card, or an HSM that lists its certificate there
.\scripts\sign-release.ps1 -Thumbprint <sha1> -TimestampUrl http://timestamp.digicert.com

# PFX file. Asks for the password
.\scripts\sign-release.ps1 -PfxPath D:\keys\code.pfx -TimestampUrl http://timestamp.digicert.com

# HSM or token by provider and key name
.\scripts\sign-release.ps1 -CertificateFile code.cer -Csp "eToken Base Cryptographic Provider" -KeyContainer <name>
```

The script signs with SHA-256, tries to add the RFC 3161 timestamp, and ends
with `signtool verify /pa /v`. It fails if Windows does not trust the result.

**Timestamps matter.** With one, the signature stays valid after the
certificate expires. Without one, it ends that day. If the server cannot be
reached you get a warning; add `-RequireTimestamp` to make that an error. An
air-gapped network can run its own RFC 3161 server.

A valid signature shows your name as publisher. SmartScreen may still warn
about a new download until the file or publisher has gained reputation.

## With an internal certificate

For air-gapped networks and testing. No CA and no network are involved.

```powershell
.\scripts\create-internal-cert.ps1 -Subject 'CN=Contoso IT Code Signing'
.\scripts\sign-release.ps1 -Internal
```

The private key stays in your certificate store and cannot be exported. Only
the public `certs\apex-launch-internal.cer` is meant to be shared. Use
`-PfxPath` when creating the certificate if you need a backup of the key.

> **Computers that do not have this `.cer` as a trust anchor will still flag
> the program** as coming from an unknown publisher. That includes every
> computer outside your organization. To distribute publicly, use a
> certificate from a public CA.

Signing checks two separate things:

- **Integrity**: the file matches its signature. Works offline, everywhere.
- **Trust**: this computer accepts the signer. Needs the step below.

### Deploying the certificate

It goes into **LocalMachine\Root** (Trusted Root Certification Authorities),
and also into **LocalMachine\TrustedPublisher** to avoid publisher prompts.
Check the thumbprint over a second channel before you deploy it.

**Group Policy.** Computer Configuration > Policies > Windows Settings >
Security Settings > Public Key Policies. Import the `.cer` under *Trusted Root
Certification Authorities* and again under *Trusted Publishers*. Apply with
`gpupdate /force`.

**Intune or another MDM.** Create a *Trusted certificate* profile for Windows,
upload the `.cer`, and choose *Computer certificate store - Root*. For Trusted
Publishers, use the `RootCATrustedCertificates` CSP:
`./Device/Vendor/MSFT/RootCATrustedCertificates/TrustedPublisher/<thumbprint>/EncodedCertificate`.

**One computer**, as administrator:

```powershell
.\scripts\trust-internal-cert.ps1           # add -Remove to undo
```

Then `signtool verify /pa /v apex-launch.exe` succeeds there.

### What trusting it means

Whoever holds the private key can sign programs that these computers trust.
The certificate is limited to code signing and is not a CA, so it cannot be
used to issue others or to impersonate web sites, and the script refuses to
deploy one without the code-signing limit. If the key may have leaked, remove
the certificate everywhere with the same tools and create a new one.

## Checking a download

```powershell
Get-FileHash .\apex-launch.exe -Algorithm SHA256    # compare with SHA256SUMS.txt
Get-AuthenticodeSignature .\apex-launch.exe | Format-List Status, SignerCertificate
```
