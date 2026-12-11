//! The record store plugins use (DATA_FORMATS section 3, WP-1.2).
//!
//! Every call is scoped to one plugin and one subject ([`RecordScope`]); there
//! is no way to reach another plugin's records through this API. Records
//! marked private are hidden when the scope has [`Visibility::OthersView`]
//! (the server does, whenever viewer and subject differ). Bodies of
//! `sensitive` records are sealed with a key used only for records, bound to
//! the record's plugin, subject, collection and id.

use fa_core::{DataClass, PluginId, Subject, Timestamp};
use serde::Serialize;
use serde_json::Value;
use sqlx::SqlitePool;
use zeroize::Zeroizing;

use crate::crypto::FieldCipher;
use crate::filter::{Fields, Filter};
use crate::{StoreError, time};

/// Largest body, as JSON text.
pub const MAX_BODY_BYTES: usize = 256 * 1024;

/// Most records one plugin may keep for one subject in one collection.
pub const MAX_RECORDS_PER_COLLECTION: i64 = 10_000;

/// Whose records a call reaches (one plugin, one subject) and who is looking.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RecordScope {
    /// The plugin.
    pub plugin: PluginId,
    /// The member or household.
    pub subject: Subject,
    /// Whether private records are visible.
    pub visibility: Visibility,
}

impl RecordScope {
    /// A scope for the subject itself (or the system): private records included.
    #[must_use]
    pub fn owner(plugin: PluginId, subject: Subject) -> Self {
        Self {
            plugin,
            subject,
            visibility: Visibility::Owner,
        }
    }
}

/// Who is looking.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Visibility {
    /// The subject (or a guardian, or the system): private records included.
    Owner,
    /// Anyone else: private records are invisible and cannot be overwritten.
    OthersView,
}

/// Options for [`Records::put`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PutOptions {
    /// Data class of the body.
    pub data_class: DataClass,
    /// Hidden from everyone but the subject.
    pub private: bool,
    /// Body schema number, at least 1.
    pub schema: u32,
}

/// A stored record, serialised as `schemas/record.schema.json`.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Record {
    /// Owning plugin.
    pub plugin: PluginId,
    /// Collection name.
    pub collection: String,
    /// Record id.
    pub id: String,
    /// Member or household.
    pub subject: Subject,
    /// Data class.
    pub data_class: DataClass,
    /// Private flag.
    pub private: bool,
    /// Body schema number.
    pub schema: u32,
    /// The body, decrypted.
    pub body: Value,
    /// First written.
    #[serde(serialize_with = "ser_time")]
    pub created_at: Timestamp,
    /// Last written.
    #[serde(serialize_with = "ser_time")]
    pub updated_at: Timestamp,
}

fn ser_time<S: serde::Serializer>(t: &Timestamp, s: S) -> Result<S::Ok, S::Error> {
    s.serialize_str(&time::to_db(t))
}

impl Fields for Record {
    fn special(&self, name: &str) -> Option<Value> {
        match name {
            "id" => Some(Value::String(self.id.clone())),
            "created_at" => Some(Value::String(time::to_db(&self.created_at))),
            "updated_at" => Some(Value::String(time::to_db(&self.updated_at))),
            _ => None,
        }
    }
    fn body(&self) -> &Value {
        &self.body
    }
}

/// A row as stored, body still sealed when sensitive. Used to snapshot and
/// restore a plugin's records without decrypting them.
#[derive(Debug, Clone, PartialEq, Eq, sqlx::FromRow)]
pub struct RawRecord {
    /// Owning plugin.
    pub plugin: String,
    /// Member or household id.
    pub subject: String,
    /// Collection.
    pub collection: String,
    /// Record id.
    pub id: String,
    /// `public`, `personal` or `sensitive`.
    pub data_class: String,
    /// 0 or 1.
    pub private: i64,
    /// Body schema number.
    pub schema: i64,
    /// JSON text, or the sealed value.
    pub body: Vec<u8>,
    /// UTC RFC 3339.
    pub created_at: String,
    /// UTC RFC 3339.
    pub updated_at: String,
}

/// Access to the `records` table.
pub struct Records<'a> {
    pool: &'a SqlitePool,
    cipher: &'a FieldCipher,
    vault: &'a crate::files::Vault,
}

/// The column list, as a macro so queries stay `&'static str` (sqlx refuses
/// SQL built at run time).
macro_rules! columns {
    () => {
        "plugin, subject, collection, id, data_class, private, schema, body, created_at, updated_at"
    };
}

fn check_collection(name: &str) -> Result<(), StoreError> {
    let ok = (1..=64).contains(&name.len())
        && name.starts_with(|c: char| c.is_ascii_lowercase())
        && name
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_');
    ok.then_some(())
        .ok_or(StoreError::Invalid("collection name"))
}

fn check_id(id: &str) -> Result<(), StoreError> {
    let ok = (1..=128).contains(&id.len())
        && id.starts_with(|c: char| c.is_ascii_alphanumeric())
        && id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b':' | b'.' | b'-'));
    ok.then_some(()).ok_or(StoreError::Invalid("record id"))
}

fn class_str(class: DataClass) -> &'static str {
    match class {
        DataClass::Public => "public",
        DataClass::Personal => "personal",
        DataClass::Sensitive => "sensitive",
    }
}

pub(crate) fn aad(plugin: &str, subject: &str, collection: &str, id: &str) -> Vec<u8> {
    let mut aad = b"record\0".to_vec();
    for part in [plugin, subject, collection, id] {
        aad.extend_from_slice(part.as_bytes());
        aad.push(0);
    }
    aad
}

impl<'a> Records<'a> {
    pub(crate) fn new(
        pool: &'a SqlitePool,
        cipher: &'a FieldCipher,
        vault: &'a crate::files::Vault,
    ) -> Self {
        Self {
            pool,
            cipher,
            vault,
        }
    }

    async fn remove_dead(&self, candidates: &[String]) -> Result<(), StoreError> {
        for id in candidates {
            crate::files::remove_if_dead(self.pool, self.vault, id).await?;
        }
        Ok(())
    }

    fn decode(&self, raw: RawRecord) -> Result<Record, StoreError> {
        let corrupt = || StoreError::Corrupt("records");
        let data_class = match raw.data_class.as_str() {
            "public" => DataClass::Public,
            "personal" => DataClass::Personal,
            "sensitive" => DataClass::Sensitive,
            _ => return Err(corrupt()),
        };
        let body: Value = if data_class.is_sensitive() {
            let plain: Zeroizing<Vec<u8>> = self.cipher.open(
                &raw.body,
                &aad(&raw.plugin, &raw.subject, &raw.collection, &raw.id),
            )?;
            serde_json::from_slice(&plain).map_err(|_| corrupt())?
        } else {
            serde_json::from_slice(&raw.body).map_err(|_| corrupt())?
        };
        Ok(Record {
            plugin: PluginId::parse(raw.plugin).map_err(|_| corrupt())?,
            subject: Subject::parse(raw.subject).map_err(|_| corrupt())?,
            collection: raw.collection,
            id: raw.id,
            data_class,
            private: raw.private != 0,
            schema: u32::try_from(raw.schema).map_err(|_| corrupt())?,
            body,
            created_at: time::from_db(&raw.created_at, "records.created_at")?,
            updated_at: time::from_db(&raw.updated_at, "records.updated_at")?,
        })
    }

    async fn fetch_raw(
        &self,
        scope: &RecordScope,
        collection: &str,
        id: &str,
    ) -> Result<Option<RawRecord>, StoreError> {
        Ok(sqlx::query_as::<_, RawRecord>(concat!(
            "SELECT ",
            columns!(),
            " FROM records WHERE plugin = ? AND subject = ? AND collection = ? AND id = ?"
        ))
        .bind(scope.plugin.as_str())
        .bind(scope.subject.as_str())
        .bind(collection)
        .bind(id)
        .fetch_optional(self.pool)
        .await?)
    }

    /// One record, or `None` (also when it is private and the scope is
    /// [`Visibility::OthersView`]).
    pub async fn get(
        &self,
        scope: &RecordScope,
        collection: &str,
        id: &str,
    ) -> Result<Option<Record>, StoreError> {
        check_collection(collection)?;
        check_id(id)?;
        let Some(raw) = self.fetch_raw(scope, collection, id).await? else {
            return Ok(None);
        };
        if scope.visibility == Visibility::OthersView && raw.private != 0 {
            return Ok(None);
        }
        self.decode(raw).map(Some)
    }

    /// Creates or replaces a record. `body` must be a JSON object.
    ///
    /// Refused with [`StoreError::NotFound`] when the record exists, is
    /// private and the scope is [`Visibility::OthersView`], so a record
    /// the caller cannot see is never overwritten (and the answer is the same
    /// as for a record they may not create).
    pub async fn put(
        &self,
        scope: &RecordScope,
        collection: &str,
        id: &str,
        body: &Value,
        opts: PutOptions,
        now: Timestamp,
    ) -> Result<Record, StoreError> {
        check_collection(collection)?;
        check_id(id)?;
        if !body.is_object() {
            return Err(StoreError::Invalid("body must be a JSON object"));
        }
        if opts.schema == 0 {
            return Err(StoreError::Invalid("schema must be at least 1"));
        }
        let text = Zeroizing::new(
            serde_json::to_vec(body).map_err(|_| StoreError::Invalid("body is not JSON"))?,
        );
        if text.len() > MAX_BODY_BYTES {
            return Err(StoreError::Invalid("body is larger than 256 KiB"));
        }
        let stored = if opts.data_class.is_sensitive() {
            self.cipher.seal(
                &text,
                &aad(
                    scope.plugin.as_str(),
                    scope.subject.as_str(),
                    collection,
                    id,
                ),
            )?
        } else {
            text.to_vec()
        };

        let mut tx = crate::begin_write(self.pool).await?;
        let existing: Option<(i64, String)> = sqlx::query_as(
            "SELECT private, created_at FROM records WHERE plugin = ? AND subject = ? AND collection = ? AND id = ?",
        )
        .bind(scope.plugin.as_str())
        .bind(scope.subject.as_str())
        .bind(collection)
        .bind(id)
        .fetch_optional(&mut *tx)
        .await?;
        if let Some((private, _)) = &existing {
            if *private != 0 && scope.visibility == Visibility::OthersView {
                return Err(StoreError::NotFound);
            }
        } else {
            let (count,): (i64,) = sqlx::query_as(
                "SELECT COUNT(*) FROM records WHERE plugin = ? AND subject = ? AND collection = ?",
            )
            .bind(scope.plugin.as_str())
            .bind(scope.subject.as_str())
            .bind(collection)
            .fetch_one(&mut *tx)
            .await?;
            if count >= MAX_RECORDS_PER_COLLECTION {
                return Err(StoreError::Invalid("collection is full"));
            }
        }
        let now_db = time::to_db(&now);
        let created_db = existing.map_or_else(|| now_db.clone(), |(_, c)| c);
        sqlx::query(concat!(
            "INSERT INTO records (",
            columns!(),
            ") VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?)
             ON CONFLICT (plugin, subject, collection, id) DO UPDATE SET
               data_class = excluded.data_class, private = excluded.private,
               schema = excluded.schema, body = excluded.body, updated_at = excluded.updated_at"
        ))
        .bind(scope.plugin.as_str())
        .bind(scope.subject.as_str())
        .bind(collection)
        .bind(id)
        .bind(class_str(opts.data_class))
        .bind(i64::from(opts.private))
        .bind(i64::from(opts.schema))
        .bind(stored)
        .bind(&created_db)
        .bind(&now_db)
        .execute(&mut *tx)
        .await?;
        let unlinked = crate::files::relink(
            &mut tx,
            scope.plugin.as_str(),
            scope.subject.as_str(),
            collection,
            id,
            Some(body),
        )
        .await?;
        tx.commit().await?;
        self.remove_dead(&unlinked).await?;

        Ok(Record {
            plugin: scope.plugin.clone(),
            collection: collection.to_owned(),
            id: id.to_owned(),
            subject: scope.subject.clone(),
            data_class: opts.data_class,
            private: opts.private,
            schema: opts.schema,
            body: body.clone(),
            created_at: time::from_db(&created_db, "records.created_at")?,
            updated_at: time::from_db(&now_db, "records.updated_at")?,
        })
    }

    /// Deletes a record. Returns false if there was none visible.
    pub async fn delete(
        &self,
        scope: &RecordScope,
        collection: &str,
        id: &str,
    ) -> Result<bool, StoreError> {
        check_collection(collection)?;
        check_id(id)?;
        let hide_private = i64::from(scope.visibility == Visibility::OthersView);
        let mut tx = crate::begin_write(self.pool).await?;
        let result = sqlx::query(
            "DELETE FROM records WHERE plugin = ? AND subject = ? AND collection = ? AND id = ?
             AND NOT (private = 1 AND ? = 1)",
        )
        .bind(scope.plugin.as_str())
        .bind(scope.subject.as_str())
        .bind(collection)
        .bind(id)
        .bind(hide_private)
        .execute(&mut *tx)
        .await?;
        if result.rows_affected() == 0 {
            return Ok(false);
        }
        // Its attachments go with it.
        let unlinked = crate::files::relink(
            &mut tx,
            scope.plugin.as_str(),
            scope.subject.as_str(),
            collection,
            id,
            None,
        )
        .await?;
        tx.commit().await?;
        self.remove_dead(&unlinked).await?;
        Ok(true)
    }

    /// Records of one collection matching `filter`.
    pub async fn query(
        &self,
        scope: &RecordScope,
        collection: &str,
        filter: &Filter,
    ) -> Result<Vec<Record>, StoreError> {
        check_collection(collection)?;
        let rows = sqlx::query_as::<_, RawRecord>(concat!(
            "SELECT ",
            columns!(),
            " FROM records WHERE plugin = ? AND subject = ? AND collection = ?
             AND NOT (private = 1 AND ? = 1) ORDER BY id"
        ))
        .bind(scope.plugin.as_str())
        .bind(scope.subject.as_str())
        .bind(collection)
        .bind(i64::from(scope.visibility == Visibility::OthersView))
        .fetch_all(self.pool)
        .await?;
        let mut found = Vec::new();
        for raw in rows {
            let record = self.decode(raw)?;
            if filter.matches(&record) {
                found.push(record);
            }
        }
        filter.finish(&mut found);
        Ok(found)
    }

    /// Subjects that have records of `plugin`, for running `migrate` once per subject.
    pub async fn subjects(&self, plugin: &PluginId) -> Result<Vec<Subject>, StoreError> {
        let rows: Vec<(String,)> = sqlx::query_as(
            "SELECT DISTINCT subject FROM records WHERE plugin = ? ORDER BY subject",
        )
        .bind(plugin.as_str())
        .fetch_all(self.pool)
        .await?;
        rows.into_iter()
            .map(|(s,)| Subject::parse(s).map_err(|_| StoreError::Corrupt("records.subject")))
            .collect()
    }

    /// How many records `plugin` has, all subjects.
    pub async fn count(&self, plugin: &PluginId) -> Result<i64, StoreError> {
        let (n,): (i64,) = sqlx::query_as("SELECT COUNT(*) FROM records WHERE plugin = ?")
            .bind(plugin.as_str())
            .fetch_one(self.pool)
            .await?;
        Ok(n)
    }

    /// Every record of `plugin` as stored (sensitive bodies stay sealed).
    pub async fn raw_all(&self, plugin: &PluginId) -> Result<Vec<RawRecord>, StoreError> {
        Ok(sqlx::query_as::<_, RawRecord>(concat!(
            "SELECT ",
            columns!(),
            " FROM records WHERE plugin = ? ORDER BY subject, collection, id"
        ))
        .bind(plugin.as_str())
        .fetch_all(self.pool)
        .await?)
    }

    /// Replaces every record of `plugin` with `rows`, in one transaction.
    /// Rows must belong to `plugin`.
    pub async fn replace_all(
        &self,
        plugin: &PluginId,
        rows: &[RawRecord],
    ) -> Result<(), StoreError> {
        if rows.iter().any(|r| r.plugin != plugin.as_str()) {
            return Err(StoreError::Invalid("rows belong to another plugin"));
        }
        let mut tx = crate::begin_write(self.pool).await?;
        sqlx::query("DELETE FROM records WHERE plugin = ?")
            .bind(plugin.as_str())
            .execute(&mut *tx)
            .await?;
        for r in rows {
            sqlx::query(concat!(
                "INSERT INTO records (",
                columns!(),
                ") VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?)"
            ))
            .bind(&r.plugin)
            .bind(&r.subject)
            .bind(&r.collection)
            .bind(&r.id)
            .bind(&r.data_class)
            .bind(r.private)
            .bind(r.schema)
            .bind(&r.body)
            .bind(&r.created_at)
            .bind(&r.updated_at)
            .execute(&mut *tx)
            .await?;
        }
        tx.commit().await?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use chrono::DateTime;
    use serde_json::json;

    use super::*;
    use crate::{MasterKey, Store};

    fn at(s: &str) -> Timestamp {
        DateTime::parse_from_rfc3339(s).unwrap()
    }

    fn scope(plugin: &str, subject: &str) -> RecordScope {
        RecordScope::owner(
            PluginId::parse(plugin).unwrap(),
            Subject::parse(subject).unwrap(),
        )
    }

    fn opts(class: DataClass) -> PutOptions {
        PutOptions {
            data_class: class,
            private: false,
            schema: 1,
        }
    }

    async fn store() -> Store {
        Store::open_in_memory(&MasterKey::from_bytes([7; 32]))
            .await
            .unwrap()
    }

    #[tokio::test]
    async fn put_get_round_trip_keeps_created_at() {
        let store = store().await;
        let r = store.records();
        let s = scope("car-care", "h_home1");
        let body = json!({ "label": "Family car", "odometer": 44210 });
        let first = r
            .put(
                &s,
                "vehicles",
                "v1",
                &body,
                opts(DataClass::Personal),
                at("2026-11-30T10:00:00Z"),
            )
            .await
            .unwrap();
        assert_eq!(first.created_at, first.updated_at);
        let body2 = json!({ "label": "Family car", "odometer": 45000 });
        r.put(
            &s,
            "vehicles",
            "v1",
            &body2,
            opts(DataClass::Personal),
            at("2026-12-01T10:00:00Z"),
        )
        .await
        .unwrap();
        let got = r.get(&s, "vehicles", "v1").await.unwrap().unwrap();
        assert_eq!(got.body, body2);
        assert_eq!(got.created_at, at("2026-11-30T10:00:00Z"));
        assert_eq!(got.updated_at, at("2026-12-01T10:00:00Z"));

        let json = serde_json::to_value(&got).unwrap();
        assert_eq!(json["plugin"], "car-care");
        assert_eq!(json["subject"], "h_home1");
        assert_eq!(json["created_at"], "2026-11-30T10:00:00.000Z");
        assert_eq!(json["private"], false);
    }

    #[tokio::test]
    async fn scoped_by_plugin_and_subject() {
        let store = store().await;
        let r = store.records();
        let now = at("2026-12-01T10:00:00Z");
        let a = scope("car-care", "h_home1");
        r.put(
            &a,
            "vehicles",
            "v1",
            &json!({}),
            opts(DataClass::Personal),
            now,
        )
        .await
        .unwrap();
        for other in [
            scope("car-care", "h_home2"),
            scope("shopper", "h_home1"),
            scope("car-care", "m_parent1"),
        ] {
            assert!(r.get(&other, "vehicles", "v1").await.unwrap().is_none());
            assert!(
                r.query(&other, "vehicles", &Filter::default())
                    .await
                    .unwrap()
                    .is_empty()
            );
            assert!(!r.delete(&other, "vehicles", "v1").await.unwrap());
        }
        assert_eq!(
            r.query(&a, "vehicles", &Filter::default())
                .await
                .unwrap()
                .len(),
            1
        );
        assert!(r.delete(&a, "vehicles", "v1").await.unwrap());
        assert!(r.get(&a, "vehicles", "v1").await.unwrap().is_none());
    }

    #[tokio::test]
    async fn sensitive_bodies_are_sealed_and_bound_to_their_row() {
        let store = store().await;
        let r = store.records();
        let s = scope("health-coach", "m_grandparent1");
        let body = json!({ "blood_pressure_band": "elevated", "note": "unique-marker-73" });
        r.put(
            &s,
            "checkins",
            "c1",
            &body,
            opts(DataClass::Sensitive),
            at("2026-12-01T10:00:00Z"),
        )
        .await
        .unwrap();
        let (raw,): (Vec<u8>,) = sqlx::query_as("SELECT body FROM records WHERE id = 'c1'")
            .fetch_one(store.pool())
            .await
            .unwrap();
        assert!(!String::from_utf8_lossy(&raw).contains("unique-marker-73"));
        assert_eq!(
            r.get(&s, "checkins", "c1").await.unwrap().unwrap().body,
            body
        );
        // Filters see the decrypted body.
        let f = Filter::from_json(&json!({ "where": [{ "field": "blood_pressure_band", "op": "eq", "value": "elevated" }] })).unwrap();
        assert_eq!(r.query(&s, "checkins", &f).await.unwrap().len(), 1);

        // Moved to another row, the ciphertext no longer opens.
        sqlx::query("UPDATE records SET id = 'c2' WHERE id = 'c1'")
            .execute(store.pool())
            .await
            .unwrap();
        assert!(matches!(
            r.get(&s, "checkins", "c2").await,
            Err(StoreError::Crypto)
        ));

        // A personal body is plain JSON.
        r.put(
            &s,
            "habits",
            "h1",
            &json!({ "label": "plain-marker" }),
            opts(DataClass::Personal),
            at("2026-12-01T10:00:00Z"),
        )
        .await
        .unwrap();
        let (raw,): (Vec<u8>,) = sqlx::query_as("SELECT body FROM records WHERE id = 'h1'")
            .fetch_one(store.pool())
            .await
            .unwrap();
        assert!(String::from_utf8_lossy(&raw).contains("plain-marker"));
    }

    #[tokio::test]
    async fn private_records_are_hidden_from_others() {
        let store = store().await;
        let r = store.records();
        let s = scope("career-skill-coach", "m_kid1");
        let now = at("2026-12-01T10:00:00Z");
        let private = PutOptions {
            private: true,
            ..opts(DataClass::Personal)
        };
        r.put(&s, "notes", "secret", &json!({ "t": 1 }), private, now)
            .await
            .unwrap();
        r.put(
            &s,
            "notes",
            "open",
            &json!({ "t": 2 }),
            opts(DataClass::Personal),
            now,
        )
        .await
        .unwrap();

        let others = RecordScope {
            visibility: Visibility::OthersView,
            ..s.clone()
        };
        assert!(r.get(&others, "notes", "secret").await.unwrap().is_none());
        let seen = r.query(&others, "notes", &Filter::default()).await.unwrap();
        assert_eq!(
            seen.iter().map(|x| x.id.as_str()).collect::<Vec<_>>(),
            ["open"]
        );
        assert!(matches!(
            r.put(
                &others,
                "notes",
                "secret",
                &json!({}),
                opts(DataClass::Personal),
                now
            )
            .await,
            Err(StoreError::NotFound)
        ));
        assert!(!r.delete(&others, "notes", "secret").await.unwrap());
        assert!(r.get(&s, "notes", "secret").await.unwrap().is_some());
        assert_eq!(
            r.query(&s, "notes", &Filter::default())
                .await
                .unwrap()
                .len(),
            2
        );
    }

    #[tokio::test]
    async fn refuses_bad_input() {
        let store = store().await;
        let r = store.records();
        let s = scope("car-care", "h_home1");
        let now = at("2026-12-01T10:00:00Z");
        let o = opts(DataClass::Personal);
        for (collection, id, body) in [
            ("Vehicles", "v1", json!({})),
            ("vehicles", "", json!({})),
            ("vehicles", "../x", json!({})),
            ("vehicles", "v1", json!([1])),
            (
                "vehicles",
                "v1",
                json!({ "big": "x".repeat(MAX_BODY_BYTES) }),
            ),
        ] {
            assert!(
                matches!(
                    r.put(&s, collection, id, &body, o, now).await,
                    Err(StoreError::Invalid(_))
                ),
                "{collection}/{id} accepted"
            );
        }
        assert!(
            r.put(
                &s,
                "vehicles",
                "v1",
                &json!({}),
                PutOptions { schema: 0, ..o },
                now
            )
            .await
            .is_err()
        );
    }

    #[tokio::test]
    async fn snapshot_and_restore_a_plugin() {
        let store = store().await;
        let r = store.records();
        let now = at("2026-12-01T10:00:00Z");
        let a = scope("car-care", "h_home1");
        let other = scope("shopper", "h_home1");
        r.put(
            &a,
            "vehicles",
            "v1",
            &json!({ "v": 1 }),
            opts(DataClass::Sensitive),
            now,
        )
        .await
        .unwrap();
        r.put(
            &other,
            "ideas",
            "i1",
            &json!({}),
            opts(DataClass::Public),
            now,
        )
        .await
        .unwrap();
        let snapshot = r.raw_all(&a.plugin).await.unwrap();
        assert_eq!(snapshot.len(), 1);

        r.put(
            &a,
            "vehicles",
            "v1",
            &json!({ "v": 2 }),
            opts(DataClass::Sensitive),
            now,
        )
        .await
        .unwrap();
        r.put(
            &a,
            "vehicles",
            "v2",
            &json!({}),
            opts(DataClass::Personal),
            now,
        )
        .await
        .unwrap();
        assert_eq!(r.count(&a.plugin).await.unwrap(), 2);
        assert_eq!(
            r.subjects(&a.plugin).await.unwrap(),
            std::slice::from_ref(&a.subject)
        );

        r.replace_all(&a.plugin, &snapshot).await.unwrap();
        assert_eq!(r.count(&a.plugin).await.unwrap(), 1);
        assert_eq!(
            r.get(&a, "vehicles", "v1").await.unwrap().unwrap().body,
            json!({ "v": 1 })
        );
        assert_eq!(
            r.count(&other.plugin).await.unwrap(),
            1,
            "other plugins untouched"
        );
        assert!(r.replace_all(&other.plugin, &snapshot).await.is_err());
    }
}
