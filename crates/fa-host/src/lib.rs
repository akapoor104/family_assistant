//! WebAssembly runtime, plugin registry, hot-swap and host services.
//!
//! WP-1.3 provides the runtime ([`Runtime`]): it loads a plugin folder
//! (`manifest.toml` and `plugin.wasm`, a `wasm32-wasip2` component built
//! against `wit/family-assistant.wit`), checks the manifest, and calls the
//! plugin's exports with:
//!
//! - a fresh instance per call, so plugins keep no state in memory;
//! - a time limit (2 s, or 10 s for plugins that may use `classify` or `web`)
//!   enforced by epoch interruption, and a 64 MiB memory cap;
//! - an empty WASI environment: no files, environment, arguments or network,
//!   output discarded, and a clock frozen at `ctx.now`;
//! - host services that first check the manifest's permissions: `store`
//!   (records scoped to the plugin and `ctx.subject`), `log` (sanitised,
//!   capped) and `bus` (topic and data class checked) work now; the others
//!   answer `unavailable` until their packages land;
//! - every result validated against its schema before it is returned.
//!
//! Consent is not decided here: the server decides who the viewer and
//! subject are and whether private records are visible (CLAUDE.md rule 4).

mod bindings;
mod call;
mod ids;
mod registry;
mod runtime;
pub mod scenario;
mod services;
mod state;
mod tables;

pub use call::{CallContext, CallError, PluginErrorKind, Viewer};
pub use registry::{
    Active, Clock, InstallOutcome, PluginStatus, Registry, RegistryError, RollbackPreview,
    VersionStatus,
};
pub use runtime::{
    Limits, LoadError, LoadedPlugin, MAX_WASM_BYTES, NoObserver, NoticeError, NoticeSeverity,
    Observer, PeerError, PeerRequest, PluginNotice, Runtime,
};
