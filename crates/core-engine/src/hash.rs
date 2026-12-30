//! SHA-256 as Windows computes it.

use windows_sys::Win32::Security::Cryptography::{
    BCRYPT_HASH_HANDLE, BCRYPT_SHA256_ALG_HANDLE, BCryptCreateHash, BCryptDestroyHash, BCryptFinishHash,
    BCryptHashData,
};

pub type Digest = [u8; 32];

pub struct Sha256(BCRYPT_HASH_HANDLE);

impl Sha256 {
    pub fn new() -> Option<Self> {
        let mut hash = std::ptr::null_mut();
        let none = std::ptr::null_mut();
        // SAFETY: the algorithm is a predefined constant; Windows allocates.
        let status =
            unsafe { BCryptCreateHash(BCRYPT_SHA256_ALG_HANDLE, &mut hash, none, 0, std::ptr::null(), 0, 0) };
        (status == 0).then_some(Self(hash))
    }

    pub fn add(&mut self, data: &[u8]) -> bool {
        // SAFETY: the length describes `data`.
        unsafe { BCryptHashData(self.0, data.as_ptr(), data.len() as u32, 0) == 0 }
    }

    pub fn finish(self) -> Option<Digest> {
        let mut digest = Digest::default();
        // SAFETY: SHA-256 has 32 bytes.
        (unsafe { BCryptFinishHash(self.0, digest.as_mut_ptr(), 32, 0) } == 0).then_some(digest)
    }
}

impl Drop for Sha256 {
    fn drop(&mut self) {
        // SAFETY: owned and valid by construction.
        unsafe { BCryptDestroyHash(self.0) };
    }
}
