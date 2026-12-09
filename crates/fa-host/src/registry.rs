//! Installed plugins and hot-swap (ARCHITECTURE section 3).
//!
//! Versions live in `<root>/<plugin-id>/<version>/` (`plugin.wasm`,
//! `manifest.toml`, optional `assets/`). The registry notices new folders
//! ([`Registry::scan`], or [`Registry::watch`] on a timer), validates them,
//! waits for an admin when a version asks for new permissions, migrates
//! records, and switches the live version without a restart. The previous
//! version and a pre-migration snapshot of the plugin's records are kept so
//! the switch can be undone ([`Registry::rollback`]).
//!
//! Calls take a read gate on the plugin ([`Registry::active`]); a switch takes
//! the write side, so it waits for running calls to finish, holds new ones
//! while it migrates, and then they run on the new version.

use std::collections::BTreeMap;
use std::ops::Deref;
use std::path::{Path, PathBuf};
use std::sync::{Arc, RwLock as StdRwLock};
use std::time::Duration;

use fa_contract::{Manifest, Version};
use fa_core::{MemberId, PluginId, Timestamp};
use fa_store::{StoreError, Switch, VersionState};
use thiserror::Error;
use tokio::sync::{Mutex, OwnedRwLockReadGuard, RwLock};

use crate::runtime::MAX_WASM_BYTES;
use crate::{CallContext, LoadError, LoadedPlugin, Runtime};

/// The clock the watcher uses.
pub type Clock = Arc<dyn Fn() -> Timestamp + Send + Sync>;

/// Why a registry operation failed.
#[derive(Debug, Error)]
pub enum RegistryError {
    /// The version folder could not be loaded (files, manifest, component).
    #[error(transparent)]
    Load(#[from] LoadError),
    /// The database failed.
    #[error(transparent)]
    Store(#[from] StoreError),
    /// No such plugin, version or rollback target.
    #[error("not found")]
    NotFound,
    /// The request does not fit the current state, with the reason.
    #[error("{0}")]
    Conflict(String),
}

/// What happened to a version folder.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum InstallOutcome {
    /// Now live.
    Activated {
        /// Plugin id.
        plugin: String,
        /// Version.
        version: String,
    },
    /// Waits for an admin to approve these permission items.
    PendingApproval {
        /// Plugin id.
        plugin: String,
        /// Version.
        version: String,
        /// Permission items not yet approved.
        new_permissions: Vec<String>,
    },
    /// Refused; the old version (if any) stays live.
    Failed {
        /// Plugin id.
        plugin: String,
        /// Version.
        version: String,
        /// Why.
        error: String,
    },
    /// Already known with the same code; nothing done.
    Unchanged,
}

/// What a rollback would do, shown to the admin before confirming.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RollbackPreview {
    /// The live version.
    pub from: String,
    /// The version it would return to.
    pub to: String,
    /// Records created or changed since the switch; they are lost.
    pub records_lost: i64,
}

/// One version as the admin screen shows it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VersionStatus {
    /// Version text.
    pub version: String,
    /// State name (`pending`, `active`, `previous`, `failed`, `retired`, `rolled_back`).
    pub state: &'static str,
    /// Why it failed.
    pub error: Option<String>,
    /// For a pending version: the permission items awaiting approval.
    pub new_permissions: Vec<String>,
    /// The contract version its manifest names.
    pub contract: String,
    /// When the host first saw it (UTC RFC 3339).
    pub installed_at: String,
}

/// One plugin as the admin screen shows it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PluginStatus {
    /// Plugin id.
    pub id: String,
    /// Display name from the newest manifest.
    pub name: String,
    /// Live version.
    pub active: Option<String>,
    /// Rollback target.
    pub previous: Option<String>,
    /// Every version seen, oldest first.
    pub versions: Vec<VersionStatus>,
}

/// A live plugin version, held for the length of a call. While any are
/// held, a switch of that plugin waits.
pub struct Active {
    plugin: LoadedPlugin,
    _gate: OwnedRwLockReadGuard<()>,
}

impl Deref for Active {
    type Target = LoadedPlugin;

    fn deref(&self) -> &LoadedPlugin {
        &self.plugin
    }
}

struct Slot {
    gate: Arc<RwLock<()>>,
    live: StdRwLock<LoadedPlugin>,
}

struct Inner {
    runtime: Runtime,
    root: PathBuf,
    timezone: String,
    slots: StdRwLock<BTreeMap<PluginId, Arc<Slot>>>,
    /// Serialises install, approve and rollback.
    admin: Mutex<()>,
}

/// The installed plugins. Cheap to clone.
#[derive(Clone)]
pub struct Registry {
    inner: Arc<Inner>,
}

impl std::fmt::Debug for Registry {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Registry")
            .field("root", &self.inner.root)
            .finish_non_exhaustive()
    }
}

fn read_limited(path: &Path, what: &'static str, max: usize) -> Result<Vec<u8>, LoadError> {
    let meta = std::fs::metadata(path).map_err(|e| LoadError::Read(what, e.kind().to_string()))?;
    if meta.len() > max as u64 {
        return Err(LoadError::TooLarge);
    }
    std::fs::read(path).map_err(|e| LoadError::Read(what, e.kind().to_string()))
}

impl Registry {
    /// Opens the registry over `root` and loads every live version. A live
    /// version whose code changed on disk or no longer loads is skipped (and
    /// logged): that plugin is unavailable until an admin fixes it.
    /// `timezone` is the family's, for migration calls.
    pub async fn open(
        runtime: Runtime,
        root: impl Into<PathBuf>,
        timezone: impl Into<String>,
    ) -> Result<Self, RegistryError> {
        let registry = Self {
            inner: Arc::new(Inner {
                runtime,
                root: root.into(),
                timezone: timezone.into(),
                slots: StdRwLock::new(BTreeMap::new()),
                admin: Mutex::new(()),
            }),
        };
        let installed = registry.store().plugins().all_installed().await?;
        for p in installed {
            let Ok(id) = PluginId::parse(&p.plugin) else {
                continue;
            };
            match registry.load_known(&id, &p.active_version).await {
                Ok(loaded) => registry.set_live(&id, loaded),
                Err(e) => {
                    tracing::error!(plugin = %id, version = %p.active_version, error = %e, "live plugin version did not load")
                }
            }
        }
        Ok(registry)
    }

    fn store(&self) -> &fa_store::Store {
        self.inner.runtime.store()
    }

    /// The runtime plugins run in.
    #[must_use]
    pub fn runtime(&self) -> &Runtime {
        &self.inner.runtime
    }

    /// The folder version folders live under.
    #[must_use]
    pub fn root(&self) -> &Path {
        &self.inner.root
    }

    /// The live version of `plugin`, held until the returned value is
    /// dropped. `None` when the plugin has no live version.
    pub async fn active(&self, plugin: &PluginId) -> Option<Active> {
        let slot = self.slot(plugin)?;
        let gate = Arc::clone(&slot.gate).read_owned().await;
        let plugin = slot.live.read().ok()?.clone();
        Some(Active {
            plugin,
            _gate: gate,
        })
    }

    /// Ids of plugins with a live version.
    #[must_use]
    pub fn live_ids(&self) -> Vec<PluginId> {
        self.inner
            .slots
            .read()
            .map(|s| s.keys().cloned().collect())
            .unwrap_or_default()
    }

    fn slot(&self, plugin: &PluginId) -> Option<Arc<Slot>> {
        self.inner.slots.read().ok()?.get(plugin).cloned()
    }

    fn set_live(&self, plugin: &PluginId, loaded: LoadedPlugin) {
        if let Some(slot) = self.slot(plugin) {
            if let Ok(mut live) = slot.live.write() {
                *live = loaded;
            }
            return;
        }
        if let Ok(mut slots) = self.inner.slots.write() {
            slots.insert(
                plugin.clone(),
                Arc::new(Slot {
                    gate: Arc::new(RwLock::new(())),
                    live: StdRwLock::new(loaded),
                }),
            );
        }
    }

    fn version_dir(&self, plugin: &PluginId, version: &str) -> PathBuf {
        self.inner.root.join(plugin.as_str()).join(version)
    }

    /// Reads a folder's manifest text and code and compiles them.
    async fn load_files(
        &self,
        dir: &Path,
        manifest: Option<String>,
    ) -> Result<(LoadedPlugin, String), LoadError> {
        let runtime = self.inner.runtime.clone();
        let dir = dir.to_path_buf();
        tokio::task::spawn_blocking(move || {
            let manifest = match manifest {
                Some(m) => m,
                None => {
                    let bytes =
                        read_limited(&dir.join("manifest.toml"), "manifest.toml", 256 * 1024)?;
                    String::from_utf8(bytes)
                        .map_err(|_| LoadError::Read("manifest.toml", "not UTF-8".into()))?
                }
            };
            let wasm = read_limited(&dir.join("plugin.wasm"), "plugin.wasm", MAX_WASM_BYTES)?;
            let loaded = runtime.load(&manifest, &wasm, Some(dir))?;
            Ok((loaded, manifest))
        })
        .await
        .map_err(|e| LoadError::Component(e.to_string()))?
    }

    /// Loads a recorded version with its recorded manifest, checking that
    /// the code on disk is the code that was installed.
    async fn load_known(
        &self,
        plugin: &PluginId,
        version: &str,
    ) -> Result<LoadedPlugin, RegistryError> {
        let row = self
            .store()
            .plugins()
            .version(plugin, version)
            .await?
            .ok_or(RegistryError::NotFound)?;
        let (loaded, _) = self
            .load_files(&self.version_dir(plugin, version), Some(row.manifest))
            .await?;
        if loaded.hash() != row.hash {
            return Err(RegistryError::Conflict(format!(
                "plugin.wasm of {plugin} {version} changed on disk since it was installed"
            )));
        }
        Ok(loaded)
    }

    /// Looks for version folders not seen before and installs each. Errors
    /// are per folder; one bad folder does not stop the others.
    pub async fn scan(
        &self,
        now: Timestamp,
    ) -> Vec<(PathBuf, Result<InstallOutcome, RegistryError>)> {
        let mut found = Vec::new();
        let Ok(plugins) = std::fs::read_dir(&self.inner.root) else {
            return found;
        };
        let mut dirs: Vec<PathBuf> = Vec::new();
        // Names starting with a dot are staging or hidden folders.
        let visible = |e: &std::fs::DirEntry| !e.file_name().to_string_lossy().starts_with('.');
        for p in plugins.flatten().filter(visible) {
            let Ok(versions) = std::fs::read_dir(p.path()) else {
                continue;
            };
            for v in versions.flatten().filter(visible) {
                if v.file_type().is_ok_and(|t| t.is_dir()) {
                    dirs.push(v.path());
                }
            }
        }
        dirs.sort();
        for dir in dirs {
            let known = match self.folder_key(&dir) {
                Some((id, version)) => self
                    .store()
                    .plugins()
                    .version(&id, &version)
                    .await
                    .ok()
                    .flatten()
                    .is_some(),
                None => false,
            };
            if known {
                continue;
            }
            let result = self.install(&dir, now).await;
            found.push((dir, result));
        }
        found
    }

    fn folder_key(&self, dir: &Path) -> Option<(PluginId, String)> {
        let version = dir.file_name()?.to_str()?.to_owned();
        let id = PluginId::parse(dir.parent()?.file_name()?.to_str()?).ok()?;
        Some((id, version))
    }

    /// Installs the version folder `dir`, which must be
    /// `<root>/<plugin-id>/<version>/` with names matching its manifest.
    /// Activates it at once unless it needs approval.
    pub async fn install(
        &self,
        dir: &Path,
        now: Timestamp,
    ) -> Result<InstallOutcome, RegistryError> {
        let _admin = self.inner.admin.lock().await;
        let (id, folder_version) = self
            .folder_key(dir)
            .filter(|_| dir.parent().and_then(Path::parent) == Some(self.inner.root.as_path()))
            .ok_or_else(|| {
                RegistryError::Conflict(format!(
                    "{} is not a <plugin-id>/<version> folder under the plugins folder",
                    dir.display()
                ))
            })?;
        let (loaded, manifest_text) = self.load_files(dir, None).await?;
        let manifest = loaded.manifest().clone();
        let version = manifest.version.to_string();
        if manifest.id != id || version != folder_version {
            return Err(RegistryError::Conflict(format!(
                "folder {id}/{folder_version} holds {} {version}",
                manifest.id
            )));
        }
        let plugins = self.store().plugins();
        if let Some(known) = plugins.version(&id, &version).await? {
            if known.hash == loaded.hash() {
                return Ok(InstallOutcome::Unchanged);
            }
            return Err(RegistryError::Conflict(format!(
                "{id} {version} is already installed with different code; give the new build a new version"
            )));
        }

        let installed = plugins.installed(&id).await?;
        plugins
            .add_version(
                &id,
                &version,
                loaded.hash(),
                &manifest_text,
                VersionState::Pending,
                now,
            )
            .await?;
        if let Some(live) = &installed {
            let live_version = Version::parse(&live.active_version)
                .map_err(|_| RegistryError::Store(StoreError::Corrupt("plugins.active_version")))?;
            if manifest.version <= live_version {
                let error = format!(
                    "{version} is not newer than the live {live_version}; use rollback to go back"
                );
                plugins
                    .set_state(&id, &version, VersionState::Failed, Some(&error))
                    .await?;
                return Ok(InstallOutcome::Failed {
                    plugin: id.to_string(),
                    version,
                    error,
                });
            }
        }
        let approved = installed
            .map(|i| i.approved_permissions)
            .unwrap_or_default();
        let new_permissions: Vec<String> = manifest
            .permissions
            .items()
            .into_iter()
            .filter(|item| !approved.contains(item))
            .collect();
        if !new_permissions.is_empty() {
            return Ok(InstallOutcome::PendingApproval {
                plugin: id.to_string(),
                version,
                new_permissions,
            });
        }
        self.activate(&id, loaded, approved, now).await
    }

    /// An admin approves a pending version's permissions; it is then
    /// migrated and switched in.
    pub async fn approve(
        &self,
        plugin: &PluginId,
        version: &str,
        by: &MemberId,
        now: Timestamp,
    ) -> Result<InstallOutcome, RegistryError> {
        let _admin = self.inner.admin.lock().await;
        let plugins = self.store().plugins();
        let row = plugins
            .version(plugin, version)
            .await?
            .ok_or(RegistryError::NotFound)?;
        if row.state != VersionState::Pending {
            return Err(RegistryError::Conflict(format!(
                "{plugin} {version} is not awaiting approval"
            )));
        }
        let loaded = self.load_known(plugin, version).await?;
        if let Some(live) = plugins.installed(plugin).await?
            && let Ok(live_version) = Version::parse(&live.active_version)
            && loaded.manifest().version <= live_version
        {
            return Err(RegistryError::Conflict(format!(
                "{version} is not newer than the live {live_version}"
            )));
        }
        plugins.mark_approved(plugin, version, by, now).await?;
        let mut approved = plugins
            .installed(plugin)
            .await?
            .map(|i| i.approved_permissions)
            .unwrap_or_default();
        for item in loaded.manifest().permissions.items() {
            if !approved.contains(&item) {
                approved.push(item);
            }
        }
        self.activate(plugin, loaded, approved, now).await
    }

    /// Migrates and switches. Called with the admin lock held.
    async fn activate(
        &self,
        plugin: &PluginId,
        loaded: LoadedPlugin,
        approved: Vec<String>,
        now: Timestamp,
    ) -> Result<InstallOutcome, RegistryError> {
        let plugins = self.store().plugins();
        let version = loaded.manifest().version.to_string();
        let slot = self.slot(plugin);
        // Wait for running calls; hold new ones until the switch is done.
        let _write = match &slot {
            Some(s) => Some(Arc::clone(&s.gate).write_owned().await),
            None => None,
        };
        let previous = plugins.installed(plugin).await?.map(|i| i.active_version);

        if let Some(prev) = &previous {
            let from = Version::parse(prev)
                .map_err(|_| RegistryError::Store(StoreError::Corrupt("plugins.active_version")))?;
            plugins.take_snapshot(plugin, prev, now).await?;
            if let Err(error) = self.migrate_all(plugin, &loaded, &from, now).await {
                plugins.restore_snapshot(plugin, prev).await?;
                plugins
                    .set_state(plugin, &version, VersionState::Failed, Some(&error))
                    .await?;
                tracing::warn!(plugin = %plugin, version = %version, error = %error, "upgrade refused, old version stays live");
                return Ok(InstallOutcome::Failed {
                    plugin: plugin.to_string(),
                    version,
                    error,
                });
            }
        }

        plugins
            .switch(
                plugin,
                &Switch {
                    to: &version,
                    previous: previous.as_deref(),
                    approved_permissions: &approved,
                },
                now,
            )
            .await?;
        self.set_live(plugin, loaded);
        tracing::info!(plugin = %plugin, version = %version, previous = ?previous, "plugin version live");
        Ok(InstallOutcome::Activated {
            plugin: plugin.to_string(),
            version,
        })
    }

    async fn migrate_all(
        &self,
        plugin: &PluginId,
        loaded: &LoadedPlugin,
        from: &Version,
        now: Timestamp,
    ) -> Result<(), String> {
        let subjects = self
            .store()
            .records()
            .subjects(plugin)
            .await
            .map_err(|e| e.to_string())?;
        for subject in subjects {
            let ctx = CallContext::system(subject.clone(), now, self.inner.timezone.clone());
            self.inner
                .runtime
                .migrate(loaded, &ctx, from)
                .await
                .map_err(|e| format!("migrate failed for {subject}: {e}"))?;
        }
        Ok(())
    }

    /// What [`Registry::rollback`] would do.
    pub async fn rollback_preview(
        &self,
        plugin: &PluginId,
    ) -> Result<RollbackPreview, RegistryError> {
        let plugins = self.store().plugins();
        let live = plugins
            .installed(plugin)
            .await?
            .ok_or(RegistryError::NotFound)?;
        let to = live
            .previous_version
            .clone()
            .ok_or(RegistryError::NotFound)?;
        if plugins.snapshot_size(plugin, &to).await?.is_none() {
            return Err(RegistryError::NotFound);
        }
        Ok(RollbackPreview {
            from: live.active_version,
            to,
            records_lost: plugins
                .records_changed_since(plugin, &live.switched_at)
                .await?,
        })
    }

    /// Returns to the previous version and restores the records as they were
    /// before the upgrade. Anything written since is lost.
    pub async fn rollback(
        &self,
        plugin: &PluginId,
        now: Timestamp,
    ) -> Result<RollbackPreview, RegistryError> {
        let _admin = self.inner.admin.lock().await;
        let preview = self.rollback_preview(plugin).await?;
        // Load first: if the old code is gone or changed, nothing changes.
        let loaded = self.load_known(plugin, &preview.to).await?;
        let slot = self.slot(plugin).ok_or(RegistryError::NotFound)?;
        let _write = Arc::clone(&slot.gate).write_owned().await;
        self.store().plugins().rollback(plugin, now).await?;
        self.set_live(plugin, loaded);
        tracing::info!(plugin = %plugin, from = %preview.from, to = %preview.to, "plugin rolled back");
        Ok(preview)
    }

    /// Every plugin the registry has seen, for the admin screen.
    pub async fn status(&self) -> Result<Vec<PluginStatus>, RegistryError> {
        let plugins = self.store().plugins();
        let live: BTreeMap<String, fa_store::InstalledPlugin> = plugins
            .all_installed()
            .await?
            .into_iter()
            .map(|p| (p.plugin.clone(), p))
            .collect();
        let mut out: BTreeMap<String, PluginStatus> = BTreeMap::new();
        for v in plugins.versions(None).await? {
            let installed = live.get(&v.plugin);
            let manifest = Manifest::from_toml(&v.manifest).ok();
            let new_permissions = match (&manifest, v.state) {
                (Some(m), VersionState::Pending) => {
                    let approved = installed
                        .map(|i| i.approved_permissions.clone())
                        .unwrap_or_default();
                    m.permissions
                        .items()
                        .into_iter()
                        .filter(|i| !approved.contains(i))
                        .collect()
                }
                _ => Vec::new(),
            };
            let entry = out.entry(v.plugin.clone()).or_insert_with(|| PluginStatus {
                id: v.plugin.clone(),
                name: String::new(),
                active: installed.map(|i| i.active_version.clone()),
                previous: installed.and_then(|i| i.previous_version.clone()),
                versions: Vec::new(),
            });
            // The name shown is the live version's; until one is live, the
            // first readable manifest's (DECISIONS 885).
            let is_live = entry.active.as_deref() == Some(v.version.as_str());
            if let Some(m) = &manifest
                && (is_live || entry.name.is_empty())
            {
                entry.name = m.name.clone();
            }
            entry.versions.push(VersionStatus {
                version: v.version,
                state: v.state.as_str(),
                error: v.error,
                new_permissions,
                contract: manifest
                    .as_ref()
                    .map(|m| m.contract.clone())
                    .unwrap_or_default(),
                installed_at: v.installed_at,
            });
        }
        Ok(out.into_values().collect())
    }

    /// Scans every `interval` until the returned task is aborted, logging
    /// what each scan did.
    pub fn watch(&self, interval: Duration, clock: Clock) -> tokio::task::JoinHandle<()> {
        let registry = self.clone();
        tokio::spawn(async move {
            let mut ticker = tokio::time::interval(interval);
            ticker.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
            loop {
                ticker.tick().await;
                for (dir, result) in registry.scan(clock()).await {
                    match result {
                        Ok(outcome) => {
                            tracing::info!(dir = %dir.display(), outcome = ?outcome, "plugin folder scanned")
                        }
                        Err(e) => {
                            tracing::warn!(dir = %dir.display(), error = %e, "plugin folder refused")
                        }
                    }
                }
            }
        })
    }
}
