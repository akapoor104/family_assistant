//! What one plugin call's store holds.
//!
//! Every call gets a fresh store and instance (ARCHITECTURE section 3), so
//! nothing survives between calls inside the plugin.

use std::sync::Arc;
use std::time::Duration;

use fa_contract::Manifest;
use fa_core::Timestamp;
use fa_store::{RecordScope, Store};
use wasmtime::component::ResourceTable;
use wasmtime::{StoreLimits, StoreLimitsBuilder};
use wasmtime_wasi::{HostMonotonicClock, HostWallClock, WasiCtx, WasiCtxView, WasiView};

use crate::Observer;

/// Services and facts a call's host functions need.
pub(crate) struct CallEnv {
    pub store: Store,
    pub observer: Arc<dyn Observer>,
    pub manifest: Arc<Manifest>,
    pub scope: RecordScope,
    pub now: Timestamp,
    /// The signed-in member the call is for (`None` for the system).
    pub actor: Option<fa_core::MemberId>,
    pub log_lines_left: u32,
    /// Who the call is for, as the server decided it (for `peer`).
    pub viewer: crate::Viewer,
    /// `ctx.timezone` (for `peer`).
    pub timezone: String,
    /// This call is a summary for another plugin's `peer.summary`.
    pub in_peer: bool,
    /// The plugin version's decision tables (`decide.rules`).
    pub tables: Arc<crate::tables::TableSet>,
}

pub(crate) struct State {
    wasi: WasiCtx,
    table: ResourceTable,
    pub limits: StoreLimits,
    pub env: CallEnv,
}

impl State {
    pub fn new(env: CallEnv, memory_bytes: usize) -> Self {
        Self {
            wasi: sandbox(env.now),
            table: ResourceTable::new(),
            limits: StoreLimitsBuilder::new()
                .memory_size(memory_bytes)
                .instances(64)
                .tables(64)
                .memories(16)
                .trap_on_grow_failure(true)
                .build(),
            env,
        }
    }
}

impl WasiView for State {
    fn ctx(&mut self) -> WasiCtxView<'_> {
        WasiCtxView {
            ctx: &mut self.wasi,
            table: &mut self.table,
        }
    }
}

/// The WASI environment a Rust plugin's standard library links against,
/// with nothing in it: no files, no environment variables or arguments, no
/// network, output discarded, and a clock frozen at the call's `now` so the
/// plugin's only time is `ctx.now` (CLAUDE.md rule 3).
fn sandbox(now: Timestamp) -> WasiCtx {
    let since_epoch = Duration::from_millis(u64::try_from(now.timestamp_millis()).unwrap_or(0));
    WasiCtx::builder()
        .allow_tcp(false)
        .allow_udp(false)
        .allow_ip_name_lookup(false)
        .socket_addr_check(|_, _| Box::pin(async { false }))
        .wall_clock(FrozenWall(since_epoch))
        .monotonic_clock(FrozenMonotonic)
        .build()
}

struct FrozenWall(Duration);

impl HostWallClock for FrozenWall {
    fn resolution(&self) -> Duration {
        Duration::from_secs(1)
    }
    fn now(&self) -> Duration {
        self.0
    }
}

struct FrozenMonotonic;

impl HostMonotonicClock for FrozenMonotonic {
    fn resolution(&self) -> u64 {
        1_000_000_000
    }
    fn now(&self) -> u64 {
        0
    }
}
