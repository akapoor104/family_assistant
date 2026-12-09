//! Operations commands with the real binary: `key rotate` and `prune`.

use std::path::Path;
use std::process::{Command, Output, Stdio};

use fa_core::{DataClass, MemberId, PluginId, Subject};
use fa_store::{MasterKey, NewFile, PutOptions, RecordScope, Store};
use serde_json::json;

fn fa_cli(args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_fa-cli"))
        .args(args)
        .env_clear()
        .stdin(Stdio::null())
        .output()
        .unwrap()
}

fn ok(out: &Output) -> String {
    assert!(
        out.status.success(),
        "fa-cli failed\nstdout:\n{}\nstderr:\n{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8(out.stdout.clone()).unwrap()
}

fn failed(out: &Output) -> String {
    assert!(!out.status.success(), "fa-cli should have failed");
    String::from_utf8(out.stderr.clone()).unwrap()
}

fn s(p: &Path) -> &str {
    p.to_str().unwrap()
}

fn scope() -> RecordScope {
    RecordScope::owner(
        PluginId::parse("budget").unwrap(),
        Subject::parse("m_parent1").unwrap(),
    )
}

struct Fixture {
    _dir: tempfile::TempDir,
    key_file: std::path::PathBuf,
    data: std::path::PathBuf,
    backups: std::path::PathBuf,
    recipient: String,
    file_id: fa_core::FileId,
}

async fn fixture() -> Fixture {
    let dir = tempfile::tempdir().unwrap();
    let key_file = dir.path().join("secrets/master.key");
    let data = dir.path().join("data");
    let backups = dir.path().join("backups");
    let out = ok(&fa_cli(&[
        "setup",
        "--key-file",
        s(&key_file),
        "--sheet-stored",
    ]));
    let recipient = out
        .lines()
        .find_map(|l| l.strip_prefix("FA_BACKUP_RECIPIENT="))
        .unwrap()
        .to_owned();
    std::fs::create_dir_all(&data).unwrap();
    let key = fa_server_key(&key_file);
    let store = Store::open(&data.join("fa.db"), &key).await.unwrap();
    let now = chrono::Utc::now().fixed_offset();
    store
        .secrets()
        .put("google.client_secret", b"not-a-real-secret", now)
        .await
        .unwrap();
    store
        .records()
        .put(
            &scope(),
            "accounts",
            "a1",
            &json!({"balance": 1}),
            PutOptions {
                data_class: DataClass::Sensitive,
                private: false,
                schema: 1,
            },
            now,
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
            now,
        )
        .await
        .unwrap();
    store.close().await;
    Fixture {
        _dir: dir,
        key_file,
        data,
        backups,
        recipient,
        file_id: file.id,
    }
}

fn fa_server_key(path: &Path) -> MasterKey {
    let bytes: [u8; 32] = std::fs::read(path).unwrap().try_into().unwrap();
    MasterKey::from_bytes(bytes)
}

async fn reads_everything(f: &Fixture, key: &MasterKey) -> bool {
    let Ok(store) = Store::open(&f.data.join("fa.db"), key).await else {
        return false;
    };
    let result = async {
        let secret = store.secrets().get("google.client_secret").await.ok()??;
        let record = store
            .records()
            .get(&scope(), "accounts", "a1")
            .await
            .ok()??;
        let file = store.files().get(&f.file_id).await.ok()??;
        let bytes = store.files().read(&file).await.ok()??;
        Some(
            &*secret == b"not-a-real-secret"
                && record.body == json!({"balance": 1})
                && &*bytes == b"statement bytes",
        )
    }
    .await;
    store.close().await;
    result == Some(true)
}

fn rotate_args(f: &Fixture) -> Vec<&str> {
    vec![
        "key",
        "rotate",
        "--key-file",
        s(&f.key_file),
        "--data-dir",
        s(&f.data),
        "--to",
        s(&f.backups),
        "--recipient",
        &f.recipient,
    ]
}

#[tokio::test(flavor = "multi_thread")]
async fn key_rotate_moves_the_store_to_a_new_key() {
    let f = fixture().await;
    let old = fa_server_key(&f.key_file);
    assert!(reads_everything(&f, &old).await);

    // Without a way to take a backup it refuses, and changes nothing.
    let err = failed(&fa_cli(&[
        "key",
        "rotate",
        "--key-file",
        s(&f.key_file),
        "--data-dir",
        s(&f.data),
    ]));
    assert!(err.contains("backup"), "{err}");
    assert!(reads_everything(&f, &old).await);

    // A running server (an open store) is refused.
    let running = Store::open(&f.data.join("fa.db"), &old).await.unwrap();
    let err = failed(&fa_cli(&rotate_args(&f)));
    assert!(err.contains("stop the server"), "{err}");
    running.close().await;
    assert!(!f.key_file.with_extension("key.new").exists());

    let out = ok(&fa_cli(&rotate_args(&f)));
    assert!(out.contains("backup taken first"), "{out}");
    assert!(out.contains("1. MASTER KEY"), "{out}");
    assert!(out.contains("different"), "{out}");
    assert_eq!(std::fs::read_dir(&f.backups).unwrap().count(), 1);

    let new = fa_server_key(&f.key_file);
    assert_ne!(new.as_bytes(), old.as_bytes());
    let old_file = f.key_file.with_extension("key.old");
    assert_eq!(std::fs::read(&old_file).unwrap(), old.as_bytes());
    assert!(!f.key_file.with_extension("key.new").exists());
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        for p in [&f.key_file, &old_file] {
            assert_eq!(
                std::fs::metadata(p).unwrap().permissions().mode() & 0o777,
                0o600
            );
        }
    }
    assert!(reads_everything(&f, &new).await);
    assert!(!reads_everything(&f, &old).await);

    // Another rotation is refused while .old is still there.
    let err = failed(&fa_cli(&rotate_args(&f)));
    assert!(err.contains("already exists"), "{err}");
}

#[tokio::test(flavor = "multi_thread")]
async fn an_interrupted_rotation_is_finished_by_running_it_again() {
    let f = fixture().await;
    let old = fa_server_key(&f.key_file);
    // The new key was written and the database committed, but the process
    // died before the attachment was swapped and before the key files were.
    let new = MasterKey::from_bytes([0x42; 32]);
    let new_file = f.key_file.with_extension("key.new");
    std::fs::write(&new_file, new.as_bytes()).unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&new_file, std::fs::Permissions::from_mode(0o600)).unwrap();
    }
    let db = f.data.join("fa.db");
    let path = f.data.join("files").join(f.file_id.as_str());
    let before = std::fs::read(&path).unwrap();
    fa_store::rotate::rotate(&db, &old, &new).await.unwrap();
    std::fs::write(&path, before).unwrap();

    // The server cannot start on the half-rotated store.
    assert!(Store::open(&db, &new).await.is_err());
    // A backup of it is refused too.
    let err = failed(&fa_cli(&[
        "backup",
        "--data-dir",
        s(&f.data),
        "--to",
        s(&f.backups),
        "--recipient",
        &f.recipient,
    ]));
    assert!(err.contains("interrupted"), "{err}");

    let out = ok(&fa_cli(&rotate_args(&f)));
    assert!(out.contains("re-encrypted 1 of"), "{out}");
    assert_eq!(fa_server_key(&f.key_file).as_bytes(), new.as_bytes());
    assert!(reads_everything(&f, &new).await);
    assert!(!reads_everything(&f, &old).await);
}

#[tokio::test(flavor = "multi_thread")]
async fn prune_counts_with_dry_run_and_removes_otherwise() {
    let f = fixture().await;
    let db = f.data.join("fa.db");
    let key = fa_server_key(&f.key_file);
    let store = Store::open(&db, &key).await.unwrap();
    sqlx::query(
        "INSERT INTO events (id, topic, owner, source, data_class, at, payload, created_at) \
         VALUES ('evt_old', 't.x', 'h_home1', 'core', 'public', '2020-01-01T00:00:00.000Z', \
         '{}', '2020-01-01T00:00:00.000Z')",
    )
    .execute(store.pool())
    .await
    .unwrap();
    store.close().await;

    let args = |extra: &'static str| {
        let mut v = vec![
            "prune",
            "--data-dir",
            s(&f.data),
            "--key-file",
            s(&f.key_file),
        ];
        v.push(extra);
        v
    };
    let out = ok(&fa_cli(&args("--dry-run")));
    assert!(out.contains("would remove 1 finished events"), "{out}");
    let out = ok(&fa_cli(&args("--dry-run")));
    assert!(out.contains("would remove 1 finished events"), "{out}");
    let out = ok(&fa_cli(&[
        "prune",
        "--data-dir",
        s(&f.data),
        "--key-file",
        s(&f.key_file),
    ]));
    assert!(out.contains("removed 1 finished events"), "{out}");
    let out = ok(&fa_cli(&[
        "prune",
        "--data-dir",
        s(&f.data),
        "--key-file",
        s(&f.key_file),
    ]));
    assert!(out.contains("removed 0 rows in all"), "{out}");
    assert!(reads_everything(&f, &key).await);
}
