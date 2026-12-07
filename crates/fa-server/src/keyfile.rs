//! Reading the master key file at start-up.
//!
//! The file holds exactly the 32 raw key bytes. It must sit outside the data
//! folder (so it is not in backups) and, on Unix, be readable by its owner
//! only. Creating it, printing it on the recovery sheet and rotating it are
//! `fa-cli` work (WP-0.7); this module only reads it.

use std::io::Read;
use std::path::Path;

use fa_store::{MASTER_KEY_LEN, MasterKey};
use thiserror::Error;
use zeroize::Zeroizing;

/// Why the key file could not be used.
#[derive(Debug, Error)]
pub enum KeyFileError {
    /// The file could not be opened or read.
    #[error("cannot read master key file: {0}")]
    Io(#[from] std::io::Error),
    /// The file is not exactly 32 bytes.
    #[error("master key file must hold exactly {MASTER_KEY_LEN} bytes")]
    Length,
    /// Group or others may read or write it.
    #[error("master key file is accessible to other users; run `chmod 600` on it")]
    Permissions,
}

/// Reads the master key from `path`.
pub fn read_master_key(path: &Path) -> Result<MasterKey, KeyFileError> {
    let mut file = std::fs::File::open(path)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        if file.metadata()?.permissions().mode() & 0o077 != 0 {
            return Err(KeyFileError::Permissions);
        }
    }
    let mut buf = Zeroizing::new(Vec::with_capacity(MASTER_KEY_LEN + 1));
    file.by_ref()
        .take(MASTER_KEY_LEN as u64 + 1)
        .read_to_end(&mut buf)?;
    let bytes: [u8; MASTER_KEY_LEN] = buf
        .as_slice()
        .try_into()
        .map_err(|_| KeyFileError::Length)?;
    Ok(MasterKey::from_bytes(bytes))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn write(dir: &Path, bytes: &[u8], mode: u32) -> std::path::PathBuf {
        let path = dir.join("master.key");
        std::fs::write(&path, bytes).unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&path, std::fs::Permissions::from_mode(mode)).unwrap();
        }
        #[cfg(not(unix))]
        let _ = mode;
        path
    }

    #[test]
    fn reads_a_private_32_byte_file() {
        let dir = tempfile::tempdir().unwrap();
        let key = read_master_key(&write(dir.path(), &[7; 32], 0o600)).unwrap();
        assert_eq!(key.as_bytes(), &[7; 32]);
    }

    #[test]
    fn refuses_wrong_length_and_missing_file() {
        let dir = tempfile::tempdir().unwrap();
        assert!(matches!(
            read_master_key(&write(dir.path(), &[7; 31], 0o600)),
            Err(KeyFileError::Length)
        ));
        assert!(matches!(
            read_master_key(&write(dir.path(), &[7; 33], 0o600)),
            Err(KeyFileError::Length)
        ));
        assert!(matches!(
            read_master_key(&dir.path().join("absent")),
            Err(KeyFileError::Io(_))
        ));
    }

    #[cfg(unix)]
    #[test]
    fn refuses_a_file_others_can_read() {
        let dir = tempfile::tempdir().unwrap();
        assert!(matches!(
            read_master_key(&write(dir.path(), &[7; 32], 0o644)),
            Err(KeyFileError::Permissions)
        ));
    }
}
