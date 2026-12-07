//! Builds test plugins for `wasm32-wasip2` (the first run compiles them,
//! later runs reuse the build). Each gets its own target folder so a test
//! build never waits on the workspace's lock.

#![allow(dead_code)]

use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::OnceLock;

fn build(manifest: &Path, target_name: &str, artifact: &str) -> PathBuf {
    let target = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../target")
        .join(target_name);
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
        .arg(manifest)
        .arg("--target-dir")
        .arg(&target)
        .status()
        .expect("run cargo");
    assert!(status.success(), "building {} failed", manifest.display());
    target.join("wasm32-wasip2/release").join(artifact)
}

/// `plugins/_template`.
pub fn template_dir() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../plugins/_template")
}

/// `crates/fa-host/tests/fixture`.
pub fn fixture_dir() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixture")
}

/// The template plugin's component.
pub fn template_wasm() -> &'static Path {
    static BUILT: OnceLock<PathBuf> = OnceLock::new();
    BUILT.get_or_init(|| {
        build(
            &template_dir().join("Cargo.toml"),
            "fa-host-template",
            "fa_plugin_template.wasm",
        )
    })
}

/// The fixture plugin's component.
pub fn fixture_wasm() -> &'static Path {
    static BUILT: OnceLock<PathBuf> = OnceLock::new();
    BUILT.get_or_init(|| {
        build(
            &fixture_dir().join("Cargo.toml"),
            "fa-host-fixture",
            "fa_host_fixture.wasm",
        )
    })
}

/// Writes `<root>/<id>/<version>/` with `wasm` and the manifest at
/// `manifest_path`, its `version` (and optionally `services`) replaced.
pub fn write_version(
    root: &Path,
    manifest_path: &Path,
    wasm: &Path,
    version: &str,
    services: Option<&str>,
) -> PathBuf {
    let mut manifest = std::fs::read_to_string(manifest_path).unwrap();
    let mut out = String::new();
    let mut id = String::new();
    for line in manifest.lines() {
        let key = line.split('=').next().unwrap_or("").trim();
        if key == "id" && id.is_empty() {
            id = line.split('"').nth(1).unwrap().to_owned();
        }
        match (key, services) {
            ("version", _) if !line.starts_with(' ') => {
                out.push_str(&format!("version = \"{version}\"\n"))
            }
            ("services", Some(s)) => out.push_str(&format!("services = {s}\n")),
            _ => {
                out.push_str(line);
                out.push('\n');
            }
        }
    }
    manifest = out;
    let dir = root.join(&id).join(version);
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("manifest.toml"), manifest).unwrap();
    std::fs::copy(wasm, dir.join("plugin.wasm")).unwrap();
    dir
}
