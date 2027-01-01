//! What is written to the disk so that only this user of this PC can read it,
//! and passwords, which nobody can read again. All of it is done by Windows.

use std::ptr::{null, null_mut};

use windows_sys::Win32::Foundation::LocalFree;
use windows_sys::Win32::Security::Cryptography::{
    BCRYPT_AES_GCM_ALG_HANDLE, BCRYPT_AUTHENTICATED_CIPHER_MODE_INFO,
    BCRYPT_AUTHENTICATED_CIPHER_MODE_INFO_VERSION, BCRYPT_HMAC_SHA256_ALG_HANDLE, BCRYPT_KEY_HANDLE,
    BCryptDecrypt, BCryptDestroyKey, BCryptEncrypt, BCryptGenerateSymmetricKey, BCryptHash,
    CRYPT_INTEGER_BLOB, CRYPTPROTECT_UI_FORBIDDEN, CryptProtectData, CryptUnprotectData,
};

use crate::os;

const NONCE: usize = 12;
const TAG: usize = 16;

/// Something short, readable only while this user is logged on to this PC.
pub fn protect(data: &[u8]) -> Option<Vec<u8>> {
    shield(data, true)
}

pub fn unprotect(data: &[u8]) -> Option<Vec<u8>> {
    shield(data, false)
}

fn shield(data: &[u8], close: bool) -> Option<Vec<u8>> {
    let from =
        CRYPT_INTEGER_BLOB { cbData: u32::try_from(data.len()).ok()?, pbData: data.as_ptr().cast_mut() };
    let mut to = CRYPT_INTEGER_BLOB { cbData: 0, pbData: null_mut() };
    let quiet = CRYPTPROTECT_UI_FORBIDDEN;
    // SAFETY: `from` describes `data`, which is only read; `to` receives
    // memory that is ours, and is freed once it has been copied.
    unsafe {
        let is_done = if close {
            CryptProtectData(&from, null(), null(), null(), null(), quiet, &mut to)
        } else {
            CryptUnprotectData(&from, null_mut(), null(), null(), null(), quiet, &mut to)
        };
        if is_done == 0 || to.pbData.is_null() {
            return None;
        }
        let bytes = std::slice::from_raw_parts(to.pbData, to.cbData as usize).to_vec();
        LocalFree(to.pbData.cast());
        Some(bytes)
    }
}

/// A key for many things. AES-256-GCM: a changed byte is noticed, too.
pub struct Seal([u8; 32]);

struct Key(BCRYPT_KEY_HANDLE);

impl Drop for Key {
    fn drop(&mut self) {
        // SAFETY: owned and valid by construction.
        unsafe { BCryptDestroyKey(self.0) };
    }
}

impl Seal {
    pub fn new() -> Result<Self, String> {
        let mut key = [0; 32];
        os::random(&mut key)?;
        Ok(Self(key))
    }

    /// The key as it may be written down.
    pub fn save(&self) -> Option<Vec<u8>> {
        protect(&self.0)
    }

    /// Fails for another user, on another PC, or after somebody else has reset
    /// the password of this user.
    pub fn load(saved: &[u8]) -> Option<Self> {
        unprotect(saved)?.try_into().ok().map(Self)
    }

    fn key(&self) -> Option<Key> {
        let mut key = null_mut();
        // SAFETY: the algorithm is a predefined constant, the key has 32 bytes,
        // and Windows allocates the rest.
        let status = unsafe {
            BCryptGenerateSymmetricKey(
                BCRYPT_AES_GCM_ALG_HANDLE,
                &mut key,
                null_mut(),
                0,
                self.0.as_ptr(),
                32,
                0,
            )
        };
        (status == 0).then_some(Key(key))
    }

    /// A random number, the proof that nothing was changed, and the contents.
    pub fn close(&self, data: &[u8]) -> Option<Vec<u8>> {
        let mut out = vec![0; NONCE + TAG + data.len()];
        os::random(&mut out[..NONCE]).ok()?;
        let (head, body) = out.split_at_mut(NONCE + TAG);
        let (nonce, tag) = head.split_at_mut(NONCE);
        self.run(nonce, tag, data, body, true).then_some(out)
    }

    pub fn open(&self, sealed: &[u8]) -> Option<Vec<u8>> {
        let (head, body) = sealed.split_at_checked(NONCE + TAG)?;
        let (mut nonce, mut tag) = (head[..NONCE].to_vec(), head[NONCE..].to_vec());
        let mut out = vec![0; body.len()];
        self.run(&mut nonce, &mut tag, body, &mut out, false).then_some(out)
    }

    fn run(&self, nonce: &mut [u8], tag: &mut [u8], from: &[u8], to: &mut [u8], close: bool) -> bool {
        let (Some(key), Ok(length)) = (self.key(), u32::try_from(from.len())) else { return false };
        // SAFETY: all zeros are a valid value of this plain structure.
        let mut mode: BCRYPT_AUTHENTICATED_CIPHER_MODE_INFO = unsafe { std::mem::zeroed() };
        mode.cbSize = size_of::<BCRYPT_AUTHENTICATED_CIPHER_MODE_INFO>() as u32;
        mode.dwInfoVersion = BCRYPT_AUTHENTICATED_CIPHER_MODE_INFO_VERSION;
        (mode.pbNonce, mode.cbNonce) = (nonce.as_mut_ptr(), nonce.len() as u32);
        (mode.pbTag, mode.cbTag) = (tag.as_mut_ptr(), tag.len() as u32);
        let run = if close { BCryptEncrypt } else { BCryptDecrypt };
        let mut done = 0;
        // SAFETY: every length is that of its slice, and `to` is as long as
        // `from`, which this way of encrypting keeps.
        let status = unsafe {
            run(
                key.0,
                from.as_ptr(),
                length,
                (&raw const mode).cast(),
                null_mut(),
                0,
                to.as_mut_ptr(),
                length,
                &mut done,
                0,
            )
        };
        status == 0 && done == length
    }

    /// Always the same for the same text, and says nothing without the key.
    pub fn mark(&self, text: &str) -> i64 {
        let mut hash = [0; 32];
        // SAFETY: the lengths are those of the slices.
        unsafe {
            BCryptHash(
                BCRYPT_HMAC_SHA256_ALG_HANDLE,
                self.0.as_ptr(),
                32,
                text.as_ptr(),
                text.len() as u32,
                hash.as_mut_ptr(),
                32,
            );
        }
        i64::from_le_bytes(std::array::from_fn(|i| hash[i]))
    }
}

/// Slow on purpose: about a fifth of a second for every guess.
#[cfg(feature = "tool-phone")]
const ROUNDS: u64 = 300_000;

#[cfg(feature = "tool-phone")]
fn stretch(password: &str, salt: &[u8], rounds: u64) -> Option<[u8; 32]> {
    let mut out = [0; 32];
    // SAFETY: the lengths are those of the slices.
    let status = unsafe {
        windows_sys::Win32::Security::Cryptography::BCryptDeriveKeyPBKDF2(
            BCRYPT_HMAC_SHA256_ALG_HANDLE,
            password.as_ptr(),
            password.len() as u32,
            salt.as_ptr(),
            salt.len() as u32,
            rounds,
            out.as_mut_ptr(),
            32,
            0,
        )
    };
    (status == 0).then_some(out)
}

#[cfg(feature = "tool-phone")]
fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

/// A password as it may be written down: rounds, salt and result.
#[cfg(feature = "tool-phone")]
pub fn of_password(password: &str) -> Result<String, String> {
    let mut salt = [0; 16];
    os::random(&mut salt)?;
    let salt = hex(&salt);
    let result = stretch(password, salt.as_bytes(), ROUNDS).ok_or("Windows cannot protect the password")?;
    Ok(format!("{ROUNDS}:{salt}:{}", hex(&result)))
}

#[cfg(feature = "tool-phone")]
pub fn is_password(password: &str, known: &str) -> bool {
    let mut parts = known.split(':');
    let (Some(rounds), Some(salt), Some(result)) = (parts.next(), parts.next(), parts.next()) else {
        return false;
    };
    let Some(rounds) = rounds.parse().ok().filter(|r| (1..10_000_000).contains(r)) else { return false };
    let Some(given) = stretch(password, salt.as_bytes(), rounds).map(|r| hex(&r)) else { return false };
    given.len() == result.len() && given.bytes().zip(result.bytes()).fold(0, |d, (a, b)| d | (a ^ b)) == 0
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_key_opens_it() {
        let seal = Seal::new().unwrap();
        for text in ["", "سرّ", &"long ".repeat(50_000)] {
            let closed = seal.close(text.as_bytes()).unwrap();
            assert_ne!(closed, seal.close(text.as_bytes()).unwrap(), "never twice the same");
            assert_eq!(seal.open(&closed).unwrap(), text.as_bytes());
            assert_eq!(Seal::new().unwrap().open(&closed), None);
            for at in [0, NONCE, closed.len() - 1] {
                let mut changed = closed.clone();
                changed[at] ^= 1;
                assert_eq!(seal.open(&changed), None, "{at}");
            }
        }
        assert_eq!((seal.open(&[]), seal.open(&[0; 27])), (None, None));
        assert!(seal.mark("a") == seal.mark("a") && seal.mark("a") != seal.mark("b"));
        assert_ne!(seal.mark("a"), Seal::new().unwrap().mark("a"));
        let again = Seal::load(&seal.save().unwrap()).unwrap();
        assert_eq!(again.0, seal.0);
        assert!(!seal.save().unwrap().windows(8).any(|w| seal.0.starts_with(w)));
        assert!(Seal::load(b"nonsense").is_none());
    }

    #[cfg(feature = "tool-phone")]
    #[test]
    fn passwords() {
        // From RFC 7914.
        assert!(hex(&stretch("passwd", b"salt", 1).unwrap()).starts_with("55ac046e56e3089f"));
        let known = of_password("كلمة سر").unwrap();
        assert!(is_password("كلمة سر", &known) && !is_password("كلمة", &known) && !is_password("", &known));
        assert_ne!(known, of_password("كلمة سر").unwrap());
        for broken in ["", "1:2", "x:a:b", "0:a:b", "99999999999:a:b"] {
            assert!(!is_password("", broken), "{broken}");
        }
    }
}
