//! `fa-cli member export` and `member delete`: one member's data out of, and
//! out of, the family's database (DESIGN_SPEC section 10).
//!
//! Like `admin grant` these work straight on the database, so they need the
//! data folder and the master key file and nothing from the running server.
//! The audit entry they write has no actor: it is the console.

use std::io::{BufRead, Write};
use std::path::Path;

use anyhow::{Context, Result, bail};
use fa_core::MemberId;
use fa_store::{DeleteSummary, ExportSummary, LAST_ADMIN, Store, StoreError};

use crate::archive::DB_FILE;
use crate::fsutil;
use crate::keyfile;
use crate::owner::Owner;

/// Shown before an export is written and after it is done.
pub const EXPORT_WARNING: &str = "the archive is NOT encrypted and holds this member's sensitive data \
(health, money, task titles, attachments) in plain text: keep it private and delete it when done";

/// Shown with the deletion prompt, and printed after it.
pub const BACKUP_NOTE: &str = "backups made before now still hold this data until they expire \
(up to 12 months for monthly backups); deleting does not change them";

async fn open(data_dir: &Path, key_file: &Path) -> Result<Store> {
    let db = data_dir.join(DB_FILE);
    if !db.exists() {
        bail!(
            "no database at {}: check --data-dir (the server's data folder)",
            db.display()
        );
    }
    let key = keyfile::read(key_file)?;
    Store::open(&db, &key)
        .await
        .context("opening the database with the master key")
}

fn member_id(text: &str) -> Result<MemberId> {
    MemberId::parse(text.trim()).map_err(|_| anyhow::anyhow!("{text:?} is not a member id (m_...)"))
}

/// Writes the archive for `member` to a new file at `out` (mode 600).
/// Nothing is left behind when it fails.
pub async fn export(
    store: &Store,
    member: &MemberId,
    out: &Path,
    owner: Option<Owner>,
) -> Result<ExportSummary> {
    let file = fsutil::create_private_file(out)?;
    let result = store
        .export_member(member, None, chrono::Utc::now().fixed_offset(), &file)
        .await;
    match result {
        Ok(summary) => {
            file.sync_all()
                .with_context(|| format!("writing {}", out.display()))?;
            if let Some(owner) = owner {
                owner.apply(out)?;
            }
            Ok(summary)
        }
        Err(e) => {
            drop(file);
            let _ = std::fs::remove_file(out);
            Err(match e {
                StoreError::NotFound => anyhow::anyhow!("no member {member}"),
                other => other.into(),
            })
        }
    }
}

/// How the admin confirms a deletion.
pub enum Confirm {
    /// `--confirm <member-id>`: the id must match.
    Id(String),
    /// Ask on `prompt`, read a line from `input`: it must be the member's
    /// display name.
    Name,
}

/// Deletes `member` after the confirmation matches.
pub async fn delete<R: BufRead, E: Write>(
    store: &Store,
    member: &MemberId,
    confirm: Confirm,
    input: &mut R,
    prompt: &mut E,
) -> Result<DeleteSummary> {
    let Some(profile) = store.members().get(member).await? else {
        bail!("no member {member}");
    };
    match confirm {
        Confirm::Id(given) => {
            if given.trim() != member.as_str() {
                bail!("--confirm must repeat the member id {member}; nothing was deleted");
            }
        }
        Confirm::Name => {
            writeln!(
                prompt,
                "This permanently deletes {} ({member}): their records, attachments, tasks, \
                 notifications, sharing settings, sign-in and devices, and the notes and cheers \
                 they sent. Household data and the audit log stay.\nNote: {BACKUP_NOTE}.\n\
                 Type the member's name ({}) to confirm:",
                profile.name, profile.name
            )?;
            prompt.flush()?;
            let mut line = String::new();
            input.read_line(&mut line)?;
            if line.trim() != profile.name {
                bail!("the name did not match; nothing was deleted");
            }
        }
    }
    match store
        .delete_member(member, None, chrono::Utc::now().fixed_offset())
        .await
    {
        Err(StoreError::Invalid(LAST_ADMIN)) => bail!(
            "{} is the last admin; make someone else an admin first. Nothing was deleted",
            profile.name
        ),
        other => Ok(other?),
    }
}

/// `member export`, with the data folder and key.
pub async fn run_export(
    data_dir: &Path,
    key_file: &Path,
    member: &str,
    out: &Path,
    owner: Option<Owner>,
) -> Result<()> {
    let id = member_id(member)?;
    let store = open(data_dir, key_file).await?;
    eprintln!("warning: {EXPORT_WARNING}");
    let summary = export(&store, &id, out, owner).await;
    store.close().await;
    let summary = summary?;
    let rows: u64 = summary.counts.iter().map(|(_, n)| n).sum();
    println!(
        "wrote {} ({rows} entries, {} attachments)",
        out.display(),
        summary.attachments
    );
    eprintln!("warning: {EXPORT_WARNING}");
    Ok(())
}

/// `member delete`, with the data folder and key.
pub async fn run_delete(
    data_dir: &Path,
    key_file: &Path,
    member: &str,
    confirm: Option<String>,
) -> Result<()> {
    let id = member_id(member)?;
    let store = open(data_dir, key_file).await?;
    let confirm = confirm.map_or(Confirm::Name, Confirm::Id);
    let result = delete(
        &store,
        &id,
        confirm,
        &mut std::io::stdin().lock(),
        &mut std::io::stderr(),
    )
    .await;
    store.close().await;
    let summary = result?;
    let rows: u64 = summary.counts.iter().map(|(_, n)| n).sum();
    println!("deleted {id} ({rows} rows)");
    println!("note: {BACKUP_NOTE}");
    Ok(())
}
