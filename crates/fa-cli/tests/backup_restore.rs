//! The restore drill, end to end, with the real `fa-cli` binary.
//!
//! Setup writes the master key and prints the recovery sheet. The server's
//! store gets a member, a session, an encrypted secret and an attachment, and
//! a backup is taken while it is still open. A second, empty "host" is then
//! rebuilt using only the backup file and what was typed from the sheet, and
//! the real `fa-server` router, started on the restored folder, signs the
//! member in with their old session.

use std::io::Write;
use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};

use fa_core::{DataClass, MemberId, Mode, PluginId, Role, Subject};
use fa_server::{AppState, ServerConfig, router, system_clock};
use fa_store::{NewFile, NewMember, NewSession, Store};
use url::Url;

fn fa_cli(args: &[&str], stdin: &str) -> Output {
    let mut child = Command::new(env!("CARGO_BIN_EXE_fa-cli"))
        .args(args)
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

/// The lines of the sheet's numbered section, as an admin would type them.
fn sheet_section(sheet: &str, n: &str) -> String {
    let after = sheet.split_once(&format!("\n{n}. ")).unwrap().1;
    after
        .lines()
        .skip(2)
        .take_while(|l| !l.trim().is_empty())
        .map(|l| format!("{}\n", l.trim()))
        .collect()
}

struct Sheet {
    master_key: String,
    backup_key: String,
    recipient: String,
}

fn setup(key_file: &Path) -> Sheet {
    let out = ok(&fa_cli(&["setup", "--key-file", s(key_file)], "stored\n"));
    let recipient = out
        .lines()
        .find_map(|l| l.strip_prefix("FA_BACKUP_RECIPIENT="))
        .unwrap()
        .to_owned();
    Sheet {
        master_key: sheet_section(&out, "1"),
        backup_key: sheet_section(&out, "2"),
        recipient,
    }
}

fn backups(dir: &Path) -> Vec<PathBuf> {
    let mut v: Vec<_> = std::fs::read_dir(dir)
        .unwrap()
        .map(|e| e.unwrap().path())
        .collect();
    v.sort();
    v
}

#[tokio::test(flavor = "multi_thread")]
async fn restore_rebuilds_a_working_server() {
    let old = tempfile::tempdir().unwrap();
    let key_file = old.path().join("secrets/master.key");
    let data = old.path().join("data");
    let backup_dir = old.path().join("backups");

    // --- Setup on the old host.
    let sheet = setup(&key_file);
    assert!(sheet.recipient.starts_with("age1pq1"));
    let key = fa_server::keyfile::read_master_key(&key_file).unwrap();

    // --- The server has been in use.
    std::fs::create_dir_all(&data).unwrap();
    let store = Store::open(&data.join("fa.db"), &key).await.unwrap();
    let now = chrono::Utc::now().fixed_offset();
    // An attachment, sealed in data/files/ beside the database.
    let receipt = store
        .files()
        .put(
            NewFile {
                plugin: PluginId::parse("appliances").unwrap(),
                subject: Subject::parse("m_parent1").unwrap(),
                name: "receipt.txt".into(),
                data_class: DataClass::Personal,
                uploaded_by: MemberId::parse("m_parent1").unwrap(),
            },
            b"receipt bytes",
            now,
        )
        .await
        .unwrap();
    store
        .members()
        .insert(
            NewMember {
                id: MemberId::parse("m_parent1").unwrap(),
                name: "Parent One".into(),
                role: Role::Admin,
                mode: Mode::Standard,
                birth_year: None,
                email: Some("parent1@example.org".into()),
            },
            now,
        )
        .await
        .unwrap();
    let (token, _) = store
        .sessions()
        .create(
            NewSession {
                member_id: MemberId::parse("m_parent1").unwrap(),
                expires_at: now + chrono::Duration::days(30),
                google_auth_at: Some(now),
            },
            now,
        )
        .await
        .unwrap();
    store
        .secrets()
        .put("google.client_secret", b"not-a-real-secret", now)
        .await
        .unwrap();
    let env_file = old.path().join(".env");
    std::fs::write(&env_file, "FA_PUBLIC_URL=https://family.example.org\n").unwrap();

    // --- Nightly backup, taken while the store is open.
    let out = ok(&fa_cli(
        &[
            "backup",
            "--data-dir",
            s(&data),
            "--to",
            s(&backup_dir),
            "--recipient",
            &sheet.recipient,
            "--config",
            s(&env_file),
        ],
        "",
    ));
    assert!(out.starts_with("backup written: "), "{out}");
    store.close().await;
    let files = backups(&backup_dir);
    assert_eq!(files.len(), 1);
    let backup = &files[0];
    let bytes = std::fs::read(backup).unwrap();
    for plain in [
        &b"Parent One"[..],
        b"parent1@example.org",
        b"receipt bytes",
        b"family.example.org",
    ] {
        assert!(!bytes.windows(plain.len()).any(|w| w == plain));
    }

    // --- The disk is replaced. A new host has the backup file and the sheet.
    let new = tempfile::tempdir().unwrap();
    let new_key = new.path().join("secrets/master.key");
    let new_data = new.path().join("data");
    let new_deploy = new.path().join("deploy");
    std::fs::create_dir(&new_deploy).unwrap();

    let out = ok(&fa_cli(
        &["key", "restore", "--key-file", s(&new_key)],
        &sheet.master_key,
    ));
    assert!(out.contains("master key written"), "{out}");

    let out = ok(&fa_cli(
        &[
            "restore",
            "--from",
            s(backup),
            "--data-dir",
            s(&new_data),
            "--config-dir",
            s(&new_deploy),
            "--key-file",
            s(&new_key),
        ],
        &sheet.backup_key.to_lowercase(),
    ));
    assert!(
        out.contains("1 members, 1 encrypted values checked"),
        "{out}"
    );
    assert!(new_data.join("files").join(receipt.id.as_str()).is_file());
    assert_eq!(
        std::fs::read_to_string(new_deploy.join(".env")).unwrap(),
        "FA_PUBLIC_URL=https://family.example.org\n"
    );

    // --- Start the real server on the restored folder.
    let key = fa_server::keyfile::read_master_key(&new_key).unwrap();
    let store = Store::open(&new_data.join("fa.db"), &key).await.unwrap();
    assert_eq!(
        store
            .secrets()
            .get("google.client_secret")
            .await
            .unwrap()
            .unwrap()
            .as_slice(),
        b"not-a-real-secret"
    );
    let restored = store.files().get(&receipt.id).await.unwrap().unwrap();
    assert_eq!(
        &*store.files().read(&restored).await.unwrap().unwrap(),
        b"receipt bytes"
    );
    let web = tempfile::tempdir().unwrap();
    std::fs::write(web.path().join("index.html"), "<!doctype html>").unwrap();
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    let config = ServerConfig::new(Url::parse(&base).unwrap(), web.path().to_owned());
    let state = AppState::new(store.clone(), config, system_clock()).unwrap();
    let app = router(state).into_make_service_with_connect_info::<SocketAddr>();
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });

    let http = reqwest::Client::new();
    let health = http.get(format!("{base}/api/health")).send().await.unwrap();
    assert_eq!(health.status(), 200);
    let me = http
        .get(format!("{base}/api/me"))
        .header("cookie", format!("fa_session={}", token.as_str()))
        .send()
        .await
        .unwrap();
    assert_eq!(me.status(), 200);
    let body = me.text().await.unwrap();
    assert!(body.contains("\"m_parent1\""), "{body}");
    store.close().await;
}

#[test]
fn setup_writes_nothing_without_confirmation_and_never_twice() {
    let dir = tempfile::tempdir().unwrap();
    let key_file = dir.path().join("master.key");
    let err = failed(&fa_cli(&["setup", "--key-file", s(&key_file)], "no\n"));
    assert!(err.contains("nothing was written"), "{err}");
    assert!(!key_file.exists());

    ok(&fa_cli(
        &["setup", "--key-file", s(&key_file), "--sheet-stored"],
        "",
    ));
    let before = std::fs::read(&key_file).unwrap();
    let err = failed(&fa_cli(
        &["setup", "--key-file", s(&key_file), "--sheet-stored"],
        "",
    ));
    assert!(err.contains("never replaced"), "{err}");
    assert_eq!(std::fs::read(&key_file).unwrap(), before);
}

#[test]
fn mistakes_on_restore_leave_nothing_behind() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let sheet = setup(&root.join("master.key"));
    let other = setup(&root.join("other.key"));

    // A tiny server: just a database.
    let data = root.join("data");
    std::fs::create_dir(&data).unwrap();
    let rt = tokio::runtime::Runtime::new().unwrap();
    rt.block_on(async {
        let key = fa_server::keyfile::read_master_key(&root.join("master.key")).unwrap();
        let store = Store::open(&data.join("fa.db"), &key).await.unwrap();
        let now = chrono::Utc::now().fixed_offset();
        store.secrets().put("x.y", b"v", now).await.unwrap();
        store.close().await;
    });
    let backup_dir = root.join("backups");
    ok(&fa_cli(
        &[
            "backup",
            "--data-dir",
            s(&data),
            "--to",
            s(&backup_dir),
            "--recipient",
            &sheet.recipient,
        ],
        "",
    ));
    let backup = backups(&backup_dir).remove(0);
    let target = root.join("restored");

    // Typed the master key wrong: the check code catches it.
    let first = sheet.master_key.chars().next().unwrap();
    let typo = if first == '0' { "1" } else { "0" };
    let wrong = format!("{typo}{}", &sheet.master_key[1..]);
    let err = failed(&fa_cli(
        &["key", "restore", "--key-file", s(&root.join("k2"))],
        &wrong,
    ));
    assert!(err.contains("check code"), "{err}");
    assert!(!root.join("k2").exists());

    // The other sheet's backup key cannot open it.
    let err = failed(&fa_cli(
        &["restore", "--from", s(&backup), "--data-dir", s(&target)],
        &other.backup_key,
    ));
    assert!(err.contains("backup secret key"), "{err}");
    assert_eq!(std::fs::read_dir(&target).unwrap().count(), 0);

    // The right backup key with the wrong master key: refused and undone.
    let err = failed(&fa_cli(
        &[
            "restore",
            "--from",
            s(&backup),
            "--data-dir",
            s(&target),
            "--key-file",
            s(&root.join("other.key")),
        ],
        &sheet.backup_key,
    ));
    assert!(err.contains("does not open"), "{err}");
    assert_eq!(std::fs::read_dir(&target).unwrap().count(), 0);

    // A folder that is in use is never restored over.
    let err = failed(&fa_cli(
        &["restore", "--from", s(&backup), "--data-dir", s(&data)],
        &sheet.backup_key,
    ));
    assert!(err.contains("not empty"), "{err}");

    // And then it works.
    let out = ok(&fa_cli(
        &[
            "restore",
            "--from",
            s(&backup),
            "--data-dir",
            s(&target),
            "--key-file",
            s(&root.join("master.key")),
        ],
        &sheet.backup_key,
    ));
    assert!(out.contains("1 encrypted values checked"), "{out}");
}

#[test]
fn recipient_can_be_recovered_from_the_sheet() {
    let dir = tempfile::tempdir().unwrap();
    let sheet = setup(&dir.path().join("master.key"));
    let out = ok(&fa_cli(&["key", "recipient"], &sheet.backup_key));
    assert_eq!(
        out.trim(),
        format!("FA_BACKUP_RECIPIENT={}", sheet.recipient)
    );
}
