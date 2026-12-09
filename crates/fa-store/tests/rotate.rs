//! Master key rotation: re-sealing, re-runs after an interruption, and the
//! refusal while another process has the database open.

use std::path::Path;

use fa_core::{DataClass, MemberId, PluginId, Subject, Timestamp};
use fa_store::rotate;
use fa_store::{MasterKey, NewFile, PutOptions, RecordScope, Store, StoreError};
use serde_json::json;

const OLD: [u8; 32] = [1; 32];
const NEW: [u8; 32] = [2; 32];

fn now() -> Timestamp {
    chrono::DateTime::parse_from_rfc3339("2026-12-08T10:00:00Z").unwrap()
}

fn scope() -> RecordScope {
    RecordScope::owner(
        PluginId::parse("budget").unwrap(),
        Subject::parse("m_parent1").unwrap(),
    )
}

async fn fill(db: &Path) -> String {
    let store = Store::open(db, &MasterKey::from_bytes(OLD)).await.unwrap();
    store
        .secrets()
        .put("google.token", b"tok-123", now())
        .await
        .unwrap();
    store
        .records()
        .put(
            &scope(),
            "accounts",
            "a1",
            &json!({"balance": 1234}),
            PutOptions {
                data_class: DataClass::Sensitive,
                private: false,
                schema: 1,
            },
            now(),
        )
        .await
        .unwrap();
    let file = store
        .files()
        .put(
            NewFile {
                plugin: PluginId::parse("budget").unwrap(),
                subject: Subject::parse("m_parent1").unwrap(),
                name: "statement.txt".into(),
                data_class: DataClass::Sensitive,
                uploaded_by: MemberId::parse("m_parent1").unwrap(),
            },
            b"statement bytes",
            now(),
        )
        .await
        .unwrap();
    store
        .ai_budget()
        .cache_put(
            "k1",
            "classify",
            "{\"answer\":1}",
            now(),
            now() + chrono::Duration::days(1),
            100,
        )
        .await
        .unwrap();
    store.close().await;
    file.id.to_string()
}

async fn read_all(db: &Path, key: [u8; 32], file_id: &str) -> Result<(), StoreError> {
    let store = Store::open(db, &MasterKey::from_bytes(key)).await?;
    let result = async {
        assert_eq!(
            &*store.secrets().get("google.token").await?.unwrap(),
            b"tok-123"
        );
        let r = store
            .records()
            .get(&scope(), "accounts", "a1")
            .await?
            .unwrap();
        assert_eq!(r.body, json!({"balance": 1234}));
        let f = store
            .files()
            .get(&fa_core::FileId::parse(file_id).unwrap())
            .await?
            .unwrap();
        assert_eq!(&*store.files().read(&f).await?.unwrap(), b"statement bytes");
        let cached = store.ai_budget().cache_get("k1", now()).await?;
        assert_eq!(cached.as_deref(), Some("{\"answer\":1}"));
        Ok(())
    }
    .await;
    store.close().await;
    result
}

#[tokio::test]
async fn rotation_moves_everything_to_the_new_key() {
    let dir = tempfile::tempdir().unwrap();
    let db = dir.path().join("fa.db");
    let file_id = fill(&db).await;
    read_all(&db, OLD, &file_id).await.unwrap();

    let (old, new) = (MasterKey::from_bytes(OLD), MasterKey::from_bytes(NEW));
    let report = rotate::rotate(&db, &old, &new).await.unwrap();
    assert_eq!(report.values, 4);
    assert_eq!(report.resealed, 4);

    // The marker keeps the server out until the key files are swapped.
    assert!(rotate::marker_exists(&db));
    assert!(matches!(
        Store::open(&db, &new).await,
        Err(StoreError::Conflict(_))
    ));
    rotate::clear_marker(&db).unwrap();

    read_all(&db, NEW, &file_id).await.unwrap();
    assert!(read_all(&db, OLD, &file_id).await.is_err());
    assert_eq!(rotate::verify(&db, &new).await.unwrap().values, 4);
    assert!(rotate::verify(&db, &old).await.is_err());
    // No staged files are left behind.
    let leftovers = std::fs::read_dir(dir.path().join("files"))
        .unwrap()
        .filter(|e| {
            e.as_ref()
                .unwrap()
                .file_name()
                .to_string_lossy()
                .ends_with(".rot")
        })
        .count();
    assert_eq!(leftovers, 0);
}

#[tokio::test]
async fn a_wrong_old_key_changes_nothing() {
    let dir = tempfile::tempdir().unwrap();
    let db = dir.path().join("fa.db");
    let file_id = fill(&db).await;

    let wrong = MasterKey::from_bytes([9; 32]);
    let new = MasterKey::from_bytes(NEW);
    assert!(rotate::rotate(&db, &wrong, &new).await.is_err());
    // The old key still works for everything; only the marker is left.
    rotate::clear_marker(&db).unwrap();
    read_all(&db, OLD, &file_id).await.unwrap();
}

#[tokio::test]
async fn an_interrupted_rotation_is_finished_by_running_it_again() {
    let dir = tempfile::tempdir().unwrap();
    let db = dir.path().join("fa.db");
    let file_id = fill(&db).await;
    let (old, new) = (MasterKey::from_bytes(OLD), MasterKey::from_bytes(NEW));

    // The attachment as it was before; the database commit happened but the
    // process died before the file was swapped in.
    let path = dir.path().join("files").join(&file_id);
    let before = std::fs::read(&path).unwrap();
    rotate::rotate(&db, &old, &new).await.unwrap();
    std::fs::write(&path, before).unwrap();

    assert!(rotate::marker_exists(&db));
    assert!(read_all(&db, NEW, &file_id).await.is_err());

    let report = rotate::rotate(&db, &old, &new).await.unwrap();
    assert_eq!(report.values, 4);
    assert_eq!(report.resealed, 1, "only the attachment was still old");
    rotate::clear_marker(&db).unwrap();
    read_all(&db, NEW, &file_id).await.unwrap();
}

#[tokio::test]
async fn refuses_while_the_server_has_the_database_open() {
    let dir = tempfile::tempdir().unwrap();
    let db = dir.path().join("fa.db");
    let file_id = fill(&db).await;
    let running = Store::open(&db, &MasterKey::from_bytes(OLD)).await.unwrap();
    // Keep a connection busy, as a live server does.
    running.secrets().names().await.unwrap();

    let err = rotate::rotate(
        &db,
        &MasterKey::from_bytes(OLD),
        &MasterKey::from_bytes(NEW),
    )
    .await
    .unwrap_err();
    assert!(matches!(err, StoreError::Conflict(_)), "{err}");
    assert!(rotate::ensure_offline(&db).await.is_err());
    running.close().await;
    rotate::ensure_offline(&db).await.unwrap();
    rotate::clear_marker(&db).unwrap();
    read_all(&db, OLD, &file_id).await.unwrap();
}
