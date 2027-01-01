//! The encryption of the connection, done by Windows.
//!
//! The certificate is made here and nobody vouches for it, so a phone warns
//! before it is used for the first time. It stays the same afterwards. Its
//! private key is kept by Windows for this user and never leaves it.

use std::io::{Error, ErrorKind, Read, Result, Write};
use std::net::TcpStream;
use std::path::Path;
use std::ptr::{null, null_mut};
use std::time::Instant;

use schannel::RawPointer;
use schannel::cert_context::CertContext;
use schannel::schannel_cred::{Direction, Protocol, SchannelCred};
use schannel::tls_stream::{Builder, TlsStream};
use windows_sys::Win32::Foundation::SYSTEMTIME;
use windows_sys::Win32::Security::Cryptography::{
    CERT_CONTEXT, CERT_EXTENSION, CERT_EXTENSIONS, CERT_KEY_PROV_INFO_PROP_ID,
    CRYPT_ACQUIRE_COMPARE_KEY_FLAG, CRYPT_ACQUIRE_ONLY_NCRYPT_KEY_FLAG, CRYPT_ACQUIRE_SILENT_FLAG,
    CRYPT_ALGORITHM_IDENTIFIER, CRYPT_INTEGER_BLOB, CRYPT_KEY_PROV_INFO, CertCreateCertificateContext,
    CertCreateSelfSignCertificate, CertSetCertificateContextProperty, CertStrToNameW,
    CryptAcquireCertificatePrivateKey, MS_KEY_STORAGE_PROVIDER, NCRYPT_ECDSA_P256_ALGORITHM, NCRYPT_HANDLE,
    NCRYPT_KEY_HANDLE, NCryptCreatePersistedKey, NCryptDeleteKey, NCryptFinalizeKey, NCryptFreeObject,
    NCryptOpenKey, NCryptOpenStorageProvider, X509_ASN_ENCODING,
};
use windows_sys::Win32::System::SystemInformation::GetSystemTime;

use crate::os;

/// A connection that gives up at some time, however often a few bytes arrive.
pub struct Tcp {
    pub stream: TcpStream,
    pub until: Option<Instant>,
}

impl Tcp {
    fn check(&self) -> Result<()> {
        if self.until.is_some_and(|until| Instant::now() > until) {
            return Err(ErrorKind::TimedOut.into());
        }
        Ok(())
    }
}

impl Read for Tcp {
    fn read(&mut self, to: &mut [u8]) -> Result<usize> {
        self.check()?;
        self.stream.read(to)
    }
}

impl Write for Tcp {
    fn write(&mut self, from: &[u8]) -> Result<usize> {
        self.check()?;
        self.stream.write(from)
    }

    fn flush(&mut self) -> Result<()> {
        self.stream.flush()
    }
}

/// An encrypted connection.
pub type Wire = TlsStream<Tcp>;

/// What this PC proves its side of a connection with.
#[derive(Clone)]
pub struct Identity(SchannelCred);

impl Identity {
    /// The one that is kept in this file, or a new one.
    pub fn load(file: &Path) -> std::result::Result<Self, String> {
        let failed = |e: Error| format!("The connection cannot be encrypted: {e}");
        if let Some(known) = std::fs::read(file).ok().and_then(|bytes| read(&bytes)) {
            return Ok(known);
        }
        let mut number = [0; 8];
        os::random(&mut number)?;
        let key = format!("RustyDash phone {:016x}", u64::from_le_bytes(number));
        let certificate = create(&key).map_err(failed)?;
        let identity = prepare(&certificate).map_err(failed)?;
        let mut bytes = key.clone().into_bytes();
        bytes.push(b'\n');
        bytes.extend(certificate.to_der());
        if let Some(folder) = file.parent() {
            let _ = std::fs::create_dir_all(folder);
        }
        if let Err(e) = std::fs::write(file, bytes) {
            forget(&key);
            return Err(failed(e));
        }
        Ok(identity)
    }

    /// For tests: one key for all of them, which Windows keeps.
    #[cfg(test)]
    pub fn for_tests() -> Self {
        static ONE: std::sync::LazyLock<Identity> =
            std::sync::LazyLock::new(|| Identity(prepare(&create("RustyDash tests").unwrap()).unwrap().0));
        ONE.clone()
    }

    /// The side of this PC in the greeting of a connection.
    pub fn accept(&self, tcp: Tcp) -> Option<Wire> {
        Builder::new().accept(self.0.clone(), tcp).ok()
    }
}

/// The name of the key, a new line, and the certificate.
fn read(bytes: &[u8]) -> Option<Identity> {
    let end = bytes.iter().position(|b| *b == b'\n')?;
    let key = std::str::from_utf8(&bytes[..end]).ok()?;
    let der = &bytes[end + 1..];
    // SAFETY: the length describes `der`, which is copied.
    let context = unsafe { CertCreateCertificateContext(X509_ASN_ENCODING, der.as_ptr(), der.len() as u32) };
    if context.is_null() {
        return None;
    }
    // SAFETY: a valid certificate that belongs to nobody else.
    let certificate = unsafe { CertContext::from_ptr(context.cast()) };
    let mut names = Names::new(key);
    let link = names.link();
    // SAFETY: the property is of this type, and is copied.
    unsafe {
        CertSetCertificateContextProperty(context, CERT_KEY_PROV_INFO_PROP_ID, 0, (&raw const link).cast());
    }
    has_key(context).then(|| prepare(&certificate).ok()).flatten()
}

/// Windows still has the key, and it belongs to this certificate.
fn has_key(context: *const CERT_CONTEXT) -> bool {
    let (mut key, mut spec, mut is_ours) = (0, 0, 0);
    let flags =
        CRYPT_ACQUIRE_SILENT_FLAG | CRYPT_ACQUIRE_ONLY_NCRYPT_KEY_FLAG | CRYPT_ACQUIRE_COMPARE_KEY_FLAG;
    // SAFETY: a valid certificate; the results are written to live variables.
    let is_there = unsafe {
        CryptAcquireCertificatePrivateKey(context, flags, null(), &mut key, &mut spec, &mut is_ours)
    };
    if is_there != 0 && is_ours != 0 {
        // SAFETY: handed over to us by the call above.
        unsafe { NCryptFreeObject(key) };
    }
    is_there != 0
}

fn prepare(certificate: &CertContext) -> Result<Identity> {
    let builder = &mut SchannelCred::builder();
    builder.enabled_protocols(&[Protocol::Tls12]).cert(certificate.clone());
    builder.acquire(Direction::Inbound).map(Identity)
}

/// The names of a key and of its keeper, in the form that Windows wants.
struct Names {
    key: Vec<u16>,
    keeper: Vec<u16>,
}

impl Names {
    fn new(key: &str) -> Self {
        Self { key: os::wide(key), keeper: os::wide("Microsoft Software Key Storage Provider") }
    }

    /// Valid as long as `self` is not moved or changed.
    fn link(&mut self) -> CRYPT_KEY_PROV_INFO {
        CRYPT_KEY_PROV_INFO {
            pwszContainerName: self.key.as_mut_ptr(),
            pwszProvName: self.keeper.as_mut_ptr(),
            dwProvType: 0,
            dwFlags: 0,
            cProvParam: 0,
            rgProvParam: null_mut(),
            dwKeySpec: 0,
        }
    }
}

struct Handle(NCRYPT_HANDLE);

impl Drop for Handle {
    fn drop(&mut self) {
        // SAFETY: owned and valid by construction.
        unsafe { NCryptFreeObject(self.0) };
    }
}

fn check(status: i32) -> Result<()> {
    if status == 0 { Ok(()) } else { Err(Error::from_raw_os_error(status)) }
}

fn keeper() -> Result<Handle> {
    let mut keeper = 0;
    // SAFETY: the name is a constant, the result goes to a live variable.
    check(unsafe { NCryptOpenStorageProvider(&mut keeper, MS_KEY_STORAGE_PROVIDER, 0) })?;
    Ok(Handle(keeper))
}

fn open_key(keeper: &Handle, name: &str) -> Result<Handle> {
    let mut key: NCRYPT_KEY_HANDLE = 0;
    // SAFETY: a valid keeper, and a name that ends with a zero.
    check(unsafe { NCryptOpenKey(keeper.0, &mut key, os::wide(name).as_ptr(), 0, 0) })?;
    Ok(Handle(key))
}

/// The key with this name; a new one cannot be taken out of Windows again.
fn key(name: &str) -> Result<Handle> {
    let keeper = keeper()?;
    if let Ok(key) = open_key(&keeper, name) {
        return Ok(key);
    }
    let mut key: NCRYPT_KEY_HANDLE = 0;
    // SAFETY: as above; the handle is used only when it was made.
    unsafe {
        let name = os::wide(name);
        check(NCryptCreatePersistedKey(
            keeper.0,
            &mut key,
            NCRYPT_ECDSA_P256_ALGORITHM,
            name.as_ptr(),
            0,
            0,
        ))?;
        let key = Handle(key);
        check(NCryptFinalizeKey(key.0, 0))?;
        Ok(key)
    }
}

fn forget(name: &str) {
    if let Ok(key) = keeper().and_then(|keeper| open_key(&keeper, name)) {
        // SAFETY: a valid key. It frees the handle as well, when it works.
        if unsafe { NCryptDeleteKey(key.0, 0) } == 0 {
            std::mem::forget(key);
        }
    }
}

/// A certificate for ten years, with a key of this name.
fn create(key_name: &str) -> Result<CertContext> {
    const ECDSA_SHA256: &[u8] = b"1.2.840.10045.4.3.2\0";
    let key = key(key_name)?;
    let subject = os::wide("CN=RustyDash");
    let mut name = [0u8; 128];
    let mut length = name.len() as u32;
    // SAFETY: both texts end with a zero or are left out, and the length is
    // that of the buffer.
    let is_named = unsafe {
        CertStrToNameW(
            X509_ASN_ENCODING,
            subject.as_ptr(),
            3,
            null(),
            name.as_mut_ptr(),
            &mut length,
            null_mut(),
        )
    };
    if is_named == 0 {
        return Err(Error::last_os_error());
    }

    // For one server, with the name that phones may know this PC by.
    let host =
        super::trust::local_name().filter(|n| n.len() < 100).unwrap_or_else(|| "rustydash.local".into());
    let mut names = vec![0x30, host.len() as u8 + 2, 0x82, host.len() as u8];
    names.extend(host.as_bytes());
    let mut values: [(&[u8], Vec<u8>); 4] = [
        (b"2.5.29.17\0", names),
        // Not for other certificates; for signing; for servers.
        (b"2.5.29.19\0", vec![0x30, 0]),
        (b"2.5.29.15\0", vec![3, 2, 7, 0x80]),
        (b"2.5.29.37\0", vec![0x30, 10, 6, 8, 0x2B, 6, 1, 5, 5, 7, 3, 1]),
    ];
    let mut extensions: Vec<CERT_EXTENSION> = values
        .iter_mut()
        .map(|(id, value)| CERT_EXTENSION {
            pszObjId: id.as_ptr().cast_mut(),
            fCritical: 0,
            Value: CRYPT_INTEGER_BLOB { cbData: value.len() as u32, pbData: value.as_mut_ptr() },
        })
        .collect();
    let extensions =
        CERT_EXTENSIONS { cExtension: extensions.len() as u32, rgExtension: extensions.as_mut_ptr() };

    let mut from = SYSTEMTIME {
        wYear: 0,
        wMonth: 0,
        wDayOfWeek: 0,
        wDay: 0,
        wHour: 0,
        wMinute: 0,
        wSecond: 0,
        wMilliseconds: 0,
    };
    // SAFETY: writes to a live variable.
    unsafe { GetSystemTime(&mut from) };
    // Clocks differ, and the 29th of February is not in every year.
    from.wDay = from.wDay.min(28);
    (from.wHour, from.wMinute) = (0, 0);
    let to = SYSTEMTIME { wYear: from.wYear + 10, ..from };
    let mut names = Names::new(key_name);
    let link = names.link();
    let algorithm = CRYPT_ALGORITHM_IDENTIFIER {
        pszObjId: ECDSA_SHA256.as_ptr().cast_mut(),
        Parameters: CRYPT_INTEGER_BLOB { cbData: 0, pbData: null_mut() },
    };
    let subject = CRYPT_INTEGER_BLOB { cbData: length, pbData: name.as_mut_ptr() };
    // SAFETY: a valid key, and everything that is pointed to outlives the call,
    // which copies what it needs.
    let context = unsafe {
        CertCreateSelfSignCertificate(key.0, &subject, 0, &link, &algorithm, &from, &to, &extensions)
    };
    if context.is_null() {
        return Err(Error::last_os_error());
    }
    // SAFETY: a valid certificate that belongs to nobody else.
    Ok(unsafe { CertContext::from_ptr(context.cast()) })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_identity_stays_the_same() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("new").join("phone.key");
        Identity::load(&file).unwrap();
        let first = std::fs::read(&file).unwrap();
        Identity::load(&file).unwrap();
        assert_eq!(std::fs::read(&file).unwrap(), first);
        let name = String::from_utf8(first.split(|b| *b == b'\n').next().unwrap().to_vec()).unwrap();
        assert!(!String::from_utf8_lossy(&first).contains("PRIVATE"));
        // Without its key, the certificate is worth nothing.
        forget(&name);
        Identity::load(&file).unwrap();
        let second = std::fs::read(&file).unwrap();
        assert_ne!(second, first);
        forget(std::str::from_utf8(second.split(|b| *b == b'\n').next().unwrap()).unwrap());
        std::fs::write(&file, "nonsense").unwrap();
        Identity::load(&file).unwrap();
        let third = std::fs::read(&file).unwrap();
        forget(std::str::from_utf8(third.split(|b| *b == b'\n').next().unwrap()).unwrap());
    }
}
