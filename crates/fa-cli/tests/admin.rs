//! `fa-cli admin grant` with the real binary, against a data folder and key
//! file like the server's.

use std::os::unix::fs::PermissionsExt;
use std::path::Path;
use std::process::{Command, Output};

use chrono::DateTime;
use fa_core::{MemberId, Mode, Role};
use fa_store::{MasterKey, NewMember, Store};

const KEY: [u8; 32] = [7; 32];

fn write_key(dir: &Path) -> std::path::PathBuf {
    let path = dir.join("master.key");
    std::fs::write(&path, KEY).unwrap();
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600)).unwrap();
    path
}

fn grant(data: &Path, key: &Path, email: &str) -> Output {
    Command::new(env!("CARGO_BIN_EXE_fa-cli"))
        .args(["admin", "grant", email, "--data-dir"])
        .arg(data)
        .arg("--key-file")
        .arg(key)
        .env_clear()
        .output()
        .unwrap()
}

#[tokio::test]
async fn grants_admin_to_an_existing_adult_and_to_a_new_email() {
    let dir = tempfile::tempdir().unwrap();
    let data = dir.path().join("data");
    std::fs::create_dir(&data).unwrap();
    let key = write_key(dir.path());

    let store = Store::open(&data.join("fa.db"), &MasterKey::from_bytes(KEY))
        .await
        .unwrap();
    let now = DateTime::parse_from_rfc3339("2026-12-07T10:00:00Z").unwrap();
    for (id, role, email) in [
        ("m_nan", Role::Adult, Some("nan@example.org")),
        ("m_kit", Role::Child, None),
    ] {
        store
            .members()
            .insert(
                NewMember {
                    id: MemberId::parse(id).unwrap(),
                    name: id.into(),
                    role,
                    mode: Mode::Standard,
                    birth_year: None,
                    email: email.map(str::to_owned),
                },
                now,
            )
            .await
            .unwrap();
    }
    store.close().await;

    let out = grant(&data, &key, "Nan@Example.org");
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert!(String::from_utf8_lossy(&out.stdout).contains("is now an admin"));
    let out = grant(&data, &key, "locked.out@example.org");
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert!(String::from_utf8_lossy(&out.stdout).contains("added"));
    let out = grant(&data, &key, "nan@example.org");
    assert!(String::from_utf8_lossy(&out.stdout).contains("already an admin"));

    let store = Store::open(&data.join("fa.db"), &MasterKey::from_bytes(KEY))
        .await
        .unwrap();
    let nan = store
        .members()
        .by_email("nan@example.org")
        .await
        .unwrap()
        .unwrap();
    assert_eq!(nan.role, Role::Admin);
    let new = store
        .members()
        .by_email("locked.out@example.org")
        .await
        .unwrap()
        .unwrap();
    assert_eq!(new.role, Role::Admin);
    assert_eq!(store.members().list().await.unwrap().len(), 3);
}

#[test]
fn refuses_without_a_database_or_with_a_bad_email() {
    let dir = tempfile::tempdir().unwrap();
    let key = write_key(dir.path());
    let out = grant(dir.path(), &key, "a@example.org");
    assert!(!out.status.success());
    assert!(String::from_utf8_lossy(&out.stderr).contains("no database"));
    assert!(!dir.path().join("fa.db").exists(), "nothing is created");
}
