//! `--owner UID:GID`: who restored and created files should belong to.
//!
//! `fa-cli` runs as root in the deployment wrapper, while the server runs as
//! `FA_UID:FA_GID` and must own its data and key file.

use std::path::Path;
use std::str::FromStr;

use anyhow::{Context, Result};

/// A numeric user and group.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Owner {
    pub uid: u32,
    pub gid: u32,
}

impl FromStr for Owner {
    type Err = String;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        let (uid, gid) = s.split_once(':').ok_or("expected UID:GID")?;
        let num = |v: &str| v.parse::<u32>().map_err(|_| format!("not a number: {v:?}"));
        Ok(Self {
            uid: num(uid)?,
            gid: num(gid)?,
        })
    }
}

impl Owner {
    /// Changes the owner of `path` (not following a symlink).
    pub fn apply(self, path: &Path) -> Result<()> {
        #[cfg(unix)]
        {
            std::os::unix::fs::lchown(path, Some(self.uid), Some(self.gid))
                .with_context(|| format!("changing the owner of {}", path.display()))
        }
        #[cfg(not(unix))]
        {
            let _ = path;
            anyhow::bail!("--owner is only supported on Unix")
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_uid_and_gid() {
        assert_eq!(
            "10001:10002".parse::<Owner>().unwrap(),
            Owner {
                uid: 10001,
                gid: 10002
            }
        );
        assert!("10001".parse::<Owner>().is_err());
        assert!("a:1".parse::<Owner>().is_err());
        assert!("1:-1".parse::<Owner>().is_err());
    }
}
