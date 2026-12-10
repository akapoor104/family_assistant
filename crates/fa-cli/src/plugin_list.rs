//! `fa-cli plugin list`: what the image offers and what the host runs, side
//! by side. Read-only: it opens the database, reads the registry and the
//! family's on/off choices, and changes nothing.
//!
//! The image's set is `index.json` in the bundle folder (`/app/plugins` in
//! the image), written by `scripts/plugin-bundle.sh`:
//! `{"plugins":[{"id","version","name","contract","sha256"}]}`.

use std::collections::BTreeMap;
use std::path::Path;

use anyhow::{Context, Result, bail};
use fa_core::PluginId;
use fa_store::Store;
use serde::{Deserialize, Serialize};

use crate::archive::DB_FILE;
use crate::keyfile;

/// One plugin in a bundle's `index.json`.
#[derive(Debug, Clone, Deserialize, Serialize, PartialEq, Eq)]
pub struct Bundled {
    /// Plugin id.
    pub id: String,
    /// Version in the bundle.
    pub version: String,
    /// Display name.
    #[serde(default)]
    pub name: String,
    /// Contract version the manifest names.
    #[serde(default)]
    pub contract: String,
    /// SHA-256 of `plugin.wasm`, hex.
    #[serde(default)]
    pub sha256: String,
}

#[derive(Debug, Deserialize)]
struct Index {
    plugins: Vec<Bundled>,
}

/// Reads `<dir>/index.json`.
pub fn read_index(dir: &Path) -> Result<Vec<Bundled>> {
    let path = dir.join("index.json");
    let text = std::fs::read_to_string(&path)
        .with_context(|| format!("reading the bundle list {}", path.display()))?;
    let index: Index =
        serde_json::from_str(&text).with_context(|| format!("{} is not valid", path.display()))?;
    Ok(index.plugins)
}

/// One row of the list.
#[derive(Debug, Clone, Default, Serialize, PartialEq, Eq)]
pub struct Row {
    /// Plugin id.
    pub id: String,
    /// Display name, from the bundle or the live manifest.
    pub name: String,
    /// Version in the image's bundle.
    pub bundled: Option<String>,
    /// Live version.
    pub live: Option<String>,
    /// Versions waiting for an admin's approval.
    pub pending: Vec<String>,
    /// Versions that failed to install or migrate.
    pub failed: Vec<String>,
    /// Rollback target.
    pub previous: Option<String>,
    /// Whether the family has made it available (Settings, Plugins).
    pub available: bool,
    /// How many members or households have it on.
    pub on_for: usize,
    /// The image's version is copied into the data folder but the server has
    /// not registered it yet (it scans within a minute).
    pub copied: bool,
    /// What the admin can do next, in words.
    pub next: String,
}

/// Compares dotted numeric versions (`0.10.0` > `0.9.3`); anything after `-`
/// or `+` is ignored. `None` when either is not of that form.
pub fn newer(a: &str, b: &str) -> Option<bool> {
    fn parts(v: &str) -> Option<Vec<u64>> {
        v.split(['-', '+'])
            .next()?
            .split('.')
            .map(|p| p.parse().ok())
            .collect()
    }
    Some(parts(a)? > parts(b)?)
}

/// Builds the rows from the database and, if given, the bundle.
pub async fn rows(data_dir: &Path, key_file: &Path, bundle: Option<&Path>) -> Result<Vec<Row>> {
    let db = data_dir.join(DB_FILE);
    if !db.exists() {
        bail!(
            "no database at {}: check --data-dir (the server's data folder)",
            db.display()
        );
    }
    let bundled = match bundle {
        Some(dir) => read_index(dir)?,
        None => Vec::new(),
    };
    let key = keyfile::read(key_file)?;
    let store = Store::open(&db, &key)
        .await
        .context("opening the database with the master key")?;
    drop(key);
    let out = collect(&store, &bundled).await;
    store.close().await;
    let mut rows = out?;
    for row in &mut rows {
        mark_copied(row, data_dir);
    }
    Ok(rows)
}

/// Sets `copied` when the image's version sits in the data folder's plugin
/// directory but is neither live nor pending, and recomputes `next`.
fn mark_copied(row: &mut Row, data_dir: &Path) {
    let Some(version) = &row.bundled else { return };
    let known = row.live.as_ref() == Some(version) || row.pending.contains(version);
    row.copied = !known
        && data_dir
            .join("plugins")
            .join(&row.id)
            .join(version)
            .join("plugin.wasm")
            .is_file();
    row.next = next_step(row);
}

async fn collect(store: &Store, bundled: &[Bundled]) -> Result<Vec<Row>> {
    let mut rows: BTreeMap<String, Row> = BTreeMap::new();
    for b in bundled {
        let row = rows.entry(b.id.clone()).or_default();
        row.id.clone_from(&b.id);
        row.name.clone_from(&b.name);
        row.bundled = Some(b.version.clone());
    }
    let plugins = store.plugins();
    for p in plugins.all_installed().await? {
        let row = rows.entry(p.plugin.clone()).or_default();
        row.id.clone_from(&p.plugin);
        row.live = Some(p.active_version);
        row.previous = p.previous_version;
    }
    for v in plugins.versions(None).await? {
        let row = rows.entry(v.plugin.clone()).or_default();
        row.id.clone_from(&v.plugin);
        match v.state.as_str() {
            "pending" => row.pending.push(v.version),
            "failed" => row.failed.push(v.version),
            _ => {}
        }
        if row.name.is_empty()
            && let Ok(table) = v.manifest.parse::<toml::Table>()
            && let Some(name) = table.get("name").and_then(|n| n.as_str())
        {
            name.clone_into(&mut row.name);
        }
    }
    let enablement = store.enablement();
    for row in rows.values_mut() {
        if let Ok(id) = PluginId::parse(row.id.clone()) {
            row.available = enablement.is_available(&id).await?;
            row.on_for = enablement.subjects_of(&id).await?.len();
        }
        row.next = next_step(row);
    }
    Ok(rows.into_values().collect())
}

/// The one thing to do next for a row.
pub fn next_step(row: &Row) -> String {
    if !row.pending.is_empty() {
        return "approve in Settings, System".into();
    }
    if row.copied && row.bundled.as_ref().is_none_or(|b| !row.failed.contains(b)) {
        return "copied; the server picks it up within a minute".into();
    }
    match (&row.bundled, &row.live) {
        (Some(_), None) if row.failed.is_empty() => {
            "not installed: deploy/fa plugins install".into()
        }
        (Some(_), None) => "install failed: see Settings, System".into(),
        (Some(b), Some(l)) if newer(b, l) == Some(true) => {
            format!("{b} in the image: deploy/fa plugins install")
        }
        (Some(b), Some(l)) if newer(l, b) == Some(true) => {
            "newer than the image (installed by hand)".into()
        }
        (None, Some(_)) => "not in this image (installed by hand)".into(),
        _ if row.live.is_some() && !row.available => {
            "installed; off for the family (Settings, Plugins)".into()
        }
        _ => "up to date".into(),
    }
}

/// The rows as an aligned table.
pub fn table(rows: &[Row]) -> String {
    let dash = |v: &Option<String>| v.clone().unwrap_or_else(|| "-".into());
    let mut out = format!(
        "{:<24} {:<9} {:<9} {:<9} {:<7} {:<7} {}\n",
        "PLUGIN", "IMAGE", "LIVE", "PENDING", "FAMILY", "ON FOR", "NEXT"
    );
    for r in rows {
        let pending = if r.pending.is_empty() {
            "-".into()
        } else {
            r.pending.join(",")
        };
        out.push_str(&format!(
            "{:<24} {:<9} {:<9} {:<9} {:<7} {:<7} {}\n",
            r.id,
            dash(&r.bundled),
            dash(&r.live),
            pending,
            if r.available { "on" } else { "off" },
            r.on_for,
            r.next
        ));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn row(bundled: Option<&str>, live: Option<&str>) -> Row {
        Row {
            id: "car-care".into(),
            bundled: bundled.map(Into::into),
            live: live.map(Into::into),
            available: true,
            ..Row::default()
        }
    }

    #[test]
    fn versions_compare_by_number() {
        assert_eq!(newer("0.10.0", "0.9.3"), Some(true));
        assert_eq!(newer("0.1.0", "0.1.0"), Some(false));
        assert_eq!(newer("1.0.0-rc1", "0.9.0"), Some(true));
        assert_eq!(newer("x", "0.1.0"), None);
    }

    #[test]
    fn next_step_names_the_action() {
        assert!(next_step(&row(Some("0.1.0"), None)).starts_with("not installed"));
        assert!(next_step(&row(Some("0.2.0"), Some("0.1.0"))).starts_with("0.2.0 in the image"));
        assert!(next_step(&row(Some("0.1.0"), Some("0.2.0"))).starts_with("newer than"));
        assert!(next_step(&row(None, Some("0.1.0"))).starts_with("not in this image"));
        assert_eq!(next_step(&row(Some("0.1.0"), Some("0.1.0"))), "up to date");
        let mut off = row(Some("0.1.0"), Some("0.1.0"));
        off.available = false;
        assert!(next_step(&off).contains("off for the family"));
        let mut pending = row(Some("0.2.0"), Some("0.1.0"));
        pending.pending.push("0.2.0".into());
        assert_eq!(next_step(&pending), "approve in Settings, System");
        let mut copied = row(Some("0.1.0"), None);
        copied.copied = true;
        assert!(next_step(&copied).starts_with("copied"));
        copied.failed.push("0.1.0".into());
        assert!(next_step(&copied).starts_with("install failed"));
    }

    #[test]
    fn a_copied_version_waiting_for_the_server_is_not_offered_again() {
        let dir = tempfile::tempdir().unwrap();
        let mut r = row(Some("0.1.0"), None);
        r.id = "car-care".into();
        mark_copied(&mut r, dir.path());
        assert!(!r.copied);
        assert!(r.next.starts_with("not installed"));
        let folder = dir.path().join("plugins/car-care/0.1.0");
        std::fs::create_dir_all(&folder).unwrap();
        std::fs::write(folder.join("plugin.wasm"), b"\0asm").unwrap();
        mark_copied(&mut r, dir.path());
        assert!(r.copied);
        assert!(r.next.starts_with("copied"));
        // Once live, it is no longer "copied".
        r.live = Some("0.1.0".into());
        mark_copied(&mut r, dir.path());
        assert!(!r.copied);
    }

    #[test]
    fn the_index_reads() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(
            dir.path().join("index.json"),
            r#"{"plugins":[{"id":"car-care","version":"0.1.0","name":"Car care","contract":"0.1","sha256":"ab"}]}"#,
        )
        .unwrap();
        let list = read_index(dir.path()).unwrap();
        assert_eq!(list[0].id, "car-care");
        assert_eq!(list[0].version, "0.1.0");
    }
}
