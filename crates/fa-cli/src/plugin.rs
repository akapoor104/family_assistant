//! `fa-cli plugin validate|test|install` (PLUGIN_SDK section 8).
//!
//! A plugin folder is either a source folder (`plugins/my-plugin`, with
//! `Cargo.toml`, `manifest.toml`, `tests/`, optional `assets/`) or a version
//! folder (`manifest.toml`, `plugin.wasm`). The code is `plugin.wasm` in the
//! folder, the file given with `--wasm`, or the release build in the
//! workspace's `target/wasm32-wasip2/release/`.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use anyhow::{Context, Result, bail, ensure};
use chrono::DateTime;
use fa_contract::{Schema, validate};
use fa_core::{MemberId, Mode, Role, Subject};
use fa_host::scenario::run_scenario;
use fa_host::{CallContext, CallError, Limits, LoadedPlugin, NoObserver, Runtime, Viewer};
use fa_store::{MasterKey, Store, Visibility};
use serde_json::{Value, json};

/// Where installed versions go inside the data folder.
pub const INSTALL_DIR: &str = "plugins";

/// What validation found. Errors fail the command; notes do not.
#[derive(Debug, Default)]
pub struct Findings {
    pub errors: Vec<String>,
    pub notes: Vec<String>,
}

/// The code for a plugin folder.
pub fn find_wasm(dir: &Path, explicit: Option<&Path>) -> Result<PathBuf> {
    if let Some(path) = explicit {
        ensure!(path.is_file(), "no file at {}", path.display());
        return Ok(path.to_owned());
    }
    let local = dir.join("plugin.wasm");
    if local.is_file() {
        return Ok(local);
    }
    let cargo = dir.join("Cargo.toml");
    let text = std::fs::read_to_string(&cargo).with_context(|| {
        format!(
            "{} has neither plugin.wasm nor Cargo.toml; pass --wasm",
            dir.display()
        )
    })?;
    let doc: toml::Table = text
        .parse()
        .with_context(|| format!("reading {}", cargo.display()))?;
    let name = doc
        .get("package")
        .and_then(|p| p.get("name"))
        .and_then(|n| n.as_str())
        .context("Cargo.toml has no package name")?
        .replace('-', "_");
    let mut at = std::fs::canonicalize(dir)?;
    loop {
        let built = at.join(format!("target/wasm32-wasip2/release/{name}.wasm"));
        if built.is_file() {
            return Ok(built);
        }
        if at.join("Cargo.lock").is_file() || !at.pop() {
            break;
        }
    }
    bail!(
        "no build of {name} found; run `cargo build -p {} --target wasm32-wasip2 --release` or pass --wasm",
        name.replace('_', "-")
    )
}

async fn runtime() -> Result<Runtime> {
    let mut key = [0u8; 32];
    getrandom::fill(&mut key).map_err(|e| anyhow::anyhow!("random source: {e}"))?;
    let store = Store::open_in_memory(&MasterKey::from_bytes(key)).await?;
    Runtime::new(store, Arc::new(NoObserver), Limits::default()).map_err(anyhow::Error::msg)
}

async fn load(runtime: &Runtime, dir: &Path, wasm: &Path) -> Result<LoadedPlugin> {
    let manifest = std::fs::read_to_string(dir.join("manifest.toml"))
        .with_context(|| format!("reading {}", dir.join("manifest.toml").display()))?;
    let wasm = std::fs::read(wasm).with_context(|| format!("reading {}", wasm.display()))?;
    let runtime = runtime.clone();
    let dir = dir.to_owned();
    tokio::task::spawn_blocking(move || runtime.load(&manifest, &wasm, Some(dir)))
        .await?
        .map_err(anyhow::Error::from)
}

fn sample_ctx(mode: Mode) -> CallContext {
    CallContext {
        viewer: Viewer::Member {
            id: MemberId::parse("m_check").expect("valid id"),
            role: Role::Adult,
            mode,
        },
        subject: Subject::parse("m_check").expect("valid id"),
        visibility: Visibility::Owner,
        now: DateTime::parse_from_rfc3339("2027-01-01T09:00:00Z").expect("valid time"),
        timezone: "UTC".into(),
    }
}

/// Scenario files in `<dir>/tests/`, sorted.
fn scenario_files(dir: &Path) -> Result<Vec<PathBuf>> {
    let tests = dir.join("tests");
    if !tests.is_dir() {
        return Ok(Vec::new());
    }
    let mut files: Vec<PathBuf> = std::fs::read_dir(&tests)?
        .filter_map(|e| e.ok().map(|e| e.path()))
        .filter(|p| p.extension().is_some_and(|e| e == "json"))
        .collect();
    files.sort();
    Ok(files)
}

fn read_json(path: &Path) -> Result<Value> {
    let text =
        std::fs::read_to_string(path).with_context(|| format!("reading {}", path.display()))?;
    serde_json::from_str(&text).with_context(|| format!("{} is not JSON", path.display()))
}

/// Checks the manifest, that the code is a component exporting the
/// contract, that every view renders a valid screen (on an empty store, in
/// each mode it is offered in) and the summary is a valid card, and that
/// scenario and asset files are well formed.
pub async fn validate_dir(dir: &Path, wasm: &Path) -> Result<Findings> {
    let runtime = runtime().await?;
    let plugin = load(&runtime, dir, wasm).await?;
    let manifest = plugin.manifest().clone();
    let mut f = Findings::default();
    f.notes.push(format!(
        "{} {} (contract {}), {} views",
        manifest.id,
        manifest.version,
        manifest.contract,
        manifest.views.len()
    ));

    for view in &manifest.views {
        for mode in [Mode::Standard, Mode::Kid, Mode::Senior, Mode::Hub] {
            if view.hide_in.contains(&mode) {
                continue;
            }
            match runtime
                .render(&plugin, &sample_ctx(mode), &view.id, &json!({}))
                .await
            {
                Ok(_) => {}
                // A view may need params (an id); that is not a defect.
                Err(CallError::Plugin { kind, message }) => f.notes.push(format!(
                    "view {} ({mode:?}) without params: {} {message}",
                    view.id,
                    kind.as_str()
                )),
                Err(e) => f.errors.push(format!("view {} ({mode:?}): {e}", view.id)),
            }
        }
    }
    if let Err(e) = runtime.summary(&plugin, &sample_ctx(Mode::Standard)).await {
        f.errors.push(format!("summary: {e}"));
    }

    let scenarios = scenario_files(dir)?;
    if scenarios.is_empty() {
        f.notes.push("no scenario files in tests/".into());
    }
    for path in scenarios {
        match read_json(&path) {
            Ok(v) => {
                if let Err(e) = validate(Schema::Scenario, &v) {
                    f.errors.push(format!("{}: {e}", path.display()));
                }
            }
            Err(e) => f.errors.push(format!("{e:#}")),
        }
    }
    let assets = dir.join("assets");
    if assets.is_dir() {
        for entry in std::fs::read_dir(&assets)? {
            let path = entry?.path();
            if path.extension().is_some_and(|e| e != "json") {
                continue;
            }
            match read_json(&path) {
                // A data pack (its `format` says so) must meet its schema:
                // sources, and a reviewer or `null` for none yet.
                Ok(v) if v["format"] == "family-assistant/data-pack" => {
                    if let Err(e) = validate(Schema::DataPack, &v) {
                        f.errors.push(format!("{}: {e}", path.display()));
                    }
                }
                Ok(_) => {}
                Err(e) => f.errors.push(format!("{e:#}")),
            }
        }
    }
    Ok(f)
}

/// One scenario's result.
#[derive(Debug)]
pub struct TestResult {
    pub file: PathBuf,
    pub name: String,
    pub failures: Vec<String>,
}

/// Runs every scenario in `<dir>/tests/` against an in-memory host.
pub async fn test_dir(dir: &Path, wasm: &Path) -> Result<Vec<TestResult>> {
    let runtime = runtime().await?;
    let plugin = load(&runtime, dir, wasm).await?;
    let files = scenario_files(dir)?;
    ensure!(
        !files.is_empty(),
        "no scenario files in {}",
        dir.join("tests").display()
    );
    let mut results = Vec::new();
    for file in files {
        let scenario = read_json(&file)?;
        let outcome = run_scenario(&runtime, &plugin, &scenario)
            .await
            .with_context(|| format!("running {}", file.display()))?;
        results.push(TestResult {
            file,
            name: outcome.name,
            failures: outcome.failures,
        });
    }
    Ok(results)
}

fn copy_dir(from: &Path, to: &Path) -> Result<()> {
    std::fs::create_dir_all(to)?;
    for entry in std::fs::read_dir(from)? {
        let entry = entry?;
        let kind = entry.file_type()?;
        let target = to.join(entry.file_name());
        if kind.is_dir() {
            copy_dir(&entry.path(), &target)?;
        } else if kind.is_file() {
            std::fs::copy(entry.path(), &target)?;
        }
        // Links and other kinds are not copied.
    }
    Ok(())
}

/// Validates, then copies the version into
/// `<data_dir>/plugins/<id>/<version>/` (staged and renamed into place, so
/// the server's watcher never sees a half-copied folder). The server picks
/// it up on its next scan. Returns the new folder.
pub async fn install_dir(dir: &Path, wasm: &Path, data_dir: &Path) -> Result<(PathBuf, Findings)> {
    let findings = validate_dir(dir, wasm).await?;
    if !findings.errors.is_empty() {
        return Ok((PathBuf::new(), findings));
    }
    let manifest =
        fa_contract::Manifest::from_toml(&std::fs::read_to_string(dir.join("manifest.toml"))?)?;
    let root = data_dir.join(INSTALL_DIR);
    let target = root
        .join(manifest.id.as_str())
        .join(manifest.version.to_string());
    ensure!(
        !target.exists(),
        "{} {} is already installed; give the new build a new version",
        manifest.id,
        manifest.version
    );
    std::fs::create_dir_all(target.parent().context("target has a parent")?)?;
    let staging = tempfile::Builder::new()
        .prefix(".staging-")
        .tempdir_in(&root)
        .context("creating a staging folder")?;
    std::fs::copy(
        dir.join("manifest.toml"),
        staging.path().join("manifest.toml"),
    )?;
    std::fs::copy(wasm, staging.path().join("plugin.wasm"))?;
    if dir.join("assets").is_dir() {
        copy_dir(&dir.join("assets"), &staging.path().join("assets"))?;
    }
    let staged = staging.keep();
    std::fs::rename(&staged, &target)
        .with_context(|| format!("moving into {}", target.display()))?;
    Ok((target, findings))
}
