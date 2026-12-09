//! `fa-cli member export` and `member delete` with the real binary, against a
//! data folder and key file like the server's.

use std::io::Write;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};

use chrono::DateTime;
use fa_core::{DataClass, MemberId, Mode, PluginId, Role, Subject};
use fa_store::{MasterKey, NewMember, PutOptions, RecordScope, Store};

const KEY: [u8; 32] = [7; 32];

fn mid(s: &str) -> MemberId {
    MemberId::parse(s).unwrap()
}

/// A data folder with two admins, Ann and Ben, and a sensitive record each.
async fn setup(dir: &Path) -> (PathBuf, PathBuf) {
    let data = dir.join("data");
    std::fs::create_dir(&data).unwrap();
    let key = dir.join("master.key");
    std::fs::write(&key, KEY).unwrap();
    std::fs::set_permissions(&key, std::fs::Permissions::from_mode(0o600)).unwrap();
    let store = Store::open(&data.join("fa.db"), &MasterKey::from_bytes(KEY))
        .await
        .unwrap();
    let now = DateTime::parse_from_rfc3339("2026-12-08T10:00:00Z").unwrap();
    for (id, name) in [("m_ann", "Ann Lee"), ("m_ben", "Ben")] {
        store
            .members()
            .insert(
                NewMember {
                    id: mid(id),
                    name: name.into(),
                    role: Role::Admin,
                    mode: Mode::Standard,
                    birth_year: None,
                    email: Some(format!("{id}@example.org")),
                },
                now,
            )
            .await
            .unwrap();
        store
            .records()
            .put(
                &RecordScope::owner(PluginId::parse("notes").unwrap(), Subject::Member(mid(id))),
                "items",
                "r1",
                &serde_json::json!({"text": format!("secret of {id}")}),
                PutOptions {
                    data_class: DataClass::Sensitive,
                    private: false,
                    schema: 1,
                },
                now,
            )
            .await
            .unwrap();
    }
    store.close().await;
    (data, key)
}

fn cli(args: &[&str], data: &Path, key: &Path, stdin: &str) -> Output {
    let mut child = Command::new(env!("CARGO_BIN_EXE_fa-cli"))
        .args(args)
        .arg("--data-dir")
        .arg(data)
        .arg("--key-file")
        .arg(key)
        .env_clear()
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    child
        .stdin
        .take()
        .unwrap()
        .write_all(stdin.as_bytes())
        .unwrap();
    child.wait_with_output().unwrap()
}

async fn member_count(data: &Path) -> usize {
    let store = Store::open(&data.join("fa.db"), &MasterKey::from_bytes(KEY))
        .await
        .unwrap();
    let n = store.members().list().await.unwrap().len();
    store.close().await;
    n
}

#[tokio::test]
async fn export_writes_a_private_archive_with_the_members_data_only() {
    let dir = tempfile::tempdir().unwrap();
    let (data, key) = setup(dir.path()).await;
    let out = dir.path().join("ann.tar");
    let res = cli(
        &["member", "export", "m_ann", "--out", out.to_str().unwrap()],
        &data,
        &key,
        "",
    );
    assert!(
        res.status.success(),
        "{}",
        String::from_utf8_lossy(&res.stderr)
    );
    assert!(String::from_utf8_lossy(&res.stderr).contains("NOT encrypted"));
    let mode = std::fs::metadata(&out).unwrap().permissions().mode() & 0o777;
    assert_eq!(mode, 0o600);
    let bytes = std::fs::read(&out).unwrap();
    let mut text = String::new();
    for e in tar::Archive::new(bytes.as_slice()).entries().unwrap() {
        let mut e = e.unwrap();
        std::io::Read::read_to_string(&mut e, &mut text).unwrap();
    }
    assert!(text.contains("secret of m_ann"));
    assert!(!text.contains("secret of m_ben"));
    // A second run does not overwrite the file.
    let again = cli(
        &["member", "export", "m_ann", "--out", out.to_str().unwrap()],
        &data,
        &key,
        "",
    );
    assert!(!again.status.success());
    // An unknown member leaves no file behind.
    let none = dir.path().join("none.tar");
    let res = cli(
        &["member", "export", "m_zed", "--out", none.to_str().unwrap()],
        &data,
        &key,
        "",
    );
    assert!(!res.status.success());
    assert!(!none.exists());
}

#[tokio::test]
async fn delete_needs_the_members_name_or_their_id() {
    let dir = tempfile::tempdir().unwrap();
    let (data, key) = setup(dir.path()).await;

    let res = cli(&["member", "delete", "m_ann"], &data, &key, "Ann\n");
    assert!(!res.status.success());
    assert!(String::from_utf8_lossy(&res.stderr).contains("did not match"));
    assert_eq!(member_count(&data).await, 2);

    let res = cli(
        &["member", "delete", "m_ann", "--confirm", "m_ben"],
        &data,
        &key,
        "",
    );
    assert!(!res.status.success());
    assert_eq!(member_count(&data).await, 2);

    let res = cli(&["member", "delete", "m_ann"], &data, &key, "Ann Lee\n");
    assert!(
        res.status.success(),
        "{}",
        String::from_utf8_lossy(&res.stderr)
    );
    assert!(String::from_utf8_lossy(&res.stderr).contains("backups"));
    assert!(String::from_utf8_lossy(&res.stdout).contains("backups"));
    assert_eq!(member_count(&data).await, 1);

    // Ben is now the last admin.
    let res = cli(
        &["member", "delete", "m_ben", "--confirm", "m_ben"],
        &data,
        &key,
        "",
    );
    assert!(!res.status.success());
    assert!(String::from_utf8_lossy(&res.stderr).contains("last admin"));
    assert_eq!(member_count(&data).await, 1);
}

#[tokio::test]
async fn delete_with_the_id_flag_works_for_scripts() {
    let dir = tempfile::tempdir().unwrap();
    let (data, key) = setup(dir.path()).await;
    let res = cli(
        &["member", "delete", "m_ben", "--confirm", "m_ben"],
        &data,
        &key,
        "",
    );
    assert!(
        res.status.success(),
        "{}",
        String::from_utf8_lossy(&res.stderr)
    );
    assert_eq!(member_count(&data).await, 1);
}
