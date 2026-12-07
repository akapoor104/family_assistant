//! PIN rules and hashing (DESIGN_SPEC section 3).
//!
//! A PIN is 4 to 8 digits. It is stored only as an Argon2id hash in the
//! PHC string format (`$argon2id$...`), with a fresh random salt. Hashing is
//! deliberately slow, so it runs off the async threads.

use std::sync::OnceLock;

use argon2::password_hash::phc::PasswordHash;
use argon2::{Argon2, PasswordHasher, PasswordVerifier};

use crate::ApiError;

/// Shortest and longest PIN, in digits.
pub(crate) const PIN_LEN: std::ops::RangeInclusive<usize> = 4..=8;

pub(crate) fn is_valid(pin: &str) -> bool {
    PIN_LEN.contains(&pin.len()) && pin.bytes().all(|b| b.is_ascii_digit())
}

fn hash_now(pin: &str) -> Result<String, argon2::password_hash::Error> {
    Ok(Argon2::default().hash_password(pin.as_bytes())?.to_string())
}

fn verify_now(pin: &str, hash: &str) -> bool {
    PasswordHash::new(hash).is_ok_and(|parsed| {
        Argon2::default()
            .verify_password(pin.as_bytes(), &parsed)
            .is_ok()
    })
}

/// Hashes a PIN for storage.
pub(crate) async fn hash(pin: String) -> Result<String, ApiError> {
    tokio::task::spawn_blocking(move || hash_now(&pin))
        .await
        .map_err(|e| {
            tracing::error!(error = %e, "PIN hashing task failed");
            ApiError::Internal
        })?
        .map_err(|e| {
            tracing::error!(error = %e, "PIN hashing failed");
            ApiError::Internal
        })
}

/// A hash that nothing matches, checked when there is no real one, so an
/// unknown profile takes as long to refuse as a wrong PIN.
fn decoy() -> &'static str {
    static DECOY: OnceLock<String> = OnceLock::new();
    DECOY.get_or_init(|| hash_now("00000000").unwrap_or_default())
}

/// Checks a PIN against a stored hash. With `None` (no such profile, or no
/// PIN set) it still does the work and answers false.
pub(crate) async fn verify(pin: String, stored: Option<String>) -> bool {
    tokio::task::spawn_blocking(move || match stored {
        Some(hash) => verify_now(&pin, &hash),
        None => {
            let _ = verify_now(&pin, decoy());
            false
        }
    })
    .await
    .unwrap_or(false)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pin_shape() {
        for ok in ["1234", "00000000", "987654"] {
            assert!(is_valid(ok), "{ok}");
        }
        for bad in ["", "123", "123456789", "12a4", "12 4", "１２３４", "-1234"] {
            assert!(!is_valid(bad), "{bad}");
        }
    }

    #[tokio::test]
    async fn hashes_are_argon2id_salted_and_verify() {
        let a = hash("4821".into()).await.unwrap();
        let b = hash("4821".into()).await.unwrap();
        assert!(a.starts_with("$argon2id$"), "{a}");
        assert_ne!(a, b, "fresh salt each time");
        assert!(!a.contains("4821"));
        assert!(verify("4821".into(), Some(a.clone())).await);
        assert!(!verify("4822".into(), Some(a)).await);
        assert!(!verify("4821".into(), None).await);
        assert!(!verify("4821".into(), Some("not a hash".into())).await);
    }
}
