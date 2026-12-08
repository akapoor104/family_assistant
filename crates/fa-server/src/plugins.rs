//! Plugins in the server: the host runtime and registry over
//! `<FA_DATA_DIR>/plugins/`, the folder watcher, and the live-update channel
//! behind `/api/stream`.

use std::path::Path;
use std::sync::{Arc, OnceLock};
use std::time::Duration;

use fa_core::{Event, PluginId, Subject};
use fa_host::{
    InstallOutcome, Limits, NoticeError, Observer, PeerError, PeerRequest, PluginNotice, Registry,
    RegistryError, Runtime,
};
use fa_store::Store;
use serde_json::Value;
use tokio::sync::broadcast;

use crate::clock::{Clock, system_clock};
use crate::health::Health;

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
    /// A plugin was paused by the system or resumed (WP-2.8).
    PluginState {
        /// Plugin id.
        plugin: String,
        /// `suspended` or `resumed`.
        state: &'static str,
    },
}

struct LiveObserver {
    tx: broadcast::Sender<LiveEvent>,
    /// The bus, attached once it exists (it is built over this host).
    bus: Arc<OnceLock<fa_bus::Bus>>,
    health: Health,
    /// The notifier, attached once it exists.
    notifier: Arc<OnceLock<fa_notify::Notifier>>,
    /// The tasks service behind `tasks.*`, attached by the server.
    tasks: Arc<OnceLock<fa_bus::Tasks>>,
    /// The decision gateway behind `decide.*`, attached by the server.
    gateway: Arc<OnceLock<fa_gateway::Gateway>>,
    /// The store and the registry, for `peer.summary` (the registry is
    /// built over this observer, so it is set once it exists).
    store: Store,
    registry: Arc<OnceLock<Registry>>,
}

impl Observer for LiveObserver {
    fn gateway(&self) -> Option<fa_gateway::Gateway> {
        self.gateway.get().cloned()
    }

    fn tasks(&self) -> Option<fa_bus::Tasks> {
        self.tasks.get().cloned()
    }

    fn is_suspended(&self, plugin: &PluginId) -> bool {
        self.health.is_suspended(plugin)
    }

    fn peer_summary<'a>(
        &'a self,
        request: &'a PeerRequest,
    ) -> std::pin::Pin<
        Box<dyn std::future::Future<Output = Result<Option<Value>, PeerError>> + Send + 'a>,
    > {
        Box::pin(async move {
            let Some(registry) = self.registry.get() else {
                return Err(PeerError::Unavailable);
            };
            crate::consent::peer_summary(&self.store, registry, request).await
        })
    }

    fn call_failed<'a>(
        &'a self,
        plugin: &'a PluginId,
        error: &'a fa_host::CallError,
    ) -> std::pin::Pin<Box<dyn std::future::Future<Output = ()> + Send + 'a>> {
        Box::pin(async move { self.health.record_failure(plugin, error).await })
    }

    fn record_changed(&self, plugin: &PluginId, subject: &Subject) {
        // No receivers is fine: nobody has a screen open.
        let _ = self.tx.send(LiveEvent::Record {
            plugin: plugin.to_string(),
            subject: subject.to_string(),
        });
    }

    fn notify<'a>(
        &'a self,
        notice: &'a PluginNotice,
    ) -> std::pin::Pin<Box<dyn std::future::Future<Output = Result<(), NoticeError>> + Send + 'a>>
    {
        Box::pin(async move {
            let Some(notifier) = self.notifier.get() else {
                return Err(NoticeError::Unavailable);
            };
            crate::notify::deliver_plugin_notice(notifier, notice).await
        })
    }

    fn publish<'a>(
        &'a self,
        event: &'a Event,
    ) -> std::pin::Pin<Box<dyn std::future::Future<Output = Result<(), String>> + Send + 'a>> {
        Box::pin(async move {
            let Some(bus) = self.bus.get() else {
                tracing::warn!(topic = %event.topic(), "event published before the bus started; dropped");
                return Ok(());
            };
            bus.publish(event)
                .await
                .map(|_| ())
                .map_err(|e| e.to_string())
        })
    }
}

/// The server's plugin host. Cheap to clone.
#[derive(Clone)]
pub struct Plugins {
    registry: Registry,
    tx: broadcast::Sender<LiveEvent>,
    bus: Arc<OnceLock<fa_bus::Bus>>,
    health: Health,
    notifier: Arc<OnceLock<fa_notify::Notifier>>,
    tasks: Arc<OnceLock<fa_bus::Tasks>>,
    gateway: Arc<OnceLock<fa_gateway::Gateway>>,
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
        Self::open_with_clock(store, data_dir, timezone, system_clock()).await
    }

    /// As [`Plugins::open`], with the clock the failure window uses
    /// (tests move it).
    pub async fn open_with_clock(
        store: Store,
        data_dir: &Path,
        timezone: &str,
        clock: Clock,
    ) -> Result<Self, PluginsError> {
        let (tx, _) = broadcast::channel(256);
        let bus = Arc::new(OnceLock::new());
        let health = Health::new(store.clone(), clock, Arc::clone(&bus), tx.clone());
        health
            .load()
            .await
            .map_err(|e| PluginsError::Runtime(e.to_string()))?;
        let notifier = Arc::new(OnceLock::new());
        let tasks = Arc::new(OnceLock::new());
        let gateway = Arc::new(OnceLock::new());
        let registry_slot = Arc::new(OnceLock::new());
        let observer = Arc::new(LiveObserver {
            tx: tx.clone(),
            bus: Arc::clone(&bus),
            health: health.clone(),
            notifier: Arc::clone(&notifier),
            tasks: Arc::clone(&tasks),
            gateway: Arc::clone(&gateway),
            store: store.clone(),
            registry: Arc::clone(&registry_slot),
        });
        let runtime =
            Runtime::new(store, observer, Limits::default()).map_err(PluginsError::Runtime)?;
        let root = data_dir.join("plugins");
        std::fs::create_dir_all(&root)?;
        let registry = Registry::open(runtime, root, timezone).await?;
        let _ = registry_slot.set(registry.clone());
        Ok(Self {
            registry,
            tx,
            bus,
            health,
            notifier,
            tasks,
            gateway,
        })
    }

    /// The registry.
    #[must_use]
    pub fn registry(&self) -> &Registry {
        &self.registry
    }

    /// The event bus, once attached.
    #[must_use]
    pub fn bus(&self) -> Option<&fa_bus::Bus> {
        self.bus.get()
    }

    /// The decision gateway, once attached.
    #[must_use]
    pub fn gateway(&self) -> Option<&fa_gateway::Gateway> {
        self.gateway.get()
    }

    /// Failure window and suspensions (WP-2.8).
    #[must_use]
    pub fn health(&self) -> &Health {
        &self.health
    }

    /// Plugs the admin notification in (see [`crate::health::AdminAlerts`]).
    pub fn set_admin_alerts(&self, alerts: Arc<dyn crate::health::AdminAlerts>) {
        self.health.set_admin_alerts(alerts);
    }

    /// Gives plugins the tasks service. Until then `tasks.*` answers
    /// `unavailable`. Only the first call has an effect.
    pub fn attach_tasks(&self, tasks: fa_bus::Tasks) {
        let _ = self.tasks.set(tasks);
    }

    /// Gives plugins the decision gateway. Until then `decide.classify`,
    /// `generate` and `research` answer `unavailable`. Only the first call
    /// has an effect.
    pub fn attach_gateway(&self, gateway: fa_gateway::Gateway) {
        let _ = self.gateway.set(gateway);
    }

    /// Routes events plugins publish into `bus`. Only the first call has an
    /// effect; until then published events are dropped with a warning.
    pub fn attach_bus(&self, bus: fa_bus::Bus) {
        let _ = self.bus.set(bus);
    }

    /// Lets plugins notify through `notifier`. Only the first call has an
    /// effect; until then `notify.send` answers `unavailable`.
    pub fn attach_notifier(&self, notifier: fa_notify::Notifier) {
        let _ = self.notifier.set(notifier);
    }

    /// Live updates for `/api/stream`.
    #[must_use]
    pub fn subscribe(&self) -> broadcast::Receiver<LiveEvent> {
        self.tx.subscribe()
    }

    /// A plugin switched version (install, approval or rollback): new code
    /// gets a clean failure record and is resumed if it was suspended
    /// (DECISIONS 187), then open screens are told.
    pub async fn switched(&self, plugin: &str, version: &str) {
        if let Ok(id) = PluginId::parse(plugin)
            && let Err(e) = self.health.resume(&id).await
        {
            tracing::error!(error = %e, plugin, "could not clear failures after a switch");
        }
        self.announce_switch(plugin, version);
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
                    self.switched(&plugin, &version).await;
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
