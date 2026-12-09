//! Export and deletion of one member's data (WP-6.4, DESIGN_SPEC section 10).
//!
//! Both work from the list of tables that hold member data. A new table that
//! holds a member's data must be added to [`Store::export_member`] and to
//! [`Store::delete_member`].

use std::io::Write;

use fa_core::{MemberId, Subject, Timestamp};
use serde_json::{Map, Value, json};
use sqlx::sqlite::SqliteRow;
use sqlx::{Column, Row};

use crate::consent::{AuditAction, NewAuditEntry};
use crate::{Store, StoreError, time};

/// The reason [`Store::delete_member`] gives when the member is the last admin.
pub const LAST_ADMIN: &str = "last admin";

/// What an export held.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExportSummary {
    /// Rows per section, in archive order.
    pub counts: Vec<(&'static str, u64)>,
    /// Attachments written into `files/`.
    pub attachments: u64,
}

/// What a deletion removed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DeleteSummary {
    /// Rows removed per kind of data.
    pub counts: Vec<(&'static str, u64)>,
}

const README: &str = "\
Family Assistant: export of one member's data
=============================================

This archive is NOT encrypted. It holds the member's sensitive data (health
and money records, task titles, notifications, attachments) in plain text.
Keep it somewhere private and delete it when it is no longer needed.

  manifest.json   what was exported and how many rows of each kind
  data/*.json     one file per kind of data
  files/          the member's attachments, decrypted, named <file id>_<name>

Included: the profile; households, guardian links and delegations that involve
the member; every record whose subject is the member (all plugins, sensitive
bodies decrypted); attachments; tasks assigned to or owned by the member
(a sensitive task owned by someone else shows only its public title);
notifications and notification settings; sharing settings the member set;
which plugins are on for them; audit entries about their data; feed items they
sent or received, and cheers; discoverable listings; review notices; devices
and push subscription labels; events they own.

Not included, on purpose:
  - PIN hashes, session ids, device tokens, Google tokens and Google account
    ids, push endpoints and keys, and every other secret.
  - Household data (records, files and tasks whose subject is a household).
    It belongs to the household's adults together, not to one member, and is
    not removed when the member is deleted either.
  - Other members' records, settings and private data. Other people appear
    only by id and name where a link, delegation, note or cheer names them.
  - Sharing settings other people set towards this member.
  - AI request queue entries (transient; they are removed on deletion).
  - Copies of records inside plugin rollback snapshots (removed on deletion).

Backups: encrypted backups made before a deletion still hold the deleted data
until they expire under the retention rules (7 daily, 4 weekly, 12 monthly).
";

fn cell(row: &SqliteRow, i: usize) -> Value {
    if let Ok(v) = row.try_get::<Option<i64>, _>(i) {
        return v.map_or(Value::Null, Value::from);
    }
    if let Ok(v) = row.try_get::<Option<String>, _>(i) {
        return v.map_or(Value::Null, Value::from);
    }
    if let Ok(v) = row.try_get::<Option<f64>, _>(i) {
        return v.map_or(Value::Null, Value::from);
    }
    Value::Null
}

/// A row as a JSON object. Blob columns come out as null; callers that need
/// them read and open them separately.
fn to_map(row: &SqliteRow) -> Map<String, Value> {
    row.columns()
        .iter()
        .enumerate()
        .map(|(i, c)| (c.name().to_owned(), cell(row, i)))
        .collect()
}

async fn rows(
    store: &Store,
    sql: &'static str,
    binds: &[&str],
) -> Result<Vec<SqliteRow>, StoreError> {
    let mut q = sqlx::query(sql);
    for b in binds {
        q = q.bind(*b);
    }
    Ok(q.fetch_all(&store.pool).await?)
}

/// Runs `sql`, binding `member` to every `?`, and returns the rows as JSON.
async fn plain(store: &Store, sql: &'static str, member: &str) -> Result<Value, StoreError> {
    let binds = vec![member; sql.matches('?').count()];
    Ok(Value::Array(
        rows(store, sql, &binds)
            .await?
            .iter()
            .map(|r| Value::Object(to_map(r)))
            .collect(),
    ))
}

fn put_file<W: Write>(
    tar: &mut tar::Builder<W>,
    path: &str,
    bytes: &[u8],
    mtime: u64,
) -> Result<(), StoreError> {
    let mut header = tar::Header::new_gnu();
    header.set_size(bytes.len() as u64);
    header.set_mode(0o600);
    header.set_mtime(mtime);
    tar.append_data(&mut header, path, bytes)
        .map_err(|_| StoreError::Invalid("could not write the archive"))
}

fn pretty(v: &Value) -> Vec<u8> {
    let mut bytes = serde_json::to_vec_pretty(v).unwrap_or_default();
    bytes.push(b'\n');
    bytes
}

impl Store {
    /// Writes everything that belongs to `member` as a tar archive to `out`,
    /// after recording an audit entry about it. The README inside the archive
    /// says what is left out.
    pub async fn export_member<W: Write + Send>(
        &self,
        member: &MemberId,
        actor: Option<&MemberId>,
        now: Timestamp,
        out: W,
    ) -> Result<ExportSummary, StoreError> {
        let m = member.as_str();
        let Some(profile) = self.members().get(member).await? else {
            return Err(StoreError::NotFound);
        };
        self.audit()
            .record(
                &NewAuditEntry {
                    actor: actor.cloned(),
                    action: AuditAction::Act,
                    via: None,
                    subject: Subject::Member(member.clone()),
                    plugin: None,
                    detail: "all of the member's data was exported".into(),
                },
                now,
            )
            .await?;

        let mut sections: Vec<(&'static str, Value)> = vec![(
            "member",
            json!({
                "id": profile.id, "name": profile.name, "role": profile.role,
                "mode": profile.mode, "birth_year": profile.birth_year,
                "email": profile.email,
                "created_at": time::to_db(&profile.created_at),
                "updated_at": time::to_db(&profile.updated_at),
            }),
        )];
        let queries: [(&'static str, &str); 13] = [
            (
                "households",
                "SELECT h.id, h.name, hm.created_at AS joined_at FROM household_members hm \
                 JOIN households h ON h.id = hm.household_id WHERE hm.member_id = ? ORDER BY h.id",
            ),
            (
                "guardianships",
                "SELECT g.guardian_id, gm.name AS guardian_name, g.child_id, cm.name AS child_name, g.created_at \
                 FROM guardianships g JOIN members gm ON gm.id = g.guardian_id JOIN members cm ON cm.id = g.child_id \
                 WHERE g.guardian_id = ? OR g.child_id = ? ORDER BY g.guardian_id, g.child_id",
            ),
            (
                "delegations",
                "SELECT d.id, d.owner_id, om.name AS owner_name, d.delegate_id, dm.name AS delegate_name, \
                 d.plugin, d.created_at, d.revoked_at FROM delegations d \
                 JOIN members om ON om.id = d.owner_id JOIN members dm ON dm.id = d.delegate_id \
                 WHERE d.owner_id = ? OR d.delegate_id = ? ORDER BY d.id",
            ),
            (
                "devices",
                "SELECT id, name, kind, created_at, last_seen_at, revoked_at FROM devices WHERE member_id = ? ORDER BY id",
            ),
            (
                "pin",
                "SELECT allowed, locked FROM pin_state WHERE member_id = ?",
            ),
            (
                "google",
                "SELECT scopes, status, broken_at, created_at, updated_at FROM google_grants WHERE member = ?",
            ),
            (
                "notification_settings",
                "SELECT body, updated_at FROM notification_prefs WHERE member = ?",
            ),
            (
                "push_subscriptions",
                "SELECT id, label, created_at FROM push_subscriptions WHERE member = ?",
            ),
            (
                "sharing",
                "SELECT plugin, audience, level, set_by, set_at FROM consent WHERE owner = ? ORDER BY plugin, audience",
            ),
            (
                "enablement",
                "SELECT plugin, enabled_by, enabled_at FROM plugin_enablement WHERE subject = ? ORDER BY plugin",
            ),
            (
                "audit",
                "SELECT id, at, actor, action, via, plugin, detail FROM audit WHERE subject = ? ORDER BY id",
            ),
            (
                "feed_items",
                "SELECT f.id, f.kind, f.from_member, fm.name AS from_name, f.to_target, f.plugin, f.text, f.level, \
                 f.state, f.data_class, f.created_at FROM feed_items f JOIN members fm ON fm.id = f.from_member \
                 WHERE f.from_member = ? OR f.to_target = ? ORDER BY f.seq",
            ),
            (
                "feed_reactions",
                "SELECT r.item_id, r.member, rm.name AS member_name, r.kind, r.at FROM feed_reactions r \
                 JOIN members rm ON rm.id = r.member JOIN feed_items f ON f.id = r.item_id \
                 WHERE r.member = ? OR f.from_member = ? ORDER BY r.item_id, r.member",
            ),
        ];
        for (name, sql) in queries {
            sections.push((name, plain(self, sql, m).await?));
        }
        sections.push((
            "feed_discoverable",
            plain(
                self,
                "SELECT plugin, at FROM feed_discoverable WHERE member = ? ORDER BY plugin",
                m,
            )
            .await?,
        ));
        sections.push((
            "events",
            plain(self, "SELECT id, topic, source, data_class, at, payload FROM events WHERE owner = ? ORDER BY created_at, id", m).await?,
        ));
        sections.push((
            "review_notices",
            plain(
                self,
                "SELECT period, at FROM review_notices WHERE member_id = ? ORDER BY period",
                m,
            )
            .await?,
        ));
        sections.push(("records", Value::Array(self.export_records(m).await?)));
        sections.push(("tasks", Value::Array(self.export_tasks(m).await?)));
        sections.push(("feedback", Value::Array(self.export_feedback(m).await?)));
        sections.push((
            "notifications",
            Value::Array(self.export_notifications(m).await?),
        ));

        // Attachments: metadata here, bytes under files/.
        let file_rows = rows(
            self,
            "SELECT id, plugin, name, type, size, data_class, uploaded_by, created_at FROM files WHERE subject = ? ORDER BY id",
            &[m],
        )
        .await?;
        let mut file_names = Vec::new();
        let mut attachments = Vec::new();
        for r in &file_rows {
            let mut map = to_map(r);
            let id: String = r.try_get("id")?;
            let name: String = r.try_get("name")?;
            map.insert("archive_path".into(), json!(format!("files/{id}_{name}")));
            let links = rows(
                self,
                "SELECT plugin, collection, record_id FROM file_links WHERE file_id = ? AND subject = ?",
                &[&id, m],
            )
            .await?
            .iter()
            .map(|l| Value::Object(to_map(l)))
            .collect();
            map.insert("linked_from".into(), Value::Array(links));
            file_names.push((id, name));
            attachments.push(Value::Object(map));
        }
        sections.push(("attachments", Value::Array(attachments)));

        let counts: Vec<(&'static str, u64)> = sections
            .iter()
            .map(|(name, v)| (*name, v.as_array().map_or(1, |a| a.len() as u64)))
            .collect();

        let mtime = u64::try_from(now.timestamp()).unwrap_or(0);
        let mut tar = tar::Builder::new(out);
        let mut written = 0;
        let mut file_entries: Vec<(String, zeroize::Zeroizing<Vec<u8>>)> = Vec::new();
        for (id, name) in &file_names {
            let file_id =
                fa_core::FileId::parse(id.clone()).map_err(|_| StoreError::Corrupt("files.id"))?;
            let Some(file) = self.files().get(&file_id).await? else {
                continue;
            };
            let Some(bytes) = self.files().read(&file).await? else {
                continue;
            };
            file_entries.push((format!("files/{id}_{name}"), bytes));
            written += 1;
        }
        let manifest = json!({
            "format": 1,
            "member": member,
            "exported_at": time::to_db(&now),
            "counts": counts.iter().map(|(k, n)| ((*k).to_owned(), json!(n))).collect::<Map<_, _>>(),
            "attachments": written,
            "encrypted": false,
        });
        put_file(&mut tar, "README.txt", README.as_bytes(), mtime)?;
        put_file(&mut tar, "manifest.json", &pretty(&manifest), mtime)?;
        for (name, value) in &sections {
            put_file(
                &mut tar,
                &format!("data/{name}.json"),
                &pretty(value),
                mtime,
            )?;
        }
        for (path, bytes) in &file_entries {
            put_file(&mut tar, path, bytes, mtime)?;
        }
        tar.into_inner()
            .and_then(|mut w| w.flush().map(|()| w))
            .map_err(|_| StoreError::Invalid("could not write the archive"))?;
        Ok(ExportSummary {
            counts,
            attachments: written,
        })
    }

    async fn export_records(&self, m: &str) -> Result<Vec<Value>, StoreError> {
        let raws = rows(
            self,
            "SELECT plugin, collection, id, data_class, private, schema, body, created_at, updated_at \
             FROM records WHERE subject = ? ORDER BY plugin, collection, id",
            &[m],
        )
        .await?;
        let mut out = Vec::new();
        for r in &raws {
            let mut map = to_map(r);
            let plugin: String = r.try_get("plugin")?;
            let collection: String = r.try_get("collection")?;
            let id: String = r.try_get("id")?;
            let class: String = r.try_get("data_class")?;
            let body: Vec<u8> = r.try_get("body")?;
            let corrupt = || StoreError::Corrupt("records");
            let value: Value = if class == "sensitive" {
                let opened = self
                    .records
                    .open(&body, &crate::records::aad(&plugin, m, &collection, &id))?;
                serde_json::from_slice(&opened).map_err(|_| corrupt())?
            } else {
                serde_json::from_slice(&body).map_err(|_| corrupt())?
            };
            map.insert("body".into(), value);
            out.push(Value::Object(map));
        }
        Ok(out)
    }

    async fn export_tasks(&self, m: &str) -> Result<Vec<Value>, StoreError> {
        let raws = rows(
            self,
            "SELECT * FROM tasks WHERE assignee = ? OR owner = ? ORDER BY created_at, id",
            &[m, m],
        )
        .await?;
        let mut out = Vec::new();
        for r in &raws {
            let mut map = to_map(r);
            let id: String = r.try_get("id")?;
            let owner: String = r.try_get("owner")?;
            let sealed: Option<Vec<u8>> = r.try_get("title_sealed")?;
            map.remove("title_sealed");
            if let Some(sealed) = sealed {
                if owner == m {
                    let opened = self.tasks.open(&sealed, &crate::tasks::aad(&id, &owner))?;
                    let title = String::from_utf8(opened.to_vec())
                        .map_err(|_| StoreError::Corrupt("tasks.title"))?;
                    map.insert("title".into(), json!(title));
                } else {
                    // Someone else's sensitive task: only what leaves the server.
                    let public = map
                        .get("public_title")
                        .and_then(Value::as_str)
                        .unwrap_or("Task")
                        .to_owned();
                    map.insert("title".into(), json!(public));
                    map.insert("title_withheld".into(), json!(true));
                }
            }
            if let Some(link) = map.get("link").and_then(Value::as_str)
                && let Ok(v) = serde_json::from_str::<Value>(link)
            {
                map.insert("link".into(), v);
            }
            out.push(Value::Object(map));
        }
        Ok(out)
    }

    async fn export_feedback(&self, m: &str) -> Result<Vec<Value>, StoreError> {
        let raws = rows(
            self,
            "SELECT id, plugin, view, subject, from_member, kind, text, text_sealed, data_class, created_at \
             FROM feedback WHERE subject = ? OR from_member = ? ORDER BY seq",
            &[m, m],
        )
        .await?;
        let mut out = Vec::new();
        for r in &raws {
            let mut map = to_map(r);
            let id: String = r.try_get("id")?;
            let sealed: Option<Vec<u8>> = r.try_get("text_sealed")?;
            map.remove("text_sealed");
            if let Some(sealed) = sealed {
                let opened = self.records.open(&sealed, &crate::feedback::aad(&id))?;
                let text = String::from_utf8(opened.to_vec())
                    .map_err(|_| StoreError::Corrupt("feedback.text_sealed"))?;
                map.insert("text".into(), json!(text));
            }
            out.push(Value::Object(map));
        }
        Ok(out)
    }

    async fn export_notifications(&self, m: &str) -> Result<Vec<Value>, StoreError> {
        let raws = rows(
            self,
            "SELECT id, severity, data_class, source, category, content, read_at, archived_at, created_at \
             FROM notifications WHERE member = ? ORDER BY created_at, id",
            &[m],
        )
        .await?;
        let mut out = Vec::new();
        for r in &raws {
            let mut map = to_map(r);
            let id: String = r.try_get("id")?;
            let sealed: Vec<u8> = r.try_get("content")?;
            let opened = self
                .notify
                .open(&sealed, &crate::notify::aad("item", &id))?;
            let text = String::from_utf8(opened.to_vec())
                .map_err(|_| StoreError::Corrupt("notify content"))?;
            let content = serde_json::from_str::<Value>(&text).unwrap_or(Value::String(text));
            map.insert("content".into(), content);
            let deliveries = rows(
                self,
                "SELECT channel, state, attempts, updated_at FROM notification_deliveries WHERE notification_id = ?",
                &[&id],
            )
            .await?
            .iter()
            .map(|d| Value::Object(to_map(d)))
            .collect();
            map.insert("deliveries".into(), Value::Array(deliveries));
            out.push(Value::Object(map));
        }
        Ok(out)
    }

    /// Removes everything that belongs to `member` (what
    /// [`Store::export_member`] lists) in one transaction, then their
    /// attachment files. Household data stays and so does the audit log; one
    /// audit entry says the member was deleted. Refuses the last admin with
    /// `StoreError::Invalid(LAST_ADMIN)`.
    pub async fn delete_member(
        &self,
        member: &MemberId,
        actor: Option<&MemberId>,
        now: Timestamp,
    ) -> Result<DeleteSummary, StoreError> {
        let m = member.as_str();
        let mut tx = self.pool.begin().await?;
        let role: Option<(String,)> = sqlx::query_as("SELECT role FROM members WHERE id = ?")
            .bind(m)
            .fetch_optional(&mut *tx)
            .await?;
        let Some((role,)) = role else {
            return Err(StoreError::NotFound);
        };
        if role == "admin" {
            let (admins,): (i64,) =
                sqlx::query_as("SELECT COUNT(*) FROM members WHERE role = 'admin'")
                    .fetch_one(&mut *tx)
                    .await?;
            if admins <= 1 {
                return Err(StoreError::Invalid(LAST_ADMIN));
            }
        }
        let file_ids: Vec<(String,)> = sqlx::query_as("SELECT id FROM files WHERE subject = ?")
            .bind(m)
            .fetch_all(&mut *tx)
            .await?;

        // Counted before the cascades run.
        let mut counts: Vec<(&'static str, u64)> = Vec::new();
        for (label, sql) in [
            (
                "sessions",
                "SELECT COUNT(*) FROM sessions WHERE member_id = ?",
            ),
            (
                "devices",
                "SELECT COUNT(*) FROM devices WHERE member_id = ?",
            ),
            (
                "notifications",
                "SELECT COUNT(*) FROM notifications WHERE member = ?",
            ),
            (
                "push_subscriptions",
                "SELECT COUNT(*) FROM push_subscriptions WHERE member = ?",
            ),
            (
                "sharing",
                "SELECT COUNT(*) FROM consent WHERE owner = ? OR audience = ?",
            ),
            (
                "delegations",
                "SELECT COUNT(*) FROM delegations WHERE owner_id = ? OR delegate_id = ?",
            ),
            (
                "guardianships",
                "SELECT COUNT(*) FROM guardianships WHERE guardian_id = ? OR child_id = ?",
            ),
            (
                "households_left",
                "SELECT COUNT(*) FROM household_members WHERE member_id = ?",
            ),
            (
                "google",
                "SELECT COUNT(*) FROM google_grants WHERE member = ?",
            ),
            (
                "feed_items",
                "SELECT COUNT(*) FROM feed_items WHERE from_member = ? OR to_target = ?",
            ),
            (
                "feed_reactions",
                "SELECT COUNT(*) FROM feed_reactions WHERE member = ?",
            ),
            (
                "feedback_posted",
                "SELECT COUNT(*) FROM feedback WHERE from_member = ?",
            ),
            (
                "enablement",
                "SELECT COUNT(*) FROM plugin_enablement WHERE subject = ?",
            ),
        ] {
            let mut q = sqlx::query_as::<_, (i64,)>(sql);
            for _ in 0..sql.matches('?').count() {
                q = q.bind(m);
            }
            let (n,) = q.fetch_one(&mut *tx).await?;
            counts.push((label, u64::try_from(n).unwrap_or(0)));
        }

        // Rows no foreign key reaches.
        for (label, sql) in [
            ("file_links", "DELETE FROM file_links WHERE subject = ?"),
            ("files", "DELETE FROM files WHERE subject = ?"),
            ("records", "DELETE FROM records WHERE subject = ?"),
            (
                "snapshot_records",
                "DELETE FROM plugin_snapshot_records WHERE subject = ?",
            ),
            ("tasks", "DELETE FROM tasks WHERE owner = ? OR assignee = ?"),
            ("ai_jobs", "DELETE FROM decide_jobs WHERE subject = ?"),
            ("events", "DELETE FROM events WHERE owner = ?"),
            (
                "feed_items_to",
                "DELETE FROM feed_items WHERE to_target = ?",
            ),
            ("feedback_about", "DELETE FROM feedback WHERE subject = ?"),
        ] {
            let mut q = sqlx::query(sql);
            for _ in 0..sql.matches('?').count() {
                q = q.bind(m);
            }
            let done = q.execute(&mut *tx).await?;
            counts.push((label, done.rows_affected()));
        }

        // Then the member. Foreign keys take their sessions, devices, PIN
        // state, notifications and settings, Google grant (a trigger takes
        // its token), feed items and cheers, review notices, delegations,
        // guardian links and household membership; triggers take their
        // consent rows and plugin switches.
        sqlx::query("DELETE FROM members WHERE id = ?")
            .bind(m)
            .execute(&mut *tx)
            .await?;

        // The log keeps the fact and nothing else.
        sqlx::query(
            "INSERT INTO audit (at, actor, action, via, subject, plugin, detail) \
             VALUES (?, ?, 'act', NULL, ?, NULL, 'member and their data deleted')",
        )
        .bind(time::to_db(&now))
        .bind(actor.map(MemberId::as_str))
        .bind(m)
        .execute(&mut *tx)
        .await?;
        tx.commit().await?;

        // Bytes after the rows: a crash leaves bytes with no row, which the
        // files sweep removes, never a row with no bytes.
        for (id,) in file_ids {
            self.files.remove(&id).await;
        }
        Ok(DeleteSummary { counts })
    }
}

#[cfg(test)]
mod tests {
    use std::io::Read;

    use fa_core::{DataClass, HouseholdId, Mode, PluginId, Role};

    use super::*;
    use crate::{
        FeedKind, FeedbackRow, MasterKey, NewFeedItem, NewFile, NewMember, PutOptions, RecordScope,
    };

    fn at() -> Timestamp {
        chrono::DateTime::parse_from_rfc3339("2026-12-08T10:00:00Z").unwrap()
    }
    fn mid(s: &str) -> MemberId {
        MemberId::parse(s).unwrap()
    }
    fn plugin() -> PluginId {
        PluginId::parse("notes").unwrap()
    }

    async fn add(store: &Store, id: &str, role: Role, name: &str) {
        store
            .members()
            .insert(
                NewMember {
                    id: mid(id),
                    name: name.into(),
                    role,
                    mode: Mode::Standard,
                    birth_year: None,
                    email: Some(format!("{}@example.org", id.trim_start_matches("m_"))),
                },
                at(),
            )
            .await
            .unwrap();
    }

    const PNG: &[u8] = &[0x89, b'P', b'N', b'G', 0x0d, 0x0a, 0x1a, 0x0a, 0, 0, 0, 0];

    async fn put(store: &Store, subject: Subject, id: &str, class: DataClass, body: Value) {
        store
            .records()
            .put(
                &RecordScope::owner(plugin(), subject),
                "items",
                id,
                &body,
                PutOptions {
                    data_class: class,
                    private: false,
                    schema: 1,
                },
                at(),
            )
            .await
            .unwrap();
    }

    /// Ann and Ben (both admins), one shared household and one of Ben's.
    async fn family() -> Store {
        let store = Store::open_in_memory(&MasterKey::from_bytes([9; 32]))
            .await
            .unwrap();
        add(&store, "m_ann", Role::Admin, "Ann").await;
        add(&store, "m_ben", Role::Admin, "Ben").await;
        for (h, m) in [("h_home", "m_ann"), ("h_home", "m_ben"), ("h_ben", "m_ben")] {
            sqlx::query("INSERT OR IGNORE INTO households (id, name, created_at, updated_at) VALUES (?, ?, 'x', 'x')")
                .bind(h)
                .bind(h)
                .execute(store.pool())
                .await
                .unwrap();
            sqlx::query("INSERT INTO household_members (household_id, member_id, created_at) VALUES (?, ?, 'x')")
                .bind(h)
                .bind(m)
                .execute(store.pool())
                .await
                .unwrap();
        }
        for (s, tag) in [("m_ann", "ann"), ("m_ben", "ben")] {
            let subject = Subject::Member(mid(s));
            put(
                &store,
                subject.clone(),
                "r1",
                DataClass::Personal,
                json!({"text": format!("plain-{tag}")}),
            )
            .await;
            put(
                &store,
                subject.clone(),
                "r2",
                DataClass::Sensitive,
                json!({"text": format!("secret-{tag}")}),
            )
            .await;
            store
                .files()
                .put(
                    NewFile {
                        plugin: plugin(),
                        subject: subject.clone(),
                        name: format!("{tag}.png"),
                        data_class: DataClass::Personal,
                        uploaded_by: mid(s),
                    },
                    PNG,
                    at(),
                )
                .await
                .unwrap();
        }
        put(
            &store,
            Subject::Household(HouseholdId::parse("h_home").unwrap()),
            "r1",
            DataClass::Personal,
            json!({"text": "household-record"}),
        )
        .await;
        for (id, from, to) in [("fd_1", "m_ann", "m_ben"), ("fd_2", "m_ben", "m_ann")] {
            store
                .feed()
                .insert(&NewFeedItem {
                    id: id.into(),
                    kind: FeedKind::Note,
                    from: mid(from),
                    to: to.into(),
                    plugin: None,
                    text: format!("note from {from}"),
                    level: None,
                    state: None,
                    data_class: DataClass::Personal,
                    source_event: None,
                    at: at(),
                })
                .await
                .unwrap();
        }
        store
    }

    fn unpack(bytes: &[u8]) -> std::collections::BTreeMap<String, Vec<u8>> {
        let mut out = std::collections::BTreeMap::new();
        let mut ar = tar::Archive::new(bytes);
        for e in ar.entries().unwrap() {
            let mut e = e.unwrap();
            let name = e.path().unwrap().to_string_lossy().into_owned();
            let mut buf = Vec::new();
            e.read_to_end(&mut buf).unwrap();
            out.insert(name, buf);
        }
        out
    }

    async fn n(store: &Store, sql: &'static str) -> i64 {
        let (c,): (i64,) = sqlx::query_as(sql).fetch_one(store.pool()).await.unwrap();
        c
    }

    #[tokio::test]
    async fn export_has_the_members_data_and_nobody_elses() {
        let store = family().await;
        let mut bytes = Vec::new();
        let summary = store
            .export_member(&mid("m_ann"), Some(&mid("m_ben")), at(), &mut bytes)
            .await
            .unwrap();
        assert_eq!(summary.attachments, 1);
        let files = unpack(&bytes);
        let all: String = files
            .iter()
            .filter(|(k, _)| k.ends_with(".json"))
            .map(|(_, v)| String::from_utf8_lossy(v).into_owned())
            .collect();
        assert!(all.contains("plain-ann") && all.contains("secret-ann"));
        assert!(all.contains("note from m_ann") && all.contains("note from m_ben"));
        assert!(!all.contains("plain-ben") && !all.contains("secret-ben"));
        assert!(!all.contains("household-record"));
        assert!(!all.contains("pin_hash") && !all.contains("token_hash"));
        assert!(
            files
                .keys()
                .any(|k| k.starts_with("files/fil_") && k.ends_with("_ann.png"))
        );
        assert!(!files.keys().any(|k| k.ends_with("_ben.png")));
        assert!(files.contains_key("README.txt") && files.contains_key("manifest.json"));
        let manifest: Value = serde_json::from_slice(&files["manifest.json"]).unwrap();
        assert_eq!(manifest["counts"]["records"], 2);
        assert_eq!(manifest["counts"]["feed_items"], 2);
        assert_eq!(manifest["attachments"], 1);
        // Only Ann's household is listed.
        let households: Value = serde_json::from_slice(&files["data/households.json"]).unwrap();
        assert_eq!(households.as_array().unwrap().len(), 1);
        // The export itself is in the audit log.
        let log = store
            .audit()
            .for_subject(&Subject::Member(mid("m_ann")), None, 10)
            .await
            .unwrap();
        assert_eq!(log.len(), 1);
        assert_eq!(log[0].actor, Some(mid("m_ben")));
    }

    #[tokio::test]
    async fn delete_removes_theirs_and_keeps_the_rest() {
        let store = family().await;
        let (ann_file,): (String,) = sqlx::query_as("SELECT id FROM files WHERE subject = 'm_ann'")
            .fetch_one(store.pool())
            .await
            .unwrap();
        let summary = store
            .delete_member(&mid("m_ann"), Some(&mid("m_ben")), at())
            .await
            .unwrap();
        assert!(
            summary
                .counts
                .iter()
                .any(|(k, c)| *k == "records" && *c == 2)
        );
        assert!(store.members().get(&mid("m_ann")).await.unwrap().is_none());
        assert_eq!(
            n(
                &store,
                "SELECT COUNT(*) FROM records WHERE subject = 'm_ann'"
            )
            .await,
            0
        );
        assert_eq!(
            n(&store, "SELECT COUNT(*) FROM files WHERE subject = 'm_ann'").await,
            0
        );
        assert_eq!(n(&store, "SELECT COUNT(*) FROM feed_items").await, 0);
        assert_eq!(
            n(
                &store,
                "SELECT COUNT(*) FROM household_members WHERE member_id = 'm_ann'"
            )
            .await,
            0
        );
        // Ben, the households and the household record are intact.
        assert_eq!(
            n(
                &store,
                "SELECT COUNT(*) FROM records WHERE subject = 'm_ben'"
            )
            .await,
            2
        );
        assert_eq!(
            n(
                &store,
                "SELECT COUNT(*) FROM records WHERE subject = 'h_home'"
            )
            .await,
            1
        );
        assert_eq!(
            n(&store, "SELECT COUNT(*) FROM files WHERE subject = 'm_ben'").await,
            1
        );
        assert_eq!(n(&store, "SELECT COUNT(*) FROM households").await, 2);
        assert!(store.members().get(&mid("m_ben")).await.unwrap().is_some());
        // The bytes are gone, and the audit log kept one entry.
        let id = fa_core::FileId::parse(ann_file).unwrap();
        assert!(store.files().get(&id).await.unwrap().is_none());
        assert_eq!(
            n(&store, "SELECT COUNT(*) FROM audit WHERE subject = 'm_ann'").await,
            1
        );
    }

    /// A row about Ann in every table that can hold member data.
    async fn seed_everything(store: &Store) {
        let stmts = [
            "INSERT INTO sessions (token_hash, member_id, created_at, last_seen_at, expires_at) VALUES ('th1', 'm_ann', 'x', 'x', 'x')",
            "INSERT INTO devices (id, name, kind, member_id, token_hash, created_at, last_seen_at) VALUES ('dev_1', 'Phone', 'personal', 'm_ann', 'dt', 'x', 'x')",
            "INSERT INTO pin_state (member_id, allowed) VALUES ('m_ann', 1)",
            "INSERT INTO guardianships (guardian_id, child_id, created_at) VALUES ('m_ben', 'm_ann', 'x')",
            "INSERT INTO delegations (id, owner_id, delegate_id, plugin, created_at) VALUES ('dlg_1', 'm_ann', 'm_ben', 'notes', 'x')",
            "INSERT INTO consent (owner, plugin, audience, level, set_by, set_at) VALUES ('m_ann', 'notes', 'm_ben', 'full', 'm_ann', 'x')",
            "INSERT INTO consent (owner, plugin, audience, level, set_by, set_at) VALUES ('m_ben', 'notes', 'm_ann', 'full', 'm_ben', 'x')",
            "INSERT INTO plugin_availability (plugin, made_at) VALUES ('notes', 'x')",
            "INSERT INTO plugin_enablement (plugin, subject, enabled_at) VALUES ('notes', 'm_ann', 'x')",
            "INSERT INTO tasks (id, owner, source, source_ref, assignee, title, data_class, state, created_at, updated_at) VALUES ('tsk_1', 'm_ann', 'core', 'a', 'm_ben', 't', 'personal', 'open', 'x', 'x')",
            "INSERT INTO tasks (id, owner, source, source_ref, assignee, title, data_class, state, created_at, updated_at) VALUES ('tsk_2', 'm_ben', 'core', 'b', 'm_ann', 't', 'personal', 'open', 'x', 'x')",
            "INSERT INTO notifications (id, member, severity, data_class, source, content, created_at) VALUES ('ntf_1', 'm_ann', 'info', 'personal', 'core', x'00', 'x')",
            "INSERT INTO notification_prefs (member, body, updated_at) VALUES ('m_ann', '{}', 'x')",
            "INSERT INTO push_subscriptions (id, member, endpoint_hash, sealed, label, created_at) VALUES ('psub_1', 'm_ann', 'eh', x'00', 'Phone', 'x')",
            "INSERT INTO google_grants (member, scopes, status, created_at, updated_at) VALUES ('m_ann', 'calendar', 'ok', 'x', 'x')",
            "INSERT INTO google_sync_state (member) VALUES ('m_ann')",
            "INSERT INTO google_sync_items (member, task_id, service, external_id, fingerprint, synced_at) VALUES ('m_ann', 'tsk_1', 'tasks', 'e', 'f', 'x')",
            "INSERT INTO secrets (name, ciphertext, created_at, updated_at) VALUES ('google.refresh:m_ann', x'00', 'x', 'x')",
            "INSERT INTO review_notices (member_id, period, at) VALUES ('m_ann', '2026-11', 'x')",
            "INSERT INTO feed_reactions (item_id, member, kind, at) VALUES ('fd_2', 'm_ann', 'cheer', 'x')",
            "INSERT INTO feed_discoverable (member, plugin, at) VALUES ('m_ann', 'notes', 'x')",
            "INSERT INTO events (id, topic, owner, source, data_class, at, payload, created_at) VALUES ('evt_1', 't', 'm_ann', 'notes', 'personal', 'x', '{}', 'x')",
            "INSERT INTO event_deliveries (event_id, subscriber, state, next_attempt_at) VALUES ('evt_1', 's', 'pending', 'x')",
            "INSERT INTO plugin_versions (plugin, version, hash, manifest, state, installed_at) VALUES ('notes', '1', 'h', '{}', 'active', 'x')",
            "INSERT INTO plugin_snapshots (plugin, version, taken_at) VALUES ('notes', '1', 'x')",
            "INSERT INTO plugin_snapshot_records (plugin, snapshot_version, subject, collection, id, data_class, private, schema, body, created_at, updated_at) VALUES ('notes', '1', 'm_ann', 'items', 'r2', 'sensitive', 0, 1, x'00', 'x', 'x')",
            "INSERT INTO decide_jobs (id, plugin, subject, kind, data_class, opts, prompt_sealed, state, created_at) VALUES ('job1', 'notes', 'm_ann', 'generate', 'sensitive', '{}', x'00', 'queued', 'x')",
            "INSERT INTO feedback (id, plugin, view, subject, from_member, kind, text, data_class, created_at) VALUES ('fb_1', 'notes', 'v', 'm_ben', 'm_ann', 'comment', 'hi', 'personal', 'x')",
            "INSERT INTO feedback (id, plugin, view, subject, from_member, kind, text, text_sealed, data_class, created_at) VALUES ('fb_2', 'notes', 'v', 'm_ann', 'm_ben', 'comment', '', x'00', 'sensitive', 'x')",
            "INSERT INTO audit (at, actor, action, subject, detail) VALUES ('x', 'm_ben', 'view', 'm_ann', 'home')",
        ];
        for sql in stmts {
            sqlx::query(sql)
                .execute(store.pool())
                .await
                .unwrap_or_else(|e| panic!("{sql}: {e}"));
        }
    }

    #[tokio::test]
    async fn no_table_keeps_a_row_about_the_deleted_member() {
        let store = family().await;
        seed_everything(&store).await;
        store
            .delete_member(&mid("m_ann"), Some(&mid("m_ben")), at())
            .await
            .unwrap();
        let tables: Vec<(String,)> = sqlx::query_as(
            "SELECT name FROM sqlite_master WHERE type = 'table' AND name NOT LIKE 'sqlite_%' AND name NOT LIKE '\\_sqlx%' ESCAPE '\\'",
        )
        .fetch_all(store.pool())
        .await
        .unwrap();
        for (table,) in tables {
            // The audit log is kept on purpose (DECISIONS 820).
            if table == "audit" {
                continue;
            }
            let cols: Vec<(String,)> = sqlx::query_as(sqlx::AssertSqlSafe(format!(
                "SELECT name FROM pragma_table_info('{table}') WHERE type = 'TEXT'"
            )))
            .fetch_all(store.pool())
            .await
            .unwrap();
            for (col,) in cols {
                let (hits,): (i64,) = sqlx::query_as(sqlx::AssertSqlSafe(format!(
                    "SELECT COUNT(*) FROM \"{table}\" WHERE \"{col}\" LIKE '%m\\_ann%' ESCAPE '\\'"
                )))
                .fetch_one(store.pool())
                .await
                .unwrap();
                assert_eq!(hits, 0, "{table}.{col} still names the deleted member");
            }
        }
    }

    #[tokio::test]
    async fn export_opens_sealed_titles_and_notifications() {
        use crate::{NewNotification, Task, TaskState};
        let store = family().await;
        store
            .tasks()
            .insert(&Task {
                id: fa_core::TaskId::parse("tsk_sens").unwrap(),
                owner: Subject::Member(mid("m_ann")),
                source: "core".into(),
                source_ref: "s".into(),
                occurrence: 1,
                assignee: mid("m_ann"),
                requester: None,
                approver: None,
                title: "see the cardiologist".into(),
                public_title: Some("Appointment".into()),
                data_class: DataClass::Sensitive,
                severity: "info".into(),
                due: None,
                anchor_due: None,
                recurrence: None,
                link: None,
                state: TaskState::Open,
                external_calendar_id: None,
                reminded_at: None,
                completed_at: None,
                created_at: at(),
                updated_at: at(),
            })
            .await
            .unwrap();
        store
            .notifications()
            .insert(
                &NewNotification {
                    id: "ntf_1".into(),
                    member: mid("m_ann"),
                    severity: "info".into(),
                    data_class: DataClass::Sensitive,
                    source: "core".into(),
                    category: None,
                    content: json!({"title": "lab result ready"}).to_string(),
                },
                at(),
            )
            .await
            .unwrap();
        let mut bytes = Vec::new();
        store
            .export_member(&mid("m_ann"), None, at(), &mut bytes)
            .await
            .unwrap();
        let files = unpack(&bytes);
        let fb = FeedbackRow {
            id: "fb_9".into(),
            plugin: plugin(),
            view: "v".into(),
            subject: Subject::Member(mid("m_ann")),
            from: mid("m_ben"),
            kind: crate::FeedbackKind::Comment,
            text: "the scan looked fine".into(),
            data_class: DataClass::Sensitive,
            at: at(),
        };
        store.feedback().insert(&fb).await.unwrap();
        let mut bytes = Vec::new();
        store
            .export_member(&mid("m_ann"), None, at(), &mut bytes)
            .await
            .unwrap();
        let files = unpack(&bytes);
        let feedback = String::from_utf8_lossy(&files["data/feedback.json"]).into_owned();
        assert!(feedback.contains("the scan looked fine"));
        assert!(!feedback.contains("text_sealed"));
        let tasks = String::from_utf8_lossy(&files["data/tasks.json"]).into_owned();
        assert!(tasks.contains("see the cardiologist"));
        let notes = String::from_utf8_lossy(&files["data/notifications.json"]).into_owned();
        assert!(notes.contains("lab result ready"));
    }

    #[tokio::test]
    async fn the_last_admin_stays_and_unknown_members_are_not_found() {
        let store = family().await;
        store
            .members()
            .set_role(&mid("m_ben"), Role::Adult, at())
            .await
            .unwrap();
        assert!(matches!(
            store.delete_member(&mid("m_ann"), None, at()).await,
            Err(StoreError::Invalid(LAST_ADMIN))
        ));
        assert!(store.members().get(&mid("m_ann")).await.unwrap().is_some());
        assert!(matches!(
            store.delete_member(&mid("m_nobody"), None, at()).await,
            Err(StoreError::NotFound)
        ));
        // An adult can go.
        store
            .delete_member(&mid("m_ben"), None, at())
            .await
            .unwrap();
    }
}
