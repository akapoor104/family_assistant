//! Field encryption.
//!
//! A 32-byte master key lives in a file outside the database and outside
//! backups (ARCHITECTURE section 14). Each use of encryption derives its own
//! key from it with HKDF-SHA256, so a key for one purpose never decrypts
//! another's data.
//!
//! Sealed values are `[format version][24-byte nonce][ciphertext and tag]`,
//! encrypted with XChaCha20-Poly1305. The random 192-bit nonce makes reuse
//! negligible without a counter. Callers pass associated data naming where the
//! value lives (for example the secret's name), so a ciphertext copied to
//! another row fails to open.

use chacha20poly1305::aead::{Aead, KeyInit, Payload};
use chacha20poly1305::{XChaCha20Poly1305, XNonce};
use hkdf::Hkdf;
use sha2::Sha256;
use zeroize::{Zeroize, Zeroizing};

use crate::StoreError;

/// Length of the master key in bytes.
pub const MASTER_KEY_LEN: usize = 32;

const FORMAT_V1: u8 = 1;
const NONCE_LEN: usize = 24;
const TAG_LEN: usize = 16;

/// The master key. Zeroed on drop and never printed.
pub struct MasterKey([u8; MASTER_KEY_LEN]);

impl MasterKey {
    /// Wraps existing key bytes, for example read from the key file.
    #[must_use]
    pub fn from_bytes(bytes: [u8; MASTER_KEY_LEN]) -> Self {
        Self(bytes)
    }

    /// Generates a new random key from the operating system.
    pub fn generate() -> Result<Self, StoreError> {
        let mut bytes = [0u8; MASTER_KEY_LEN];
        getrandom::fill(&mut bytes).map_err(|_| StoreError::Random)?;
        Ok(Self(bytes))
    }

    /// The raw key bytes, for writing the key file and the recovery sheet.
    #[must_use]
    pub fn as_bytes(&self) -> &[u8; MASTER_KEY_LEN] {
        &self.0
    }

    /// Derives the cipher for one purpose. `purpose` must be a fixed string
    /// unique to that use, such as `"secrets"`.
    pub(crate) fn cipher(&self, purpose: &str) -> FieldCipher {
        let hk = Hkdf::<Sha256>::new(None, &self.0);
        let mut key = Zeroizing::new([0u8; 32]);
        let info = format!("fa-store field key v1 {purpose}");
        hk.expand(info.as_bytes(), key.as_mut())
            .expect("32 bytes is a valid HKDF-SHA256 output length");
        FieldCipher {
            aead: XChaCha20Poly1305::new(&(*key).into()),
        }
    }
}

impl Drop for MasterKey {
    fn drop(&mut self) {
        self.0.zeroize();
    }
}

impl std::fmt::Debug for MasterKey {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("MasterKey(..)")
    }
}

/// Authenticated encryption under a key derived for one purpose.
pub(crate) struct FieldCipher {
    aead: XChaCha20Poly1305,
}

impl FieldCipher {
    /// Encrypts `plaintext`, binding it to `aad`.
    pub(crate) fn seal(&self, plaintext: &[u8], aad: &[u8]) -> Result<Vec<u8>, StoreError> {
        let mut nonce = [0u8; NONCE_LEN];
        getrandom::fill(&mut nonce).map_err(|_| StoreError::Random)?;
        let ciphertext = self
            .aead
            .encrypt(
                &XNonce::from(nonce),
                Payload {
                    msg: plaintext,
                    aad,
                },
            )
            .map_err(|_| StoreError::Crypto)?;
        let mut out = Vec::with_capacity(1 + NONCE_LEN + ciphertext.len());
        out.push(FORMAT_V1);
        out.extend_from_slice(&nonce);
        out.extend_from_slice(&ciphertext);
        Ok(out)
    }

    /// Decrypts a value from [`FieldCipher::seal`]. Fails if the key, the
    /// associated data or any byte differs.
    pub(crate) fn open(&self, sealed: &[u8], aad: &[u8]) -> Result<Zeroizing<Vec<u8>>, StoreError> {
        if sealed.len() < 1 + NONCE_LEN + TAG_LEN {
            return Err(StoreError::Crypto);
        }
        let (version, rest) = sealed.split_at(1);
        if version[0] != FORMAT_V1 {
            return Err(StoreError::Crypto);
        }
        let (nonce, ciphertext) = rest.split_at(NONCE_LEN);
        let nonce: [u8; NONCE_LEN] = nonce.try_into().map_err(|_| StoreError::Crypto)?;
        self.aead
            .decrypt(
                &XNonce::from(nonce),
                Payload {
                    msg: ciphertext,
                    aad,
                },
            )
            .map(Zeroizing::new)
            .map_err(|_| StoreError::Crypto)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn key(byte: u8) -> MasterKey {
        MasterKey::from_bytes([byte; MASTER_KEY_LEN])
    }

    #[test]
    fn seal_open_round_trip() {
        let c = key(7).cipher("test");
        let sealed = c.seal(b"hello", b"row-1").unwrap();
        assert_eq!(sealed[0], FORMAT_V1);
        assert_eq!(sealed.len(), 1 + NONCE_LEN + 5 + TAG_LEN);
        assert_eq!(&*c.open(&sealed, b"row-1").unwrap(), b"hello");
    }

    #[test]
    fn nonces_differ_between_seals() {
        let c = key(7).cipher("test");
        assert_ne!(c.seal(b"x", b"").unwrap(), c.seal(b"x", b"").unwrap());
    }

    #[test]
    fn wrong_key_purpose_aad_or_byte_fails() {
        let c = key(7).cipher("test");
        let sealed = c.seal(b"hello", b"row-1").unwrap();
        assert!(key(8).cipher("test").open(&sealed, b"row-1").is_err());
        assert!(key(7).cipher("other").open(&sealed, b"row-1").is_err());
        assert!(c.open(&sealed, b"row-2").is_err());
        let mut flipped = sealed.clone();
        *flipped.last_mut().unwrap() ^= 1;
        assert!(c.open(&flipped, b"row-1").is_err());
        let mut versioned = sealed;
        versioned[0] = 2;
        assert!(c.open(&versioned, b"row-1").is_err());
        assert!(c.open(&[FORMAT_V1; 10], b"row-1").is_err());
    }

    #[test]
    fn master_key_debug_hides_bytes() {
        assert_eq!(format!("{:?}", key(7)), "MasterKey(..)");
    }

    #[test]
    fn generated_keys_differ() {
        assert_ne!(
            MasterKey::generate().unwrap().as_bytes(),
            MasterKey::generate().unwrap().as_bytes()
        );
    }
}
