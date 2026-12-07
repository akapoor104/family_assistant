//! Plugins in the server: the host runtime and registry over
//! `<FA_DATA_DIR>/plugins/`, the folder watcher, and the live-update channel
//! behind `/api/stream`.

use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use fa_core::{Event, PluginId, Subject};
use fa_host::{InstallOutcome, Limits, Observer, Registry, RegistryError, Runtime};
use fa_store::Store;
use tokio::sync::broadcast;

use crate::clock::Clock;

/// How often the plugins folder is scanned for new versions.
pub const SCAN_EVERY: Duration = Duration::from_secs(30);

/// Why the plugin host could not start.
#[derive(Debug, thiserror::Error)]
pub enum PluginsError {
    /// The runtime could not be built.
    #[error("plugin runtime: {0}")]
    Runtime(String),
    /// The plugins folder could not be created.
    #[error("plugins folder: {0}")]
    Folder(#[from] std::io::Error),
    /// The registry could not read its state.
    #[error(transparent)]
    Registry(#[from] RegistryError),
}

/// Something the open screens may want to reload.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LiveEvent {
    /// A plugin wrote a record for this subject.
    Record {
        /// Plugin id.
        plugin: String,
        /// Member or household.
        subject: String,
    },
    /// A plugin was switched to another version.
    Plugin {
        /// Plugin id.
        plugin: String,
        /// The live version now.
        version: String,
    },
}

struct LiveObserver {
    tx: broadcast::Sender<LiveEvent>,
}

impl Observer for LiveObserver {
    fn record_changed(&self, plugin: &PluginId, subject: &Subject) {
        // No receivers is fine: nobody has a screen open.
        let _ = self.tx.send(LiveEvent::Record {
            plugin: plugin.to_string(),
            subject: subject.to_string(),
        });
    }

    fn published(&self, _event: &Event) {
        // Delivered by the bus once it exists (WP-2.4).
    }
}

/// The server's plugin host. Cheap to clone.
#[derive(Clone)]
pub struct Plugins {
    registry: Registry,
    tx: broadcast::Sender<LiveEvent>,
}

impl std::fmt::Debug for Plugins {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Plugins").finish_non_exhaustive()
    }
}

impl Plugins {
    /// Starts the runtime and loads the live versions from
    /// `<data_dir>/plugins/`.
    pub async fn open(store: Store, data_dir: &Path, timezone: &str) -> Result<Self, PluginsError> {
        let (tx, _) = broadcast::channel(256);
        let observer = Arc::new(LiveObserver { tx: tx.clone() });
        let runtime =
            Runtime::new(store, observer, Limits::default()).map_err(PluginsError::Runtime)?;
        let root = data_dir.join("plugins");
        std::fs::create_dir_all(&root)?;
        let registry = Registry::open(runtime, root, timezone).await?;
        Ok(Self { registry, tx })
    }

    /// The registry.
    #[must_use]
    pub fn registry(&self) -> &Registry {
        &self.registry
    }

    /// Live updates for `/api/stream`.
    #[must_use]
    pub fn subscribe(&self) -> broadcast::Receiver<LiveEvent> {
        self.tx.subscribe()
    }

    /// Tells open screens that a plugin switched version.
    pub fn announce_switch(&self, plugin: &str, version: &str) {
        let _ = self.tx.send(LiveEvent::Plugin {
            plugin: plugin.to_owned(),
            version: version.to_owned(),
        });
    }

    /// Scans the plugins folder now and announces any switch.
    pub async fn scan(&self, clock: &Clock) {
        for (dir, result) in self.registry.scan(clock()).await {
            match result {
                Ok(InstallOutcome::Activated { plugin, version }) => {
                    tracing::info!(plugin, version, "plugin version live");
                    self.announce_switch(&plugin, &version);
                }
                Ok(InstallOutcome::PendingApproval {
                    plugin,
                    version,
                    new_permissions,
                }) => {
                    tracing::info!(
                        plugin,
                        version,
                        ?new_permissions,
                        "plugin version waits for an admin"
                    );
                }
                Ok(InstallOutcome::Failed {
                    plugin,
                    version,
                    error,
                }) => {
                    tracing::warn!(plugin, version, error, "plugin version refused");
                }
                Ok(InstallOutcome::Unchanged) => {}
                Err(e) => tracing::warn!(dir = %dir.display(), error = %e, "plugin folder refused"),
            }
        }
    }

    /// Scans every [`SCAN_EVERY`] until aborted.
    #[must_use]
    pub fn spawn_watcher(&self, clock: Clock) -> tokio::task::JoinHandle<()> {
        let this = self.clone();
        tokio::spawn(async move {
            let mut tick = tokio::time::interval(SCAN_EVERY);
            tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
            loop {
                tick.tick().await;
                this.scan(&clock).await;
            }
        })
    }
}
