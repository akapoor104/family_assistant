//! Failure handling (WP-2.8): the failure window, plugin suspension, and the
//! seam to tell the admins.
//!
//! The host reports every failed call that counts against a plugin
//! ([`fa_host::CallError::counts_as_failure`]) to [`Health`]. Five in ten
//! minutes suspend the plugin for the whole family (DECISIONS 185, 186):
//!
//! - its calls are refused before any code runs (`CallError::Suspended`);
//! - bus deliveries to it are held, not dead-lettered, and its schedules do
//!   not fire;
//! - the state is stored (`plugin_suspensions`), so it survives a restart;
//! - a core event `core.plugin.suspended` goes on the bus for each admin and
//!   [`AdminAlerts`] is called, which is where the notification package
//!   (WP-2.6) plugs in;
//! - open screens are told through the live stream.
//!
//! Failed bus deliveries are `handle_event` calls and arrive here through the
//! same path, so they are counted once.

use std::collections::HashSet;
use std::sync::{Arc, OnceLock, RwLock};
use std::time::Duration;

use fa_bus::{BoxFuture, Bus};
use fa_core::{DataClass, PluginId, Role, Subject, Timestamp};
use fa_host::CallError;
use fa_store::Store;
use serde_json::json;
use tokio::sync::broadcast;

use crate::clock::Clock;
use crate::plugins::LiveEvent;

/// The failure window.
pub const WINDOW: Duration = Duration::from_secs(10 * 60);

/// Failures within [`WINDOW`] that suspend a plugin.
pub const THRESHOLD: u32 = 5;

/// Topic of the core event published when a plugin is suspended.
pub const SUSPENDED_TOPIC: &str = "core.plugin.suspended";

/// Longest error text kept.
const MAX_ERROR: usize = 300;

/// What the admins are told when a plugin is suspended. It carries no member
/// data and no error text: the title and body are generic (CLAUDE.md rule 6),
/// and details are on the System screen.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SuspensionAlert {
    /// The plugin that was paused.
    pub plugin: String,
    /// Failures in the window.
    pub failures: u32,
    /// When it was paused.
    pub at: Timestamp,
}

/// The "action needed" seam (WP-2.8 to WP-2.6). The integrator provides an
/// implementation over `fa-notify` (one notification of the "action needed"
/// kind to every admin, deep link `/settings/system`) and attaches it with
/// `Plugins::set_admin_alerts`. Until then [`LogAlerts`] only logs.
pub trait AdminAlerts: Send + Sync {
    /// A plugin was suspended and needs an admin to resume or roll it back.
    /// Called once per suspension. Must not fail the caller: log and return.
    fn plugin_suspended<'a>(&'a self, alert: &'a SuspensionAlert) -> BoxFuture<'a, ()>;
}

/// The default [`AdminAlerts`]: a log line.
#[derive(Debug, Default, Clone, Copy)]
pub struct LogAlerts;

impl AdminAlerts for LogAlerts {
    fn plugin_suspended<'a>(&'a self, alert: &'a SuspensionAlert) -> BoxFuture<'a, ()> {
        Box::pin(async move {
            tracing::warn!(
                plugin = alert.plugin,
                failures = alert.failures,
                "plugin suspended; an admin must resume or roll it back"
            );
        })
    }
}

/// [`AdminAlerts`] through the notifier (WP-2.6): one "action needed" inbox
/// item for every admin, sent on by their channel preferences. The text names
/// the plugin and the count only, never error text or member data (rule 6).
#[derive(Clone)]
pub struct NotifyAlerts(pub fa_notify::Notifier);

impl AdminAlerts for NotifyAlerts {
    fn plugin_suspended<'a>(&'a self, alert: &'a SuspensionAlert) -> BoxFuture<'a, ()> {
        Box::pin(async move {
            let body = format!(
                "The plugin {} failed {} times in a short time and was paused for everyone. \
                 Resume it or roll it back on the System screen.",
                alert.plugin, alert.failures
            );
            if let Err(e) =
                fa_notify::AdminAlerts::action_needed(&self.0, "A plugin was paused", &body).await
            {
                tracing::warn!(plugin = alert.plugin, error = %e, "could not notify admins");
            }
            LogAlerts.plugin_suspended(alert).await;
        })
    }
}

/// Failure window and suspension state. Cheap to clone.
#[derive(Clone)]
pub struct Health {
    inner: Arc<Inner>,
}

struct Inner {
    store: Store,
    clock: Clock,
    /// Plugins suspended now; a copy of the table for the sync check made
    /// before every call.
    suspended: RwLock<HashSet<String>>,
    bus: Arc<OnceLock<Bus>>,
    alerts: OnceLock<Arc<dyn AdminAlerts>>,
    live: broadcast::Sender<LiveEvent>,
}

impl std::fmt::Debug for Health {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Health").finish_non_exhaustive()
    }
}

impl Health {
    pub(crate) fn new(
        store: Store,
        clock: Clock,
        bus: Arc<OnceLock<Bus>>,
        live: broadcast::Sender<LiveEvent>,
    ) -> Self {
        Self {
            inner: Arc::new(Inner {
                store,
                clock,
                suspended: RwLock::new(HashSet::new()),
                bus,
                alerts: OnceLock::new(),
                live,
            }),
        }
    }

    /// Loads the stored suspensions. Call once at start, before calls are made.
    pub async fn load(&self) -> Result<(), fa_store::StoreError> {
        let rows = self.inner.store.health().suspended().await?;
        let mut set = self
            .inner
            .suspended
            .write()
            .unwrap_or_else(|e| e.into_inner());
        set.clear();
        set.extend(rows.into_iter().map(|r| r.plugin));
        Ok(())
    }

    /// Plugs in the admin notification. Only the first call has an effect.
    pub fn set_admin_alerts(&self, alerts: Arc<dyn AdminAlerts>) {
        let _ = self.inner.alerts.set(alerts);
    }

    /// Whether the plugin is paused.
    #[must_use]
    pub fn is_suspended(&self, plugin: &PluginId) -> bool {
        self.inner
            .suspended
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .contains(plugin.as_str())
    }

    /// Counts a failure and suspends the plugin if it is the
    /// [`THRESHOLD`]th within [`WINDOW`].
    pub async fn record_failure(&self, plugin: &PluginId, error: &CallError) {
        let now = (self.inner.clock)();
        let window = chrono::Duration::from_std(WINDOW).unwrap_or(chrono::Duration::minutes(10));
        let text = clean(&error.to_string());
        let kind = kind_of(error);
        let health = self.inner.store.health();
        let n = match health
            .record_failure(plugin, now, kind, &text, now - window)
            .await
        {
            Ok(n) => n,
            Err(e) => {
                tracing::error!(error = %e, "could not record a plugin failure");
                return;
            }
        };
        tracing::warn!(plugin = %plugin, kind, failures = n, "plugin call failed");
        if n < THRESHOLD || self.is_suspended(plugin) {
            return;
        }
        match health.suspend(plugin, now, n, &text).await {
            Ok(true) => {}
            Ok(false) => return,
            Err(e) => {
                tracing::error!(error = %e, "could not suspend a plugin");
                return;
            }
        }
        self.inner
            .suspended
            .write()
            .unwrap_or_else(|e| e.into_inner())
            .insert(plugin.to_string());
        self.announce(plugin, "suspended");
        self.tell_admins(plugin, n, now).await;
    }

    /// Lifts a suspension and clears the failure window. Returns whether the
    /// plugin was suspended.
    pub async fn resume(&self, plugin: &PluginId) -> Result<bool, fa_store::StoreError> {
        let was = self.inner.store.health().resume(plugin).await?;
        self.inner
            .suspended
            .write()
            .unwrap_or_else(|e| e.into_inner())
            .remove(plugin.as_str());
        if was {
            tracing::info!(plugin = %plugin, "plugin resumed");
            self.announce(plugin, "resumed");
            if let Some(bus) = self.inner.bus.get() {
                bus.wake();
            }
        }
        Ok(was)
    }

    fn announce(&self, plugin: &PluginId, state: &'static str) {
        let _ = self.inner.live.send(LiveEvent::PluginState {
            plugin: plugin.to_string(),
            state,
        });
    }

    async fn tell_admins(&self, plugin: &PluginId, failures: u32, at: Timestamp) {
        if let Some(bus) = self.inner.bus.get() {
            match self.inner.store.members().list().await {
                Ok(members) => {
                    for admin in members.iter().filter(|m| m.role == Role::Admin) {
                        let published = bus
                            .publish_core(
                                SUSPENDED_TOPIC,
                                Subject::Member(admin.id.clone()),
                                DataClass::Public,
                                json!({
                                    "plugin": plugin,
                                    "failures": failures,
                                    "window_minutes": WINDOW.as_secs() / 60,
                                }),
                            )
                            .await;
                        if let Err(e) = published {
                            tracing::error!(error = %e, "could not publish the suspension event");
                        }
                    }
                }
                Err(e) => tracing::error!(error = %e, "could not list admins"),
            }
        }
        let alert = SuspensionAlert {
            plugin: plugin.to_string(),
            failures,
            at,
        };
        match self.inner.alerts.get() {
            Some(alerts) => alerts.plugin_suspended(&alert).await,
            None => LogAlerts.plugin_suspended(&alert).await,
        }
    }
}

fn kind_of(error: &CallError) -> &'static str {
    match error {
        CallError::Timeout => "timeout",
        CallError::Trap(_) => "trap",
        CallError::BadOutput(_) => "bad_output",
        CallError::Plugin { .. } => "failed",
        _ => "other",
    }
}

/// Control characters become spaces and the text is cut (DECISIONS 143).
fn clean(text: &str) -> String {
    let mut out: String = text
        .chars()
        .map(|c| if c.is_control() { ' ' } else { c })
        .take(MAX_ERROR)
        .collect();
    if text.chars().count() > MAX_ERROR {
        out.push('…');
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn error_text_is_cleaned_and_cut() {
        assert_eq!(clean("a\nb\u{7}c"), "a b c");
        let long = "x".repeat(400);
        assert_eq!(clean(&long).chars().count(), MAX_ERROR + 1);
    }

    #[test]
    fn only_real_failures_count() {
        use fa_host::PluginErrorKind::*;
        let plugin = |kind| CallError::Plugin {
            kind,
            message: String::new(),
        };
        assert!(CallError::Timeout.counts_as_failure());
        assert!(CallError::Trap("x".into()).counts_as_failure());
        assert!(CallError::BadOutput("x".into()).counts_as_failure());
        assert!(plugin(Failed).counts_as_failure());
        assert!(!plugin(Invalid).counts_as_failure());
        assert!(!plugin(Denied).counts_as_failure());
        assert!(!plugin(Unavailable).counts_as_failure());
        assert!(!CallError::Undeclared("v".into()).counts_as_failure());
        assert!(!CallError::Host("x".into()).counts_as_failure());
        assert!(!CallError::Suspended.counts_as_failure());
    }
}
