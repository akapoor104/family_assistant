//! The master key file: exactly the 32 raw key bytes, readable by its owner
//! only (DECISIONS 52). `fa-server` reads it; this module creates it.

use std::fs::OpenOptions;
use std::io::{Read, Write as _};
use std::path::Path;

use anyhow::{Context, Result, bail};
use fa_store::{MASTER_KEY_LEN, MasterKey};
use zeroize::Zeroizing;

use crate::owner::Owner;

/// Creates the key file. Refuses to replace an existing one: losing the old
/// key would make every encrypted value unreadable.
pub fn write_new(path: &Path, key: &MasterKey, owner: Option<Owner>) -> Result<()> {
    if let Some(parent) = path.parent().filter(|p| !p.as_os_str().is_empty()) {
        crate::fsutil::create_private_dirs(parent, owner)?;
    }
    let mut options = OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let mut file = options.open(path).map_err(|e| {
        if e.kind() == std::io::ErrorKind::AlreadyExists {
            anyhow::anyhow!(
                "{} already exists; it is never replaced. Move it aside first if you really mean to",
                path.display()
            )
        } else {
            anyhow::Error::new(e).context(format!("creating {}", path.display()))
        }
    })?;
    file.write_all(key.as_bytes())
        .and_then(|()| file.sync_all())
        .with_context(|| format!("writing {}", path.display()))?;
    if let Some(owner) = owner {
        owner.apply(path)?;
    }
    Ok(())
}

/// Reads the key file, with the same checks as `fa-server`.
pub fn read(path: &Path) -> Result<MasterKey> {
    let mut file =
        std::fs::File::open(path).with_context(|| format!("opening {}", path.display()))?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        if file.metadata()?.permissions().mode() & 0o077 != 0 {
            bail!(
                "{} is accessible to other users; run `chmod 600` on it",
                path.display()
            );
        }
    }
    let mut buf = Zeroizing::new(Vec::with_capacity(MASTER_KEY_LEN + 1));
    Read::by_ref(&mut file)
        .take(MASTER_KEY_LEN as u64 + 1)
        .read_to_end(&mut buf)?;
    let Ok(bytes) = <[u8; MASTER_KEY_LEN]>::try_from(buf.as_slice()) else {
        bail!(
            "{} must hold exactly {MASTER_KEY_LEN} bytes",
            path.display()
        );
    };
    Ok(MasterKey::from_bytes(bytes))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn writes_a_private_file_and_reads_it_back() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("secrets/master.key");
        write_new(&path, &MasterKey::from_bytes([9; 32]), None).unwrap();
        assert_eq!(read(&path).unwrap().as_bytes(), &[9; 32]);
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = |p: &Path| std::fs::metadata(p).unwrap().permissions().mode() & 0o777;
            assert_eq!(mode(&path), 0o600);
            assert_eq!(mode(path.parent().unwrap()), 0o700);
        }
    }

    #[test]
    fn never_replaces_an_existing_key() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("master.key");
        write_new(&path, &MasterKey::from_bytes([1; 32]), None).unwrap();
        let err = write_new(&path, &MasterKey::from_bytes([2; 32]), None).unwrap_err();
        assert!(err.to_string().contains("never replaced"));
        assert_eq!(read(&path).unwrap().as_bytes(), &[1; 32]);
    }

    #[cfg(unix)]
    #[test]
    fn refuses_a_shared_or_short_file() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("master.key");
        std::fs::write(&path, [1; 31]).unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600)).unwrap();
        assert!(read(&path).unwrap_err().to_string().contains("exactly"));
        std::fs::write(&path, [1; 32]).unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o640)).unwrap();
        assert!(read(&path).unwrap_err().to_string().contains("chmod"));
    }
}
