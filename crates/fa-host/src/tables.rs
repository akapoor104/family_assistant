//! Decision tables of one loaded plugin version (`decide.rules`).
//!
//! A table is `assets/<name>.json` in the version's folder. It is read,
//! checked and compiled the first time a call asks for it and kept for the
//! life of the loaded version, so the cache key is (plugin, version, table)
//! (DECISIONS 373). Evaluation itself is `fa_gateway::rules`.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
#[cfg(test)]
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

use fa_gateway::rules::{MAX_TABLE_BYTES, RulesError, Table};

/// Longest table name.
const MAX_NAME: usize = 64;

/// The tables of one loaded plugin version.
pub(crate) struct TableSet {
    /// The version's folder; `None` when it was loaded from memory.
    dir: Option<PathBuf>,
    cache: Mutex<HashMap<String, Arc<Table>>>,
    #[cfg(test)]
    reads: AtomicUsize,
}

impl TableSet {
    pub fn new(dir: Option<PathBuf>) -> Self {
        Self {
            dir,
            cache: Mutex::new(HashMap::new()),
            #[cfg(test)]
            reads: AtomicUsize::new(0),
        }
    }

    /// The compiled table `name`, reading it on first use.
    pub fn get(&self, name: &str) -> Result<Arc<Table>, RulesError> {
        check_name(name)?;
        if let Some(t) = self
            .cache
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .get(name)
        {
            return Ok(Arc::clone(t));
        }
        let dir = self
            .dir
            .as_deref()
            .ok_or_else(|| RulesError::Invalid("this plugin has no assets folder".to_owned()))?;
        let text = read_table(dir, name)?;
        #[cfg(test)]
        self.reads.fetch_add(1, Ordering::SeqCst);
        let table = Arc::new(Table::compile(&text)?);
        self.cache
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .insert(name.to_owned(), Arc::clone(&table));
        Ok(table)
    }

    /// The text of `assets/<name>.json`, for `packs.get`. Not cached: a
    /// plugin reads its pack once per call at most.
    pub fn read_text(&self, name: &str) -> Result<String, RulesError> {
        check_name(name)?;
        let dir = self
            .dir
            .as_deref()
            .ok_or_else(|| RulesError::Invalid("this plugin has no assets folder".to_owned()))?;
        read_table(dir, name)
    }

    #[cfg(test)]
    fn reads(&self) -> usize {
        self.reads.load(Ordering::SeqCst)
    }
}

/// `^[a-z0-9][a-z0-9_-]{0,63}$`.
fn check_name(name: &str) -> Result<(), RulesError> {
    let mut chars = name.chars();
    let ok = name.len() <= MAX_NAME
        && chars
            .next()
            .is_some_and(|c| c.is_ascii_lowercase() || c.is_ascii_digit())
        && chars.all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_' || c == '-');
    if ok {
        Ok(())
    } else {
        Err(RulesError::Invalid(
            "table name must be lowercase letters, digits, - or _, 1 to 64 characters".to_owned(),
        ))
    }
}

/// Reads `<dir>/assets/<name>.json`, refusing anything that resolves outside
/// the assets folder (a symlink) or is not a plain file under the size limit.
fn read_table(dir: &Path, name: &str) -> Result<String, RulesError> {
    let missing = || RulesError::Invalid(format!("there is no table named {name}"));
    let base = std::fs::canonicalize(dir).map_err(|_| missing())?;
    let assets = std::fs::canonicalize(base.join("assets")).map_err(|_| missing())?;
    if assets != base.join("assets") {
        return Err(missing());
    }
    let file = std::fs::canonicalize(assets.join(format!("{name}.json"))).map_err(|_| missing())?;
    if file.parent() != Some(assets.as_path()) {
        return Err(missing());
    }
    let meta = std::fs::metadata(&file).map_err(|_| missing())?;
    if !meta.is_file() {
        return Err(missing());
    }
    if meta.len() > MAX_TABLE_BYTES as u64 {
        return Err(RulesError::TooLarge("the table"));
    }
    std::fs::read_to_string(&file)
        .map_err(|_| RulesError::Invalid(format!("table {name} cannot be read")))
}

#[cfg(test)]
mod tests {
    use super::*;

    const TABLE: &str = r#"{"nodes":[{"id":"i","type":"inputNode"},
      {"id":"t","type":"decisionTableNode","content":{"hitPolicy":"first",
        "inputs":[{"id":"x","field":"x"}],"outputs":[{"id":"y","field":"y"}],
        "rules":[{"x":"> 1","y":"\"big\""}]}},{"id":"o","type":"outputNode"}]}"#;

    fn set() -> (tempfile::TempDir, TableSet) {
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir(dir.path().join("assets")).unwrap();
        std::fs::write(dir.path().join("assets/size.json"), TABLE).unwrap();
        std::fs::write(dir.path().join("assets/broken.json"), "{").unwrap();
        let set = TableSet::new(Some(dir.path().to_owned()));
        (dir, set)
    }

    #[test]
    fn names_are_checked() {
        for ok in ["a", "size", "a-b_c", "0x", &"a".repeat(64)] {
            assert!(check_name(ok).is_ok(), "{ok}");
        }
        for bad in [
            "",
            "../x",
            "a/b",
            "A",
            "Size",
            "-a",
            "_a",
            "a.json",
            "a b",
            "é",
            ".hidden",
            "a\0",
            &"a".repeat(65),
        ] {
            assert!(check_name(bad).is_err(), "{bad:?}");
        }
    }

    #[test]
    fn tables_are_read_once_and_cached() {
        let (dir, set) = set();
        let a = set.get("size").unwrap();
        assert_eq!(
            a.evaluate(&serde_json::json!({ "x": 2 })).unwrap()["y"],
            "big"
        );
        let b = set.get("size").unwrap();
        assert!(Arc::ptr_eq(&a, &b));
        assert_eq!(set.reads(), 1);
        // Later changes to the file are not seen: a version is immutable.
        std::fs::write(dir.path().join("assets/size.json"), "{").unwrap();
        assert!(set.get("size").is_ok());
        assert_eq!(set.reads(), 1);
    }

    #[test]
    fn missing_broken_and_no_folder_are_invalid() {
        let (_dir, set) = set();
        assert!(matches!(set.get("nope"), Err(RulesError::Invalid(_))));
        assert!(matches!(set.get("broken"), Err(RulesError::Invalid(_))));
        let none = TableSet::new(None);
        assert!(matches!(none.get("size"), Err(RulesError::Invalid(_))));
    }

    #[cfg(unix)]
    #[test]
    fn links_out_of_the_assets_folder_are_refused() {
        let (dir, set) = set();
        let outside = tempfile::tempdir().unwrap();
        std::fs::write(outside.path().join("secret.json"), TABLE).unwrap();
        std::os::unix::fs::symlink(
            outside.path().join("secret.json"),
            dir.path().join("assets/leak.json"),
        )
        .unwrap();
        assert!(set.get("leak").is_err());
        // A linked assets folder is refused too.
        let other = tempfile::tempdir().unwrap();
        std::fs::create_dir(other.path().join("assets")).unwrap();
        std::fs::write(other.path().join("assets/size.json"), TABLE).unwrap();
        let linked = other.path().join("v");
        std::fs::create_dir(&linked).unwrap();
        std::os::unix::fs::symlink(other.path().join("assets"), linked.join("assets")).unwrap();
        assert!(TableSet::new(Some(linked)).get("size").is_err());
    }
}
