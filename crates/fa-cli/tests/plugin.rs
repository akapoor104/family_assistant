//! `fa-cli plugin validate|test|install` on the template plugin.

use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::sync::{Arc, OnceLock};

use fa_host::{InstallOutcome, Limits, NoObserver, Registry, Runtime};
use fa_store::{MasterKey, Store};

fn template_dir() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../plugins/_template")
}

/// The template's component, built once into its own target folder.
fn template_wasm() -> &'static Path {
    static BUILT: OnceLock<PathBuf> = OnceLock::new();
    BUILT.get_or_init(|| {
        let target = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target/fa-cli-template");
        let cargo = std::env::var("CARGO").unwrap_or_else(|_| "cargo".into());
        let status = Command::new(cargo)
            .args([
                "build",
                "--release",
                "--locked",
                "--target",
                "wasm32-wasip2",
            ])
            .arg("--manifest-path")
            .arg(template_dir().join("Cargo.toml"))
            .arg("--target-dir")
            .arg(&target)
            .status()
            .expect("run cargo");
        assert!(status.success(), "building the template failed");
        target.join("wasm32-wasip2/release/fa_plugin_template.wasm")
    })
}

fn fa_cli(args: &[&str], dir: &Path, extra: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_fa-cli"))
        .args(args)
        .arg(dir)
        .arg("--wasm")
        .arg(template_wasm())
        .args(extra)
        .output()
        .expect("run fa-cli")
}

fn text(out: &Output) -> String {
    format!(
        "{}{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    )
}

/// A copy of the template folder (manifest, tests, assets) to break.
fn copy_template() -> tempfile::TempDir {
    let dir = tempfile::tempdir().unwrap();
    std::fs::copy(
        template_dir().join("manifest.toml"),
        dir.path().join("manifest.toml"),
    )
    .unwrap();
    for sub in ["tests", "assets"] {
        std::fs::create_dir(dir.path().join(sub)).unwrap();
        for e in std::fs::read_dir(template_dir().join(sub)).unwrap() {
            let e = e.unwrap();
            std::fs::copy(e.path(), dir.path().join(sub).join(e.file_name())).unwrap();
        }
    }
    dir
}

#[test]
fn validate_accepts_the_template_and_reports_problems() {
    let out = fa_cli(&["plugin", "validate"], &template_dir(), &[]);
    assert!(out.status.success(), "{}", text(&out));
    assert!(text(&out).contains("template 0.1.0"), "{}", text(&out));

    let broken = copy_template();
    std::fs::write(
        broken.path().join("tests/bad.json"),
        r#"{ "name": "no steps" }"#,
    )
    .unwrap();
    std::fs::write(broken.path().join("assets/bad.json"), "{ not json").unwrap();
    let out = fa_cli(&["plugin", "validate"], broken.path(), &[]);
    assert!(!out.status.success());
    let t = text(&out);
    assert!(
        t.contains("tests/bad.json") && t.contains("assets/bad.json") && t.contains("2 problem(s)"),
        "{t}"
    );

    let bad_manifest = copy_template();
    let m = std::fs::read_to_string(bad_manifest.path().join("manifest.toml")).unwrap();
    std::fs::write(
        bad_manifest.path().join("manifest.toml"),
        m.replace("contract    = \"0.1\"", "contract = \"9.0\""),
    )
    .unwrap();
    let out = fa_cli(&["plugin", "validate"], bad_manifest.path(), &[]);
    assert!(!out.status.success());
    assert!(text(&out).contains("9.0"), "{}", text(&out));
}

#[test]
fn test_runs_the_scenarios_and_reports_failures() {
    let out = fa_cli(&["plugin", "test"], &template_dir(), &[]);
    assert!(out.status.success(), "{}", text(&out));
    assert!(text(&out).contains("ok    basic.json"), "{}", text(&out));

    let wrong = copy_template();
    let s = std::fs::read_to_string(wrong.path().join("tests/basic.json")).unwrap();
    std::fs::write(
        wrong.path().join("tests/basic.json"),
        s.replace("\"Note added\"", "\"Something else\""),
    )
    .unwrap();
    let out = fa_cli(&["plugin", "test"], wrong.path(), &[]);
    assert!(!out.status.success());
    let t = text(&out);
    assert!(
        t.contains("FAIL  basic.json")
            && t.contains("Something else")
            && t.contains("1 of 1 scenario(s) failed"),
        "{t}"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn install_places_the_version_where_the_server_picks_it_up() {
    let data = tempfile::tempdir().unwrap();
    let data_arg = data.path().to_str().unwrap();
    let out = fa_cli(
        &["plugin", "install"],
        &template_dir(),
        &["--data-dir", data_arg],
    );
    assert!(out.status.success(), "{}", text(&out));
    let version = data.path().join("plugins/template/0.1.0");
    for file in ["manifest.toml", "plugin.wasm", "assets/summary-status.json"] {
        assert!(version.join(file).is_file(), "{file} missing");
    }
    assert!(!version.join("tests").exists(), "tests are not installed");
    let leftovers: Vec<_> = std::fs::read_dir(data.path().join("plugins"))
        .unwrap()
        .map(|e| e.unwrap().file_name())
        .collect();
    assert_eq!(
        leftovers,
        vec![std::ffi::OsString::from("template")],
        "no staging folder left"
    );

    let again = fa_cli(
        &["plugin", "install"],
        &template_dir(),
        &["--data-dir", data_arg],
    );
    assert!(!again.status.success());
    assert!(
        text(&again).contains("already installed"),
        "{}",
        text(&again)
    );

    // The server's registry finds it, waiting for an admin.
    let store = Store::open_in_memory(&MasterKey::from_bytes([5; 32]))
        .await
        .unwrap();
    let runtime = Runtime::new(store, Arc::new(NoObserver), Limits::default()).unwrap();
    let registry = Registry::open(runtime, data.path().join("plugins"), "UTC")
        .await
        .unwrap();
    let scanned = registry.scan(chrono::Utc::now().fixed_offset()).await;
    assert_eq!(scanned.len(), 1);
    assert!(matches!(
        scanned[0].1.as_ref().unwrap(),
        InstallOutcome::PendingApproval { .. }
    ));
}
