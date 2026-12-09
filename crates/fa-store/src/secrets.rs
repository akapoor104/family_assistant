//! The `secrets` table: API keys and Google tokens, encrypted under a key
//! derived from the master key. Plugins never see these (ARCHITECTURE
//! section 9); the host attaches them to allow-listed requests.

use fa_core::Timestamp;
use sqlx::SqlitePool;
use zeroize::Zeroizing;

use crate::crypto::FieldCipher;
use crate::{StoreError, time};

const MAX_NAME_LEN: usize = 128;

/// Secret names are 1 to 128 characters of lowercase ASCII letters, digits,
/// `.`, `_`, `-` and `:`, for example `google.refresh:m_parent1`.
fn check_name(name: &str) -> Result<(), StoreError> {
    if name.is_empty() {
        return Err(StoreError::InvalidSecretName("empty"));
    }
    if name.len() > MAX_NAME_LEN {
        return Err(StoreError::InvalidSecretName("too long"));
    }
    if !name
        .bytes()
        .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b"._-:".contains(&b))
    {
        return Err(StoreError::InvalidSecretName(
            "only lowercase ASCII letters, digits, '.', '_', '-' and ':' are allowed",
        ));
    }
    Ok(())
}

/// The associated data binds each ciphertext to its row.
pub(crate) fn aad(name: &str) -> Vec<u8> {
    [b"fa-store/secrets/".as_slice(), name.as_bytes()].concat()
}

/// Access to the `secrets` table.
pub struct Secrets<'a> {
    pool: &'a SqlitePool,
    cipher: &'a FieldCipher,
}

impl<'a> Secrets<'a> {
    pub(crate) fn new(pool: &'a SqlitePool, cipher: &'a FieldCipher) -> Self {
        Self { pool, cipher }
    }

    /// Stores or replaces a secret.
    pub async fn put(&self, name: &str, value: &[u8], now: Timestamp) -> Result<(), StoreError> {
        check_name(name)?;
        let sealed = self.cipher.seal(value, &aad(name))?;
        let now_db = time::to_db(&now);
        sqlx::query(
            "INSERT INTO secrets (name, ciphertext, created_at, updated_at) VALUES (?, ?, ?, ?)
             ON CONFLICT (name) DO UPDATE SET ciphertext = excluded.ciphertext, updated_at = excluded.updated_at",
        )
        .bind(name)
        .bind(sealed)
        .bind(&now_db)
        .bind(&now_db)
        .execute(self.pool)
        .await?;
        Ok(())
    }

    /// Reads and decrypts a secret. The returned buffer is zeroed on drop.
    pub async fn get(&self, name: &str) -> Result<Option<Zeroizing<Vec<u8>>>, StoreError> {
        check_name(name)?;
        let row: Option<(Vec<u8>,)> =
            sqlx::query_as("SELECT ciphertext FROM secrets WHERE name = ?")
                .bind(name)
                .fetch_optional(self.pool)
                .await?;
        row.map(|(sealed,)| self.cipher.open(&sealed, &aad(name)))
            .transpose()
    }

    /// Deletes a secret. Returns false if it did not exist.
    pub async fn delete(&self, name: &str) -> Result<bool, StoreError> {
        check_name(name)?;
        let done = sqlx::query("DELETE FROM secrets WHERE name = ?")
            .bind(name)
            .execute(self.pool)
            .await?;
        Ok(done.rows_affected() == 1)
    }

    /// Names of all stored secrets, sorted. Values are not read.
    pub async fn names(&self) -> Result<Vec<String>, StoreError> {
        let rows: Vec<(String,)> = sqlx::query_as("SELECT name FROM secrets ORDER BY name")
            .fetch_all(self.pool)
            .await?;
        Ok(rows.into_iter().map(|(n,)| n).collect())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::members::tests::at;
    use crate::{MasterKey, Store};

    const VALUE: &[u8] = b"fake-refresh-token-for-tests";

    #[tokio::test]
    async fn encrypted_secret_round_trip() {
        let store = Store::open_in_memory(&MasterKey::from_bytes([9; 32]))
            .await
            .unwrap();
        let now = at("2026-12-06T10:00:00Z");
        store
            .secrets()
            .put("google.refresh:m_parent1", VALUE, now)
            .await
            .unwrap();
        let got = store
            .secrets()
            .get("google.refresh:m_parent1")
            .await
            .unwrap()
            .unwrap();
        assert_eq!(got.as_slice(), VALUE);

        // At rest the value is ciphertext, not the plaintext.
        let (raw,): (Vec<u8>,) = sqlx::query_as("SELECT ciphertext FROM secrets")
            .fetch_one(store.pool())
            .await
            .unwrap();
        assert!(!raw.windows(VALUE.len()).any(|w| w == VALUE));

        store
            .secrets()
            .put("google.refresh:m_parent1", b"rotated", now)
            .await
            .unwrap();
        let got = store
            .secrets()
            .get("google.refresh:m_parent1")
            .await
            .unwrap()
            .unwrap();
        assert_eq!(got.as_slice(), b"rotated");

        assert_eq!(
            store.secrets().names().await.unwrap(),
            ["google.refresh:m_parent1"]
        );
        assert!(
            store
                .secrets()
                .delete("google.refresh:m_parent1")
                .await
                .unwrap()
        );
        assert!(
            store
                .secrets()
                .get("google.refresh:m_parent1")
                .await
                .unwrap()
                .is_none()
        );
        assert!(
            !store
                .secrets()
                .delete("google.refresh:m_parent1")
                .await
                .unwrap()
        );
    }

    #[tokio::test]
    async fn persisted_secret_needs_the_same_master_key() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("fa.db");
        let now = at("2026-12-06T10:00:00Z");
        let store = Store::open(&path, &MasterKey::from_bytes([9; 32]))
            .await
            .unwrap();
        store
            .secrets()
            .put("llm.api-key", VALUE, now)
            .await
            .unwrap();
        store.close().await;

        let same = Store::open(&path, &MasterKey::from_bytes([9; 32]))
            .await
            .unwrap();
        assert_eq!(
            same.secrets()
                .get("llm.api-key")
                .await
                .unwrap()
                .unwrap()
                .as_slice(),
            VALUE
        );
        same.close().await;

        let other = Store::open(&path, &MasterKey::from_bytes([10; 32]))
            .await
            .unwrap();
        let err = other.secrets().get("llm.api-key").await.unwrap_err();
        assert!(matches!(err, StoreError::Crypto), "{err:?}");
    }

    #[tokio::test]
    async fn ciphertext_moved_to_another_name_fails() {
        let store = Store::open_in_memory(&MasterKey::from_bytes([9; 32]))
            .await
            .unwrap();
        let now = at("2026-12-06T10:00:00Z");
        store.secrets().put("a", VALUE, now).await.unwrap();
        store.secrets().put("b", b"other", now).await.unwrap();
        sqlx::query("UPDATE secrets SET ciphertext = (SELECT ciphertext FROM secrets WHERE name = 'a') WHERE name = 'b'")
            .execute(store.pool())
            .await
            .unwrap();
        assert!(matches!(
            store.secrets().get("b").await,
            Err(StoreError::Crypto)
        ));
    }

    #[tokio::test]
    async fn invalid_names_are_refused() {
        let store = Store::open_in_memory(&MasterKey::from_bytes([9; 32]))
            .await
            .unwrap();
        let now = at("2026-12-06T10:00:00Z");
        for bad in ["", "Upper", "has space", &"x".repeat(129)] {
            assert!(matches!(
                store.secrets().put(bad, VALUE, now).await,
                Err(StoreError::InvalidSecretName(_))
            ));
        }
    }
}
