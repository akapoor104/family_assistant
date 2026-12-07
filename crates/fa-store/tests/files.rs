//! Attachments: sealed on disk, limited, linked to records and removed
//! with them.

use chrono::DateTime;
use fa_core::{DataClass, MemberId, PluginId, Subject, Timestamp};
use fa_store::{
    MAX_FILE_BYTES, MasterKey, NewFile, PutOptions, RecordScope, Store, StoreError, StoredFile,
};
use serde_json::json;

fn at(s: &str) -> Timestamp {
    DateTime::parse_from_rfc3339(s).unwrap()
}

const NOW: &str = "2027-01-04T09:00:00+00:00";
const TEXT: &[u8] = b"Dishwasher warranty: 5 years from purchase.";

fn new_file(plugin: &str, subject: &str) -> NewFile {
    NewFile {
        plugin: PluginId::parse(plugin).unwrap(),
        subject: Subject::parse(subject).unwrap(),
        name: "warranty.txt".into(),
        data_class: DataClass::Personal,
        uploaded_by: MemberId::parse("m_ana").unwrap(),
    }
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

async fn exists(store: &Store, f: &StoredFile) -> bool {
    store.files().get(&f.id).await.unwrap().is_some()
}

#[tokio::test]
async fn stored_sealed_beside_the_database() {
    let dir = tempfile::tempdir().unwrap();
    let key = MasterKey::from_bytes([7; 32]);
    let store = Store::open(&dir.path().join("fa.db"), &key).await.unwrap();
    let f = store
        .files()
        .put(new_file("appliances", "m_ana"), TEXT, at(NOW))
        .await
        .unwrap();
    assert_eq!(f.media_type, "text/plain");
    assert_eq!(f.size, TEXT.len() as u64);
    assert!(f.id.as_str().starts_with("fil_"));

    let on_disk = std::fs::read(dir.path().join("files").join(f.id.as_str())).unwrap();
    assert!(
        !on_disk.windows(10).any(|w| w == &TEXT[..10]),
        "bytes are encrypted"
    );
    assert_eq!(&*store.files().read(&f).await.unwrap().unwrap(), TEXT);
    assert_eq!(
        f.to_ref(),
        json!({ "id": f.id, "name": "warranty.txt", "type": "text/plain", "size": TEXT.len(),
                "data_class": "personal", "uploaded_by": "m_ana", "at": "2027-01-04T09:00:00Z" })
    );
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = std::fs::metadata(dir.path().join("files"))
            .unwrap()
            .permissions()
            .mode();
        assert_eq!(mode & 0o777, 0o700);
    }
    store.close().await;

    // Another key cannot open them.
    let other = Store::open(&dir.path().join("fa.db"), &MasterKey::from_bytes([8; 32]))
        .await
        .unwrap();
    let again = other.files().get(&f.id).await.unwrap().unwrap();
    assert!(matches!(
        other.files().read(&again).await,
        Err(StoreError::Crypto)
    ));
}

#[tokio::test]
async fn size_and_type_limits() {
    let store = Store::open_in_memory(&MasterKey::from_bytes([1; 32]))
        .await
        .unwrap();
    let files = store.files();
    let too_big = vec![b'a'; MAX_FILE_BYTES + 1];
    assert!(matches!(
        files
            .put(new_file("appliances", "m_ana"), &too_big, at(NOW))
            .await,
        Err(StoreError::Invalid(_))
    ));
    assert!(matches!(
        files
            .put(new_file("appliances", "m_ana"), b"MZ\x90\0\x03", at(NOW))
            .await,
        Err(StoreError::Invalid(_))
    ));
    let png = files
        .put(
            new_file("appliances", "m_ana"),
            b"\x89PNG\r\n\x1A\n\0\0\0\rIHDR",
            at(NOW),
        )
        .await
        .unwrap();
    assert_eq!(png.media_type, "image/png");
    let max = vec![b'a'; MAX_FILE_BYTES];
    files
        .put(new_file("appliances", "m_ana"), &max, at(NOW))
        .await
        .unwrap();
}

#[tokio::test]
async fn deleted_with_their_record() {
    let store = Store::open_in_memory(&MasterKey::from_bytes([1; 32]))
        .await
        .unwrap();
    let (files, records) = (store.files(), store.records());
    let s = scope("appliances", "m_ana");
    let a = files
        .put(new_file("appliances", "m_ana"), TEXT, at(NOW))
        .await
        .unwrap();
    let b = files
        .put(new_file("appliances", "m_ana"), TEXT, at(NOW))
        .await
        .unwrap();

    // Linked by any string in the body, sealed or not.
    records
        .put(
            &s,
            "items",
            "dishwasher",
            &json!({ "receipt": a.to_ref(), "photos": [b.id] }),
            opts(DataClass::Sensitive),
            at(NOW),
        )
        .await
        .unwrap();
    assert!(files.get(&a.id).await.unwrap().unwrap().linked);

    // Dropping a reference removes that file only.
    records
        .put(
            &s,
            "items",
            "dishwasher",
            &json!({ "receipt": a.to_ref() }),
            opts(DataClass::Sensitive),
            at(NOW),
        )
        .await
        .unwrap();
    assert!(exists(&store, &a).await);
    assert!(!exists(&store, &b).await);

    // A file named by two records stays until both are gone.
    records
        .put(
            &s,
            "items",
            "dryer",
            &json!({ "same_receipt": a.id }),
            opts(DataClass::Personal),
            at(NOW),
        )
        .await
        .unwrap();
    assert!(records.delete(&s, "items", "dishwasher").await.unwrap());
    assert!(exists(&store, &a).await);
    assert!(records.delete(&s, "items", "dryer").await.unwrap());
    assert!(!exists(&store, &a).await);
    assert!(files.read(&a).await.unwrap().is_none(), "bytes removed too");
}

#[tokio::test]
async fn another_plugin_or_subject_cannot_claim_a_file() {
    let store = Store::open_in_memory(&MasterKey::from_bytes([1; 32]))
        .await
        .unwrap();
    let f = store
        .files()
        .put(new_file("appliances", "m_ana"), TEXT, at(NOW))
        .await
        .unwrap();
    for s in [scope("vehicles", "m_ana"), scope("appliances", "m_ben")] {
        store
            .records()
            .put(
                &s,
                "x",
                "1",
                &json!({ "f": f.id }),
                opts(DataClass::Personal),
                at(NOW),
            )
            .await
            .unwrap();
    }
    assert!(!store.files().get(&f.id).await.unwrap().unwrap().linked);
    assert!(
        store
            .files()
            .get_in(
                &PluginId::parse("vehicles").unwrap(),
                &Subject::parse("m_ana").unwrap(),
                &f.id
            )
            .await
            .unwrap()
            .is_none()
    );
}

#[tokio::test]
async fn the_sweep_removes_unclaimed_uploads_and_keeps_the_rest() {
    let store = Store::open_in_memory(&MasterKey::from_bytes([1; 32]))
        .await
        .unwrap();
    let s = scope("appliances", "m_ana");
    let kept = store
        .files()
        .put(new_file("appliances", "m_ana"), TEXT, at(NOW))
        .await
        .unwrap();
    let pending = store
        .files()
        .put(new_file("appliances", "m_ana"), TEXT, at(NOW))
        .await
        .unwrap();
    store
        .records()
        .put(
            &s,
            "items",
            "1",
            &json!({ "f": kept.id }),
            opts(DataClass::Personal),
            at(NOW),
        )
        .await
        .unwrap();

    assert_eq!(
        store
            .files()
            .sweep(at("2027-01-05T08:59:00+00:00"))
            .await
            .unwrap(),
        0
    );
    assert_eq!(
        store
            .files()
            .sweep(at("2027-01-05T09:01:00+00:00"))
            .await
            .unwrap(),
        1
    );
    assert!(exists(&store, &kept).await);
    assert!(!exists(&store, &pending).await);

    // A rollback deletes and re-inserts a plugin's rows: links survive.
    let rows = store
        .records()
        .raw_all(&PluginId::parse("appliances").unwrap())
        .await
        .unwrap();
    store
        .records()
        .replace_all(&PluginId::parse("appliances").unwrap(), &rows)
        .await
        .unwrap();
    store
        .files()
        .sweep(at("2027-02-01T00:00:00+00:00"))
        .await
        .unwrap();
    assert!(exists(&store, &kept).await);

    // Rolled back past the record: the file is dead and swept.
    store
        .records()
        .replace_all(&PluginId::parse("appliances").unwrap(), &[])
        .await
        .unwrap();
    assert_eq!(
        store
            .files()
            .sweep(at("2027-02-01T00:00:00+00:00"))
            .await
            .unwrap(),
        1
    );
    assert!(!exists(&store, &kept).await);
}
