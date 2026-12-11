//! The WebAssembly runtime: loading plugins and calling them.

use std::fmt;
use std::future::Future;
use std::path::{Path, PathBuf};
use std::pin::Pin;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use fa_contract::{DecideKind, Manifest, Schema, Service, validate};
use fa_core::{Event, Mode, PluginId, Role, Subject};
use fa_store::{RecordScope, Store};
use serde_json::Value;
use sha2::{Digest, Sha256};
use thiserror::Error;
use wasmtime::component::{Component, HasSelf, Linker};
use wasmtime::{Config, Engine, Trap};

use crate::bindings::{Plugin, PluginPre, WitCtx, WitError, WitEvent};
use crate::call::{CallContext, CallError, PluginErrorKind, Viewer};
use crate::state::{CallEnv, State};
use crate::tables::TableSet;

/// How often the epoch advances; the time-limit granularity.
const EPOCH_TICK: Duration = Duration::from_millis(10);

/// Largest plugin result accepted, in bytes.
const MAX_OUTPUT_BYTES: usize = 1024 * 1024;

/// Largest `plugin.wasm` accepted, in bytes.
pub const MAX_WASM_BYTES: usize = 32 * 1024 * 1024;

/// Per-call limits (ARCHITECTURE section 3).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Limits {
    /// Time limit for an ordinary call.
    pub call_timeout: Duration,
    /// Time limit for plugins that may use `classify` or `web`.
    pub slow_call_timeout: Duration,
    /// Linear memory cap.
    pub memory_bytes: usize,
    /// Log lines kept per call.
    pub log_lines_per_call: u32,
}

impl Default for Limits {
    fn default() -> Self {
        Self {
            call_timeout: Duration::from_secs(2),
            slow_call_timeout: Duration::from_secs(10),
            memory_bytes: 64 * 1024 * 1024,
            log_lines_per_call: 50,
        }
    }
}

/// Told about side effects of plugin calls. The server uses it to refresh
/// open screens (ARCHITECTURE 5.6); the bus (WP-2.4) will take events from it.
pub trait Observer: Send + Sync {
    /// A plugin wrote or deleted a record for `subject`.
    fn record_changed(&self, _plugin: &PluginId, _subject: &Subject) {}
    /// A plugin published an event. Fire-and-forget notification; the bus
    /// takes the event through [`Observer::publish`].
    fn published(&self, _event: &Event) {}
    /// Takes a published event into the bus. The plugin's `bus.publish` call
    /// returns only after this, so an event the plugin was told about is
    /// stored. An error makes `bus.publish` fail with `failed`. The default
    /// accepts and drops the event, for tests and tools without a bus.
    fn publish<'a>(
        &'a self,
        event: &'a Event,
    ) -> Pin<Box<dyn Future<Output = Result<(), String>> + Send + 'a>> {
        self.published(event);
        Box::pin(std::future::ready(Ok(())))
    }
    /// Whether the system has paused `plugin` (WP-2.8). A paused plugin's
    /// calls are refused with [`CallError::Suspended`] before any code runs.
    /// Sync and cheap: it is asked before every call.
    fn is_suspended(&self, _plugin: &PluginId) -> bool {
        false
    }
    /// A call to `plugin` failed in a way that counts against it
    /// ([`CallError::counts_as_failure`]). The server keeps the failure
    /// window and decides on suspension.
    fn call_failed<'a>(
        &'a self,
        _plugin: &'a PluginId,
        _error: &'a CallError,
    ) -> Pin<Box<dyn Future<Output = ()> + Send + 'a>> {
        Box::pin(std::future::ready(()))
    }
    /// Hands a plugin's notification to the notifier (`fa-notify`), which
    /// stores it in the inbox and picks outside channels. The default has no
    /// notifier and answers [`NoticeError::Unavailable`], which plugins must
    /// cope with (CLAUDE.md rule 7).
    fn notify<'a>(
        &'a self,
        _notice: &'a PluginNotice,
    ) -> Pin<Box<dyn Future<Output = Result<(), NoticeError>> + Send + 'a>> {
        Box::pin(std::future::ready(Err(NoticeError::Unavailable)))
    }
    /// The decision gateway behind `decide.classify`, `decide.generate` and
    /// `decide.research` (WP-4.1). `None` makes them answer `unavailable`,
    /// as in a host without AI (tests, `fa-cli`).
    fn gateway(&self) -> Option<fa_gateway::Gateway> {
        None
    }
    /// The tasks service behind `tasks.*` (WP-2.5). `None` makes the
    /// service answer `unavailable`, as in a host without tasks.
    fn tasks(&self) -> Option<fa_bus::Tasks> {
        None
    }
    /// Answers `peer.summary` (WP-2.3). The host has already checked that
    /// the caller's manifest grants `peer` and lists the peer. The server
    /// decides consent and, when allowed, runs the peer's `summary` through
    /// [`Runtime::peer_summary`]. `Ok(None)` means the peer is off for the
    /// subject or consent does not allow it (the contract's "none"). The
    /// default answers [`PeerError::Unavailable`], as a host without peers.
    fn peer_summary<'a>(
        &'a self,
        _request: &'a PeerRequest,
    ) -> Pin<Box<dyn Future<Output = Result<Option<Value>, PeerError>> + Send + 'a>> {
        Box::pin(std::future::ready(Err(PeerError::Unavailable)))
    }
}

/// A plugin's `peer.summary` call, already checked against its manifest.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PeerRequest {
    /// The calling plugin.
    pub caller: PluginId,
    /// The plugin whose summary is asked for.
    pub peer: PluginId,
    /// `ctx.subject` of the calling plugin.
    pub subject: Subject,
    /// The viewer of the calling plugin's call (who consent is decided for).
    pub viewer: Viewer,
    /// `ctx.now` of the calling plugin's call.
    pub now: fa_core::Timestamp,
    /// `ctx.timezone` of the calling plugin's call.
    pub timezone: String,
}

/// Why a peer summary could not be had.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PeerError {
    /// No peer service, or the peer failed; plugins must cope (rule 7).
    Unavailable,
}

/// How urgent a plugin's notification is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NoticeSeverity {
    /// Nice to know.
    Info,
    /// Someone should act.
    ActionNeeded,
    /// Now.
    Urgent,
}

/// A notification a plugin asked to send, already checked against its
/// manifest: the service is granted, the data class is within
/// `data_class_max`, the text is within bounds, and the link (if any) names
/// the plugin's own view.
#[derive(Debug, Clone, PartialEq)]
pub struct PluginNotice {
    /// The sending plugin.
    pub plugin: PluginId,
    /// The plugin's family, for a generic title.
    pub family: String,
    /// `ctx.subject`: a member, or a household whose adults are told.
    pub subject: Subject,
    /// How urgent.
    pub severity: NoticeSeverity,
    /// Headline.
    pub title: String,
    /// Detail.
    pub body: String,
    /// Link object, if any.
    pub link: Option<serde_json::Value>,
    /// Data class label.
    pub data_class: fa_core::DataClass,
}

/// Why the host could not take a notification.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum NoticeError {
    /// No notification service is attached.
    Unavailable,
    /// The notification was refused, with a short reason.
    Failed(String),
}

/// An observer that ignores everything.
#[derive(Debug, Default, Clone, Copy)]
pub struct NoObserver;

impl Observer for NoObserver {}

/// A plugin that could not be loaded.
#[derive(Debug, Error)]
pub enum LoadError {
    /// A file is missing or unreadable.
    #[error("cannot read {0}: {1}")]
    Read(&'static str, String),
    /// The manifest is invalid.
    #[error(transparent)]
    Manifest(#[from] fa_contract::ContractError),
    /// The code is not a component matching the contract.
    #[error("plugin.wasm is not a valid plugin component: {0}")]
    Component(String),
    /// The code is too large.
    #[error("plugin.wasm is larger than 32 MiB")]
    TooLarge,
}

/// A compiled plugin version, ready to call. Cheap to clone.
#[derive(Clone)]
pub struct LoadedPlugin {
    inner: Arc<LoadedInner>,
}

struct LoadedInner {
    manifest: Arc<Manifest>,
    hash: String,
    dir: Option<PathBuf>,
    /// Decision tables read from `assets/`, compiled once.
    tables: Arc<TableSet>,
    pre: PluginPre<State>,
    timeout: Duration,
}

impl LoadedPlugin {
    /// The checked manifest.
    #[must_use]
    pub fn manifest(&self) -> &Manifest {
        &self.inner.manifest
    }

    /// SHA-256 of `plugin.wasm`, hex.
    #[must_use]
    pub fn hash(&self) -> &str {
        &self.inner.hash
    }

    /// The folder it was loaded from, if any.
    #[must_use]
    pub fn dir(&self) -> Option<&Path> {
        self.inner.dir.as_deref()
    }

    /// The time limit for its calls.
    #[must_use]
    pub fn timeout(&self) -> Duration {
        self.inner.timeout
    }
}

impl fmt::Debug for LoadedPlugin {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("LoadedPlugin")
            .field("id", &self.manifest().id)
            .field("version", &self.manifest().version.to_string())
            .field("hash", &self.hash())
            .finish_non_exhaustive()
    }
}

/// The plugin runtime. Cheap to clone; clones share the engine.
#[derive(Clone)]
pub struct Runtime {
    inner: Arc<RuntimeInner>,
}

struct RuntimeInner {
    engine: Engine,
    linker: Linker<State>,
    store: Store,
    observer: Arc<dyn Observer>,
    limits: Limits,
    _ticker: Arc<Ticker>,
}

/// Stops the epoch thread when the last runtime sharing the engine is gone.
struct Ticker(Arc<AtomicBool>);

impl Drop for Ticker {
    fn drop(&mut self) {
        self.0.store(true, Ordering::Relaxed);
    }
}

impl fmt::Debug for Runtime {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Runtime")
            .field("limits", &self.inner.limits)
            .finish_non_exhaustive()
    }
}

/// One call to make.
enum Call<'a> {
    Render {
        view: &'a str,
        params: String,
    },
    Action {
        name: &'a str,
        payload: String,
    },
    HandleEvent {
        event: WitEvent,
    },
    Intake {
        text: &'a str,
    },
    Summary,
    /// `summary` for another plugin's `peer.summary`: that call may not ask
    /// for peers itself, so summaries never chain or loop.
    PeerSummary,
    Report {
        period: &'a str,
    },
    Migrate {
        from: String,
    },
}

impl Runtime {
    /// Builds the engine and starts the epoch ticker that enforces time limits.
    pub fn new(store: Store, observer: Arc<dyn Observer>, limits: Limits) -> Result<Self, String> {
        let mut config = Config::new();
        config.wasm_component_model(true);
        config.epoch_interruption(true);
        let engine = Engine::new(&config).map_err(|e| e.to_string())?;
        let mut linker = Linker::<State>::new(&engine);
        wasmtime_wasi::p2::add_to_linker_async(&mut linker).map_err(|e| e.to_string())?;
        Plugin::add_to_linker::<State, HasSelf<State>>(&mut linker, |s| s)
            .map_err(|e| e.to_string())?;

        let stop_ticker = Arc::new(AtomicBool::new(false));
        let ticker_engine = engine.clone();
        let stop = Arc::clone(&stop_ticker);
        std::thread::Builder::new()
            .name("fa-host-epoch".into())
            .spawn(move || {
                while !stop.load(Ordering::Relaxed) {
                    std::thread::sleep(EPOCH_TICK);
                    ticker_engine.increment_epoch();
                }
            })
            .map_err(|e| e.to_string())?;

        Ok(Self {
            inner: Arc::new(RuntimeInner {
                engine,
                linker,
                store,
                observer,
                limits,
                _ticker: Arc::new(Ticker(stop_ticker)),
            }),
        })
    }

    /// A runtime sharing this one's engine (so plugins loaded by either work
    /// in both) but with its own store and observer. Used to run scenario
    /// tests against fresh in-memory stores without recompiling.
    #[must_use]
    pub fn fork(&self, store: Store, observer: Arc<dyn Observer>) -> Self {
        Self {
            inner: Arc::new(RuntimeInner {
                engine: self.inner.engine.clone(),
                linker: self.inner.linker.clone(),
                store,
                observer,
                limits: self.inner.limits,
                _ticker: Arc::clone(&self.inner._ticker),
            }),
        }
    }

    /// The store plugins' records live in.
    #[must_use]
    pub fn store(&self) -> &Store {
        &self.inner.store
    }

    /// Reads `manifest.toml` and `plugin.wasm` from a plugin folder and
    /// compiles it. Compiling takes a while; it runs on a blocking thread.
    pub async fn load_dir(&self, dir: &Path) -> Result<LoadedPlugin, LoadError> {
        let manifest = tokio::fs::read_to_string(dir.join("manifest.toml"))
            .await
            .map_err(|e| LoadError::Read("manifest.toml", e.kind().to_string()))?;
        let meta = tokio::fs::metadata(dir.join("plugin.wasm"))
            .await
            .map_err(|e| LoadError::Read("plugin.wasm", e.kind().to_string()))?;
        if meta.len() > MAX_WASM_BYTES as u64 {
            return Err(LoadError::TooLarge);
        }
        let wasm = tokio::fs::read(dir.join("plugin.wasm"))
            .await
            .map_err(|e| LoadError::Read("plugin.wasm", e.kind().to_string()))?;
        let this = self.clone();
        let dir = dir.to_path_buf();
        tokio::task::spawn_blocking(move || this.load(&manifest, &wasm, Some(dir)))
            .await
            .map_err(|e| LoadError::Component(e.to_string()))?
    }

    /// Checks a manifest and compiles the code. Blocking.
    pub fn load(
        &self,
        manifest_toml: &str,
        wasm: &[u8],
        dir: Option<PathBuf>,
    ) -> Result<LoadedPlugin, LoadError> {
        let manifest = Manifest::from_toml(manifest_toml)?;
        if wasm.len() > MAX_WASM_BYTES {
            return Err(LoadError::TooLarge);
        }
        let hash = hex(&Sha256::digest(wasm));
        let component = Component::new(&self.inner.engine, wasm)
            .map_err(|e| LoadError::Component(format!("{e:#}")))?;
        let instance_pre = self
            .inner
            .linker
            .instantiate_pre(&component)
            .map_err(|e| LoadError::Component(format!("{e:#}")))?;
        let pre =
            PluginPre::new(instance_pre).map_err(|e| LoadError::Component(format!("{e:#}")))?;
        let p = &manifest.permissions;
        let slow = p.decide.contains(&DecideKind::Classify) || p.allows(Service::Web);
        let timeout = if slow {
            self.inner.limits.slow_call_timeout
        } else {
            self.inner.limits.call_timeout
        };
        Ok(LoadedPlugin {
            inner: Arc::new(LoadedInner {
                manifest: Arc::new(manifest),
                hash,
                tables: Arc::new(TableSet::new(dir.clone())),
                dir,
                pre,
                timeout,
            }),
        })
    }

    /// `render`: a screen description for a declared view.
    pub async fn render(
        &self,
        plugin: &LoadedPlugin,
        ctx: &CallContext,
        view: &str,
        params: &Value,
    ) -> Result<Value, CallError> {
        let Some(declared) = plugin.manifest().view(view) else {
            return Err(CallError::Undeclared(format!("view {view}")));
        };
        if let Viewer::Member { mode, .. } = &ctx.viewer
            && declared.hide_in.contains(mode)
        {
            return Err(CallError::Undeclared(format!("view {view} in this mode")));
        }
        let params = object_json(params, "params")?;
        self.guarded(plugin, async {
            let out = self
                .invoke(plugin, ctx, Call::Render { view, params })
                .await?;
            checked(out, Schema::View)
        })
        .await
    }

    /// `action`: runs a named action.
    pub async fn action(
        &self,
        plugin: &LoadedPlugin,
        ctx: &CallContext,
        name: &str,
        payload: &Value,
    ) -> Result<Value, CallError> {
        let payload = object_json(payload, "payload")?;
        self.guarded(plugin, async {
            let out = self
                .invoke(plugin, ctx, Call::Action { name, payload })
                .await?;
            checked(out, Schema::ActionResult)
        })
        .await
    }

    /// `handle-event`: delivers an event.
    pub async fn handle_event(
        &self,
        plugin: &LoadedPlugin,
        ctx: &CallContext,
        event: &Event,
    ) -> Result<(), CallError> {
        let event = WitEvent {
            id: event.id().to_string(),
            topic: event.topic().to_string(),
            owner: event.owner().to_string(),
            source: event.source().to_string(),
            data_class: match event.data_class() {
                fa_core::DataClass::Public => crate::bindings::WitDataClass::Public,
                _ => crate::bindings::WitDataClass::Personal,
            },
            payload: event.payload().to_string(),
            at: event.at().to_rfc3339(),
        };
        self.guarded(plugin, async {
            self.invoke(plugin, ctx, Call::HandleEvent { event })
                .await
                .map(|_| ())
        })
        .await
    }

    /// `intake`: a confirm card, a question, or no claim.
    pub async fn intake(
        &self,
        plugin: &LoadedPlugin,
        ctx: &CallContext,
        text: &str,
    ) -> Result<Value, CallError> {
        self.guarded(plugin, async {
            let out = self.invoke(plugin, ctx, Call::Intake { text }).await?;
            checked(out, Schema::IntakeResult)
        })
        .await
    }

    /// `summary`: the summary card.
    pub async fn summary(
        &self,
        plugin: &LoadedPlugin,
        ctx: &CallContext,
    ) -> Result<Value, CallError> {
        self.guarded(plugin, async {
            let out = self.invoke(plugin, ctx, Call::Summary).await?;
            checked(out, Schema::SummaryCard)
        })
        .await
    }

    /// `summary` on behalf of another plugin's `peer.summary` call. The
    /// server calls this after deciding consent; inside it, `peer.summary`
    /// answers `unavailable`, so peer calls never nest.
    pub async fn peer_summary(
        &self,
        plugin: &LoadedPlugin,
        ctx: &CallContext,
    ) -> Result<Value, CallError> {
        self.guarded(plugin, async {
            let out = self.invoke(plugin, ctx, Call::PeerSummary).await?;
            checked(out, Schema::SummaryCard)
        })
        .await
    }

    /// `report`: a report section for a period.
    pub async fn report(
        &self,
        plugin: &LoadedPlugin,
        ctx: &CallContext,
        period: &str,
    ) -> Result<Value, CallError> {
        self.guarded(plugin, async {
            let out = self.invoke(plugin, ctx, Call::Report { period }).await?;
            checked(out, Schema::ReportSection)
        })
        .await
    }

    /// `migrate`: upgrades one subject's records from `from`.
    pub async fn migrate(
        &self,
        plugin: &LoadedPlugin,
        ctx: &CallContext,
        from: &fa_contract::Version,
    ) -> Result<(), CallError> {
        self.invoke(
            plugin,
            ctx,
            Call::Migrate {
                from: from.to_string(),
            },
        )
        .await
        .map(|_| ())
    }

    /// Whether the system has paused this plugin (WP-2.8).
    #[must_use]
    pub fn is_suspended(&self, plugin: &PluginId) -> bool {
        self.inner.observer.is_suspended(plugin)
    }

    /// Runs one call for a member, event or schedule: refused while the
    /// plugin is suspended, and a failure that counts is reported to the
    /// observer (DECISIONS 185). `migrate` is not guarded: a failing
    /// migration already stops the switch.
    async fn guarded<T>(
        &self,
        plugin: &LoadedPlugin,
        call: impl Future<Output = Result<T, CallError>>,
    ) -> Result<T, CallError> {
        let id = &plugin.manifest().id;
        if self.inner.observer.is_suspended(id) {
            return Err(CallError::Suspended);
        }
        let result = call.await;
        if let Err(e) = &result
            && e.counts_as_failure()
        {
            self.inner.observer.call_failed(id, e).await;
        }
        result
    }

    async fn invoke(
        &self,
        plugin: &LoadedPlugin,
        ctx: &CallContext,
        call: Call<'_>,
    ) -> Result<Option<String>, CallError> {
        let inner = &plugin.inner;
        let env = CallEnv {
            store: self.inner.store.clone(),
            observer: Arc::clone(&self.inner.observer),
            manifest: Arc::clone(&inner.manifest),
            scope: RecordScope {
                plugin: inner.manifest.id.clone(),
                subject: ctx.subject.clone(),
                visibility: ctx.visibility,
            },
            now: ctx.now,
            actor: match &ctx.viewer {
                Viewer::Member { id, .. } => Some(id.clone()),
                Viewer::System | Viewer::Display { .. } => None,
            },
            log_lines_left: self.inner.limits.log_lines_per_call,
            viewer: ctx.viewer.clone(),
            timezone: ctx.timezone.clone(),
            in_peer: matches!(call, Call::PeerSummary),
            tables: Arc::clone(&inner.tables),
        };
        let mut store = wasmtime::Store::new(
            &self.inner.engine,
            State::new(env, self.inner.limits.memory_bytes),
        );
        store.limiter(|s| &mut s.limits);
        let ticks = u64::try_from(inner.timeout.as_millis() / EPOCH_TICK.as_millis())
            .unwrap_or(u64::MAX)
            .max(1);
        store.set_epoch_deadline(ticks);
        store.epoch_deadline_trap();

        let wit_ctx = wit_ctx(ctx);
        let run = async {
            let instance = inner.pre.instantiate_async(&mut store).await?;
            let out = match call {
                Call::Render { view, params } => instance
                    .call_render(&mut store, &wit_ctx, view, &params)
                    .await?
                    .map(Some),
                Call::Action { name, payload } => instance
                    .call_action(&mut store, &wit_ctx, name, &payload)
                    .await?
                    .map(Some),
                Call::HandleEvent { event } => instance
                    .call_handle_event(&mut store, &wit_ctx, &event)
                    .await?
                    .map(|()| None),
                Call::Intake { text } => instance
                    .call_intake(&mut store, &wit_ctx, text)
                    .await?
                    .map(Some),
                Call::Summary | Call::PeerSummary => {
                    instance.call_summary(&mut store, &wit_ctx).await?.map(Some)
                }
                Call::Report { period } => instance
                    .call_report(&mut store, &wit_ctx, period)
                    .await?
                    .map(Some),
                Call::Migrate { from } => instance
                    .call_migrate(&mut store, &wit_ctx, &from)
                    .await?
                    .map(|()| None),
            };
            wasmtime::Result::Ok(out)
        };
        // The epoch deadline stops guest code; this outer limit also covers
        // time spent waiting in host functions.
        let outer = inner.timeout + Duration::from_secs(1);
        let result = match tokio::time::timeout(outer, run).await {
            Err(_) => return Err(CallError::Timeout),
            Ok(Err(e)) => return Err(trap(&e)),
            Ok(Ok(result)) => result,
        };
        result.map_err(|e| {
            let (kind, message) = match e {
                WitError::Invalid(m) => (PluginErrorKind::Invalid, m),
                WitError::Denied(m) => (PluginErrorKind::Denied, m),
                WitError::Unavailable(m) => (PluginErrorKind::Unavailable, m),
                WitError::Failed(m) => (PluginErrorKind::Failed, m),
            };
            CallError::Plugin {
                kind,
                message: truncate(message, 300),
            }
        })
    }
}

fn wit_ctx(ctx: &CallContext) -> WitCtx {
    let (viewer, role, mode) = match &ctx.viewer {
        Viewer::Member { id, role, mode } => (id.to_string(), role_str(*role), mode_str(*mode)),
        Viewer::System => ("system".to_owned(), "system", "standard"),
        Viewer::Display { .. } => ("display".to_owned(), "child", "hub"),
    };
    WitCtx {
        viewer,
        subject: ctx.subject.to_string(),
        role: role.to_owned(),
        mode: mode.to_owned(),
        now: ctx.now.to_rfc3339(),
        timezone: ctx.timezone.clone(),
    }
}

fn role_str(role: Role) -> &'static str {
    match role {
        Role::Admin => "admin",
        Role::Adult => "adult",
        Role::Child => "child",
    }
}

fn mode_str(mode: Mode) -> &'static str {
    match mode {
        Mode::Standard => "standard",
        Mode::Kid => "kid",
        Mode::Senior => "senior",
        Mode::Hub => "hub",
    }
}

fn object_json(value: &Value, what: &str) -> Result<String, CallError> {
    if !value.is_object() {
        return Err(CallError::Host(format!("{what} must be a JSON object")));
    }
    Ok(value.to_string())
}

fn checked(out: Option<String>, schema: Schema) -> Result<Value, CallError> {
    let text = out.unwrap_or_default();
    if text.len() > MAX_OUTPUT_BYTES {
        return Err(CallError::BadOutput("result is larger than 1 MiB".into()));
    }
    let value: Value =
        serde_json::from_str(&text).map_err(|_| CallError::BadOutput("not JSON".into()))?;
    validate(schema, &value).map_err(|e| CallError::BadOutput(truncate(e.to_string(), 1000)))?;
    Ok(value)
}

fn trap(e: &wasmtime::Error) -> CallError {
    if e.downcast_ref::<Trap>() == Some(&Trap::Interrupt) {
        return CallError::Timeout;
    }
    CallError::Trap(truncate(format!("{e:#}"), 500))
}

fn truncate(mut s: String, max: usize) -> String {
    if s.len() > max {
        let cut = (0..=max)
            .rev()
            .find(|&i| s.is_char_boundary(i))
            .unwrap_or(0);
        s.truncate(cut);
        s.push('…');
    }
    s
}

fn hex(bytes: &[u8]) -> String {
    use std::fmt::Write;
    bytes.iter().fold(String::new(), |mut s, b| {
        let _ = write!(s, "{b:02x}");
        s
    })
}
