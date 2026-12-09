//! `fa-cli prune [--dry-run]`: the daily housekeeping, by hand (ARCHITECTURE
//! section 14). The server runs the same pruning once a day; this is for
//! checking what it would remove or for a stopped server.

use std::path::Path;

use anyhow::{Context, Result, bail};
use fa_core::Timestamp;
use fa_store::Store;
use fa_store::housekeeping::{self, PruneReport};

use crate::archive::DB_FILE;
use crate::keyfile;

/// Prunes (or counts, with `dry_run`) as of `now`.
pub async fn run(
    data_dir: &Path,
    key_file: &Path,
    now: Timestamp,
    dry_run: bool,
) -> Result<PruneReport> {
    let db = data_dir.join(DB_FILE);
    if !db.exists() {
        bail!(
            "no database at {}: check --data-dir (the server's data folder)",
            db.display()
        );
    }
    let key = keyfile::read(key_file)?;
    let store = Store::open(&db, &key)
        .await
        .context("opening the database with the master key")?;
    drop(key);
    let report = housekeeping::prune_all(&store, now, dry_run).await;
    store.close().await;
    Ok(report?)
}

/// The report as lines for the admin.
#[must_use]
pub fn lines(r: &PruneReport, dry_run: bool) -> Vec<String> {
    let verb = if dry_run { "would remove" } else { "removed" };
    let rows = [
        ("finished events (with their deliveries)", r.events),
        ("failed delivery records", r.delivery_failures),
        ("decision jobs already delivered", r.decide_jobs),
        ("read or archived inbox items", r.notifications),
        ("expired sessions", r.sessions),
        ("expired hub enrol codes", r.hub_codes),
        ("expired cached AI answers", r.ai_cache),
        ("plugin failure records", r.plugin_failures),
        ("audit entries older than two years", r.audit),
    ];
    let mut out: Vec<String> = rows
        .iter()
        .map(|(what, n)| format!("{verb} {n} {what}"))
        .collect();
    out.push(format!("{verb} {} rows in all", r.total()));
    out
}
