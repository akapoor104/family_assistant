//! Backup to and restore from Google Drive, with the real `fa-cli` binary
//! against a local fake of the Google token endpoint and the Drive API
//! (never the live service).

use std::collections::HashMap;
use std::io::Write;
use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};
use std::sync::{Arc, Mutex};

use axum::body::Bytes;
use axum::extract::{Path as UrlPath, Query, State};
use axum::http::{HeaderMap, StatusCode, header};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post, put};
use axum::{Form, Json, Router};
use fa_core::{DataClass, MemberId, Mode, PluginId, Role, Subject};
use fa_store::{DriveFailure, GoogleScope, GrantStatus, NewFile, NewMember, Store};
use serde_json::{Value, json};

// ---------------------------------------------------------------- the fake

struct StoredFile {
    id: String,
    name: String,
    parent: String,
    data: Vec<u8>,
}

#[derive(Default)]
struct Fake {
    base: String,
    folders: Vec<(String, String)>,
    files: Vec<StoredFile>,
    /// Upload sessions: id -> (name, parent, bytes so far).
    sessions: HashMap<String, (String, String, Vec<u8>)>,
    next: u32,
    tokens: u32,
    /// The refresh grant answers `invalid_grant`.
    revoked: bool,
    /// Every Drive call answers 401.
    reject_all: bool,
    /// The first N Drive calls answer 401.
    reject_first: u32,
    /// Starting an upload answers 503.
    start_down: bool,
    /// The next N chunk uploads answer 503.
    chunk_failures: u32,
    /// Listing pages hold this many files (0: all).
    page_size: usize,
    chunk_puts: u32,
    session_had_auth: bool,
    log: Vec<String>,
}

type Shared = Arc<Mutex<Fake>>;

fn authorised(f: &mut Fake, headers: &HeaderMap, what: &str) -> Option<StatusCode> {
    f.log.push(what.to_owned());
    let ok = headers
        .get(header::AUTHORIZATION)
        .and_then(|v| v.to_str().ok())
        .is_some_and(|v| v.starts_with("Bearer at-"));
    if f.reject_all || !ok {
        return Some(StatusCode::UNAUTHORIZED);
    }
    if f.reject_first > 0 {
        f.reject_first -= 1;
        return Some(StatusCode::UNAUTHORIZED);
    }
    None
}

async fn token(State(f): State<Shared>, Form(_): Form<HashMap<String, String>>) -> Response {
    let mut f = f.lock().unwrap();
    f.log.push("token".into());
    if f.revoked {
        return (
            StatusCode::BAD_REQUEST,
            Json(json!({"error": "invalid_grant"})),
        )
            .into_response();
    }
    f.tokens += 1;
    Json(json!({"access_token": format!("at-{}", f.tokens), "expires_in": 3599})).into_response()
}

async fn list(
    State(f): State<Shared>,
    headers: HeaderMap,
    Query(q): Query<HashMap<String, String>>,
) -> Response {
    let mut f = f.lock().unwrap();
    if let Some(s) = authorised(&mut f, &headers, "list") {
        return s.into_response();
    }
    let query = q.get("q").cloned().unwrap_or_default();
    let items: Vec<Value> = if query.contains("vnd.google-apps.folder' and trashed") {
        f.folders
            .iter()
            .map(|(id, name)| json!({"id": id, "name": name}))
            .collect()
    } else {
        let parent = query.split('\'').nth(1).unwrap_or_default().to_owned();
        f.files
            .iter()
            .filter(|x| x.parent == parent)
            .map(|x| json!({"id": x.id, "name": x.name, "size": x.data.len().to_string()}))
            .collect()
    };
    let start: usize = q.get("pageToken").and_then(|t| t.parse().ok()).unwrap_or(0);
    let size = if f.page_size == 0 {
        items.len().max(1)
    } else {
        f.page_size
    };
    let page: Vec<_> = items.iter().skip(start).take(size).cloned().collect();
    let mut body = json!({ "files": page });
    if start + size < items.len() {
        body["nextPageToken"] = json!((start + size).to_string());
    }
    Json(body).into_response()
}

async fn create(State(f): State<Shared>, headers: HeaderMap, Json(b): Json<Value>) -> Response {
    let mut f = f.lock().unwrap();
    if let Some(s) = authorised(&mut f, &headers, "create_folder") {
        return s.into_response();
    }
    f.next += 1;
    let id = format!("folder{}", f.next);
    f.folders
        .push((id.clone(), b["name"].as_str().unwrap().to_owned()));
    Json(json!({"id": id})).into_response()
}

async fn start_upload(
    State(f): State<Shared>,
    headers: HeaderMap,
    Json(b): Json<Value>,
) -> Response {
    let mut f = f.lock().unwrap();
    if let Some(s) = authorised(&mut f, &headers, "start_upload") {
        return s.into_response();
    }
    if f.start_down {
        return StatusCode::SERVICE_UNAVAILABLE.into_response();
    }
    f.next += 1;
    let id = format!("s{}", f.next);
    let name = b["name"].as_str().unwrap().to_owned();
    let parent = b["parents"][0].as_str().unwrap().to_owned();
    f.sessions.insert(id.clone(), (name, parent, Vec::new()));
    let location = format!("{}/session/{id}", f.base);
    (StatusCode::OK, [(header::LOCATION, location)]).into_response()
}

async fn chunk(
    State(f): State<Shared>,
    UrlPath(id): UrlPath<String>,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    let mut f = f.lock().unwrap();
    f.chunk_puts += 1;
    f.session_had_auth |= headers.contains_key(header::AUTHORIZATION);
    if f.chunk_failures > 0 {
        f.chunk_failures -= 1;
        return StatusCode::SERVICE_UNAVAILABLE.into_response();
    }
    let range = headers
        .get("content-range")
        .unwrap()
        .to_str()
        .unwrap()
        .to_owned();
    let (span, total) = range
        .strip_prefix("bytes ")
        .unwrap()
        .split_once('/')
        .unwrap();
    let (a, b) = span.split_once('-').unwrap();
    let (a, b, total): (usize, usize, usize) = (
        a.parse().unwrap(),
        b.parse().unwrap(),
        total.parse().unwrap(),
    );
    let session = f.sessions.get_mut(&id).unwrap();
    assert_eq!(session.2.len(), a, "chunks arrive in order");
    session.2.extend_from_slice(&body);
    if b + 1 < total {
        return (
            StatusCode::PERMANENT_REDIRECT,
            [(header::RANGE, format!("bytes=0-{b}"))],
        )
            .into_response();
    }
    let (name, parent, data) = f.sessions.remove(&id).unwrap();
    f.next += 1;
    let file_id = format!("f{}", f.next);
    f.files.push(StoredFile {
        id: file_id.clone(),
        name,
        parent,
        data,
    });
    Json(json!({"id": file_id})).into_response()
}

async fn download(
    State(f): State<Shared>,
    UrlPath(id): UrlPath<String>,
    headers: HeaderMap,
) -> Response {
    let mut f = f.lock().unwrap();
    if let Some(s) = authorised(&mut f, &headers, "download") {
        return s.into_response();
    }
    match f.files.iter().find(|x| x.id == id) {
        Some(x) => x.data.clone().into_response(),
        None => StatusCode::NOT_FOUND.into_response(),
    }
}

async fn delete(
    State(f): State<Shared>,
    UrlPath(id): UrlPath<String>,
    headers: HeaderMap,
) -> Response {
    let mut f = f.lock().unwrap();
    if let Some(s) = authorised(&mut f, &headers, "delete") {
        return s.into_response();
    }
    f.files.retain(|x| x.id != id);
    StatusCode::NO_CONTENT.into_response()
}

async fn serve() -> (SocketAddr, Shared) {
    let shared: Shared = Arc::default();
    let app = Router::new()
        .route("/token", post(token))
        .route("/drive/v3/files", get(list).post(create))
        .route("/drive/v3/files/{id}", get(download).delete(delete))
        .route("/upload/drive/v3/files", post(start_upload))
        .route("/session/{id}", put(chunk))
        .layer(axum::extract::DefaultBodyLimit::disable())
        .with_state(shared.clone());
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    shared.lock().unwrap().base = format!("http://{addr}");
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    (addr, shared)
}

// ------------------------------------------------------------- the harness

struct World {
    dir: tempfile::TempDir,
    addr: SocketAddr,
    fake: Shared,
    recipient: String,
    identity: String,
}

fn run(args: &[&str], envs: &[(&str, String)], stdin: &str) -> Output {
    let mut child = Command::new(env!("CARGO_BIN_EXE_fa-cli"))
        .args(args)
        .env_clear()
        .envs(envs.iter().map(|(k, v)| (*k, v)))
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

fn out(o: &Output) -> String {
    String::from_utf8_lossy(&o.stdout).into_owned()
}

fn err(o: &Output) -> String {
    String::from_utf8_lossy(&o.stderr).into_owned()
}

fn ok(o: &Output) -> String {
    assert!(
        o.status.success(),
        "failed\nstdout:\n{}\nstderr:\n{}",
        out(o),
        err(o)
    );
    out(o)
}

fn s(p: &Path) -> &str {
    p.to_str().unwrap()
}

fn section(sheet: &str, n: &str) -> String {
    sheet
        .split_once(&format!("\n{n}. "))
        .unwrap()
        .1
        .lines()
        .skip(2)
        .take_while(|l| !l.trim().is_empty())
        .map(|l| format!("{}\n", l.trim()))
        .collect()
}

impl World {
    async fn new() -> Self {
        let (addr, fake) = serve().await;
        let dir = tempfile::tempdir().unwrap();
        let sheet = ok(&run(
            &["setup", "--key-file", s(&dir.path().join("master.key"))],
            &[],
            "stored\n",
        ));
        let recipient = sheet
            .lines()
            .find_map(|l| l.strip_prefix("FA_BACKUP_RECIPIENT="))
            .unwrap()
            .to_owned();
        std::fs::create_dir(dir.path().join("data")).unwrap();
        Self {
            identity: section(&sheet, "2"),
            dir,
            addr,
            fake,
            recipient,
        }
    }

    fn key_file(&self) -> PathBuf {
        self.dir.path().join("master.key")
    }

    fn data(&self) -> PathBuf {
        self.dir.path().join("data")
    }

    fn backups(&self) -> PathBuf {
        self.dir.path().join("backups")
    }

    fn env(&self) -> Vec<(&'static str, String)> {
        vec![
            ("FA_GOOGLE_CLIENT_ID", "client".into()),
            ("FA_GOOGLE_CLIENT_SECRET", "secret".into()),
            ("FA_GOOGLE_TOKEN_URL", format!("http://{}/token", self.addr)),
            ("FA_GOOGLE_API_URL", format!("http://{}", self.addr)),
        ]
    }

    async fn store(&self) -> Store {
        let key = fa_server::keyfile::read_master_key(&self.key_file()).unwrap();
        Store::open(&self.data().join("fa.db"), &key).await.unwrap()
    }

    /// An admin who connected Drive.
    async fn admin_with_drive(&self) -> MemberId {
        let store = self.store().await;
        let now = chrono::Utc::now().fixed_offset();
        let id = MemberId::parse("m_admin1").unwrap();
        store
            .members()
            .insert(
                NewMember {
                    id: id.clone(),
                    name: "Secret Admin Name".into(),
                    role: Role::Admin,
                    mode: Mode::Standard,
                    birth_year: None,
                    email: Some("admin@example.org".into()),
                },
                now,
            )
            .await
            .unwrap();
        store
            .google()
            .connect(&id, &[GoogleScope::Drive].into(), Some("refresh-1"), now)
            .await
            .unwrap();
        store.close().await;
        id
    }

    fn backup(&self, extra: &[&str]) -> Output {
        let (data, backups, key) = (self.data(), self.backups(), self.key_file());
        let mut args = vec![
            "backup",
            "--data-dir",
            s(&data),
            "--to",
            s(&backups),
            "--recipient",
            &self.recipient,
            "--key-file",
            s(&key),
        ];
        args.extend_from_slice(extra);
        run(&args, &self.env(), "")
    }

    fn drive_files(&self) -> Vec<String> {
        let f = self.fake.lock().unwrap();
        let mut names: Vec<_> = f.files.iter().map(|x| x.name.clone()).collect();
        names.sort();
        names
    }

    fn local_backups(&self) -> Vec<PathBuf> {
        let mut v: Vec<_> = std::fs::read_dir(self.backups())
            .map(|d| d.map(|e| e.unwrap().path()).collect())
            .unwrap_or_default();
        v.sort();
        v
    }
}

// ------------------------------------------------------------------- tests

#[tokio::test(flavor = "multi_thread")]
async fn backup_uploads_the_encrypted_archive_and_restore_fetches_it_back() {
    let w = World::new().await;
    let admin = w.admin_with_drive().await;

    // A large sealed attachment, so the upload takes several chunks.
    let store = w.store().await;
    for n in 0..3 {
        let mut big = vec![0u8; 7 * 1024 * 1024];
        getrandom::fill(&mut big).unwrap();
        big[..8].copy_from_slice(b"%PDF-1.4");
        store
            .files()
            .put(
                NewFile {
                    plugin: PluginId::parse("appliances").unwrap(),
                    subject: Subject::parse("m_admin1").unwrap(),
                    name: format!("manual{n}.pdf"),
                    data_class: DataClass::Personal,
                    uploaded_by: admin.clone(),
                },
                &big,
                chrono::Utc::now().fixed_offset(),
            )
            .await
            .unwrap();
    }
    store.close().await;

    let o = w.backup(&["--drive"]);
    let text = ok(&o);
    assert!(
        text.contains("copied to Google Drive: fa-backup-"),
        "{text}"
    );

    // One file, in the app's folder, byte for byte the local encrypted file.
    let local = w.local_backups();
    assert_eq!(local.len(), 1);
    let local_bytes = std::fs::read(&local[0]).unwrap();
    {
        let f = w.fake.lock().unwrap();
        assert_eq!(f.folders.len(), 1);
        assert_eq!(f.folders[0].1, "Family Assistant backups");
        assert_eq!(f.files.len(), 1);
        assert_eq!(f.files[0].parent, f.folders[0].0);
        assert_eq!(f.files[0].data, local_bytes);
        assert!(f.files[0].name.ends_with(".tar.gz.age"));
        assert!(f.chunk_puts >= 3, "chunks: {}", f.chunk_puts);
        assert!(
            !f.session_had_auth,
            "the upload session needs no bearer token"
        );
    }
    for plain in [&b"Secret Admin Name"[..], b"admin@example.org"] {
        assert!(!local_bytes.windows(plain.len()).any(|w| w == plain));
    }
    let store = w.store().await;
    let state = store.drive_backup().state().await.unwrap();
    assert!(state.last_ok_at.is_some() && !state.failing());
    store.close().await;

    // Listing.
    let listed = ok(&run(
        &[
            "drive",
            "list",
            "--data-dir",
            s(&w.data()),
            "--key-file",
            s(&w.key_file()),
        ],
        &w.env(),
        "",
    ));
    assert!(listed.contains(&w.drive_files()[0]), "{listed}");

    // Restore on a fresh host from Drive: the backup folder is empty there.
    let host = tempfile::tempdir().unwrap();
    let identity = host.path().join("identity.txt");
    std::fs::write(&identity, &w.identity).unwrap();
    let new_data = host.path().join("data");
    let new_backups = host.path().join("backups");
    let o = run(
        &[
            "restore",
            "--drive",
            "--grant-data-dir",
            s(&w.data()),
            "--key-file",
            s(&w.key_file()),
            "--backup-dir",
            s(&new_backups),
            "--data-dir",
            s(&new_data),
            "--identity-file",
            s(&identity),
        ],
        &w.env(),
        "",
    );
    let text = ok(&o);
    assert!(text.contains("downloaded from Google Drive"), "{text}");
    assert!(text.contains("1 members"), "{text}");
    let name = &w.drive_files()[0];
    assert_eq!(std::fs::read(new_backups.join(name)).unwrap(), local_bytes);

    // A named backup that is not there is a clear error and restores nothing.
    let other = host.path().join("data2");
    let o = run(
        &[
            "restore",
            "--drive",
            "--drive-name",
            "fa-backup-20200101T000000Z.tar.gz.age",
            "--grant-data-dir",
            s(&w.data()),
            "--key-file",
            s(&w.key_file()),
            "--backup-dir",
            s(&new_backups),
            "--data-dir",
            s(&other),
            "--identity-file",
            s(&identity),
        ],
        &w.env(),
        "",
    );
    assert!(!o.status.success());
    assert!(
        err(&o).contains("is not in the Drive folder"),
        "{}",
        err(&o)
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn drive_keeps_the_same_retention_as_the_local_folder() {
    let w = World::new().await;
    w.admin_with_drive().await;
    // 60 nightly backups from 1 Oct to 29 Nov already on Drive, with small
    // pages so listing has to follow the page token.
    {
        let mut f = w.fake.lock().unwrap();
        f.page_size = 7;
        f.folders
            .push(("folder0".into(), "Family Assistant backups".into()));
        f.files.push(StoredFile {
            id: "other".into(),
            name: "notes.txt".into(),
            parent: "folder0".into(),
            data: b"not a backup".to_vec(),
        });
        for d in 0..60 {
            let day =
                chrono::NaiveDate::from_ymd_opt(2026, 10, 1).unwrap() + chrono::Duration::days(d);
            f.files.push(StoredFile {
                id: format!("old{d}"),
                name: format!("fa-backup-{}T020000Z.tar.gz.age", day.format("%Y%m%d")),
                parent: "folder0".into(),
                data: vec![1],
            });
        }
    }
    ok(&w.backup(&["--drive", "--no-prune"]));
    assert_eq!(
        w.drive_files().len(),
        62,
        "--no-prune keeps everything on Drive too"
    );

    std::thread::sleep(std::time::Duration::from_millis(1100));
    ok(&w.backup(&["--drive"]));
    let names = w.drive_files();
    assert!(
        names.contains(&"notes.txt".to_owned()),
        "other files are left alone"
    );
    assert!(!names.contains(&"fa-backup-20261005T020000Z.tar.gz.age".to_owned()));
    assert!(names.len() < 62, "{names:?}");
    // The local folder was pruned by the same rule and still holds the new one.
    assert!(!w.local_backups().is_empty());
    assert_eq!(
        w.fake.lock().unwrap().folders.len(),
        1,
        "the folder is found, not created again"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_revoked_grant_is_marked_broken_and_the_local_backup_stays() {
    let w = World::new().await;
    let admin = w.admin_with_drive().await;
    w.fake.lock().unwrap().revoked = true;

    let o = w.backup(&["--drive"]);
    assert_eq!(o.status.code(), Some(2), "{}", err(&o));
    assert!(err(&o).contains("local backup is written"), "{}", err(&o));
    assert!(err(&o).contains("connect it again"), "{}", err(&o));
    assert_eq!(w.local_backups().len(), 1, "the local backup succeeded");
    assert!(w.drive_files().is_empty());

    let store = w.store().await;
    assert_eq!(
        store.google().get(&admin).await.unwrap().unwrap().status,
        GrantStatus::Broken
    );
    let state = store.drive_backup().state().await.unwrap();
    assert!(state.failing());
    assert_eq!(state.failure, Some(DriveFailure::GrantBroken));
    store.close().await;

    // A second night does not call Google again with a dead grant.
    let before = w.fake.lock().unwrap().log.len();
    std::thread::sleep(std::time::Duration::from_millis(1100));
    let o = w.backup(&["--drive"]);
    assert_eq!(o.status.code(), Some(2));
    assert_eq!(w.fake.lock().unwrap().log.len(), before);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_rejected_token_is_retried_once_then_the_grant_is_broken() {
    let w = World::new().await;
    let admin = w.admin_with_drive().await;

    // One 401 (an access token that expired early): a fresh token works.
    w.fake.lock().unwrap().reject_first = 1;
    ok(&w.backup(&["--drive"]));
    assert_eq!(w.drive_files().len(), 1);
    assert!(w.fake.lock().unwrap().tokens >= 2);

    // Google keeps saying 401: the grant is broken.
    std::thread::sleep(std::time::Duration::from_millis(1100));
    w.fake.lock().unwrap().reject_all = true;
    let o = w.backup(&["--drive"]);
    assert_eq!(o.status.code(), Some(2));
    let store = w.store().await;
    assert_eq!(
        store.google().get(&admin).await.unwrap().unwrap().status,
        GrantStatus::Broken
    );
    assert_eq!(
        store.drive_backup().state().await.unwrap().failure,
        Some(DriveFailure::GrantBroken)
    );
    store.close().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn upload_failures_are_recorded_and_a_later_success_clears_them() {
    let w = World::new().await;
    w.admin_with_drive().await;

    w.fake.lock().unwrap().start_down = true;
    let o = w.backup(&["--drive"]);
    assert_eq!(o.status.code(), Some(2));
    assert!(err(&o).contains("could not be reached"), "{}", err(&o));
    assert_eq!(w.local_backups().len(), 1);
    let store = w.store().await;
    let state = store.drive_backup().state().await.unwrap();
    assert!(state.failing());
    assert_eq!(state.failure, Some(DriveFailure::Unreachable));
    store.close().await;

    // The next night: two chunk uploads fail, the retries get through.
    std::thread::sleep(std::time::Duration::from_millis(1100));
    {
        let mut f = w.fake.lock().unwrap();
        f.start_down = false;
        f.chunk_failures = 2;
    }
    ok(&w.backup(&["--drive"]));
    assert_eq!(w.drive_files().len(), 1);
    let store = w.store().await;
    let state = store.drive_backup().state().await.unwrap();
    assert!(!state.failing());
    assert_eq!(state.failure, None);
    store.close().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn drive_backup_without_a_connection_or_settings_fails_clearly() {
    let w = World::new().await;
    // No admin has connected Drive.
    {
        let store = w.store().await;
        store.close().await;
    }
    let o = w.backup(&["--drive"]);
    assert_eq!(o.status.code(), Some(2));
    assert!(err(&o).contains("not connected"), "{}", err(&o));
    let store = w.store().await;
    assert_eq!(
        store.drive_backup().state().await.unwrap().failure,
        Some(DriveFailure::NotConnected)
    );
    store.close().await;

    // No Google client settings.
    w.admin_with_drive().await;
    let (data, backups, key) = (w.data(), w.backups(), w.key_file());
    let args = [
        "backup",
        "--data-dir",
        s(&data),
        "--to",
        s(&backups),
        "--recipient",
        &w.recipient,
        "--key-file",
        s(&key),
        "--drive",
    ];
    std::thread::sleep(std::time::Duration::from_millis(1100));
    let o = run(&args, &[], "");
    assert_eq!(o.status.code(), Some(2));
    assert!(err(&o).contains("FA_GOOGLE_CLIENT_ID"), "{}", err(&o));

    // Without --drive nothing touches Drive and the exit status is 0.
    std::thread::sleep(std::time::Duration::from_millis(1100));
    let calls = w.fake.lock().unwrap().log.len();
    ok(&w.backup(&[]));
    assert_eq!(w.fake.lock().unwrap().log.len(), calls);
}
