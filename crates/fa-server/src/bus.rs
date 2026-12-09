//! The event bus in the server: the glue between `fa-bus` and the plugin
//! host (WP-2.4).
//!
//! `fa-bus` knows nothing of the host. Here the registry supplies the live
//! manifests ([`HostDirectory`]) and `handle_event` calls ([`HostDeliver`]),
//! and consent is decided ([`ConsentFilter`], [`EnabledSubjects`]; CLAUDE.md
//! rule 4). An event reaches a live plugin only when the plugin is on for the
//! event's owner (WP-2.2, `enablement::is_on`) and, for a delivery that
//! crosses members, the member it runs for has Full consent for the owner's
//! data (WP-2.3, `consent::delivery_allowed`); schedules fire only for the
//! subjects it is on for.

use std::sync::Arc;

use fa_bus::{
    Admission, BoxFuture, Bus, Config, Deliver, DeliveryError, DeliveryFilter, PluginDirectory,
    ScheduleSubjects, Wiring,
};
use fa_contract::Manifest;
use fa_core::{Event, PluginId, Subject, Timestamp};
use fa_host::{CallContext, CallError, PluginErrorKind, Registry};
use fa_store::Store;

use crate::clock::Clock;
use crate::consent::delivery_subjects;
use crate::enablement::is_on;

/// Live manifests from the plugin registry.
#[derive(Clone)]
pub struct HostDirectory {
    registry: Registry,
}

impl PluginDirectory for HostDirectory {
    fn live(&self) -> BoxFuture<'_, Vec<Manifest>> {
        Box::pin(async move {
            let mut out = Vec::new();
            for id in self.registry.live_ids() {
                if let Some(active) = self.registry.active(&id).await {
                    out.push(active.manifest().clone());
                }
            }
            out
        })
    }
}

/// Delivers by calling the live version's `handle_event` as the system, with
/// the event's owner as subject, or, for a household-owned event and a
/// member-scope plugin, once for each of the household's adults who has it
/// on ([`delivery_subjects`]). A failure for one adult retries the whole
/// delivery: at-least-once, as for every event.
#[derive(Clone)]
pub struct HostDeliver {
    store: Store,
    registry: Registry,
    timezone: chrono_tz::Tz,
    /// Adds the text to `decide.result` payloads just before the plugin sees
    /// them (see [`crate::decide`]).
    gateway: Option<fa_gateway::Gateway>,
}

impl Deliver for HostDeliver {
    fn deliver<'a>(
        &'a self,
        plugin: &'a PluginId,
        event: &'a Event,
        now: Timestamp,
    ) -> BoxFuture<'a, Result<(), DeliveryError>> {
        Box::pin(async move {
            let Some(active) = self.registry.active(plugin).await else {
                return Err(DeliveryError::retry("plugin has no live version"));
            };
            let subjects = delivery_subjects(&self.store, active.manifest(), event.owner())
                .await
                .map_err(|e| DeliveryError::retry(format!("could not list subjects: {e}")))?;
            let full;
            let event = match &self.gateway {
                Some(gateway) if event.topic().as_str() == crate::decide::RESULT_TOPIC => {
                    full = crate::decide::with_text(gateway, event).await?;
                    &full
                }
                _ => event,
            };
            for subject in subjects {
                let ctx = CallContext::system(subject, now, self.timezone.name());
                self.registry
                    .runtime()
                    .handle_event(&active, &ctx, event)
                    .await
                    .map_err(delivery_error)?;
            }
            Ok(())
        })
    }
}

/// A plugin that says the event is invalid or denied will say so again;
/// everything else (time-out, trap, plugin failure) may pass on a retry.
fn delivery_error(e: CallError) -> DeliveryError {
    let message = e.to_string();
    match e {
        CallError::Plugin {
            kind: PluginErrorKind::Invalid | PluginErrorKind::Denied,
            ..
        } => DeliveryError::permanent(message),
        _ => DeliveryError::retry(message),
    }
}

/// The delivery filter (ARCHITECTURE section 6): the subscriber must be on
/// for the event's owner, and a cross-member delivery needs Full consent
/// (`consent::delivery_allowed`). [`HostDeliver`] runs the subscriber with
/// the event's owner as its subject (DECISIONS 137), so today no delivery
/// crosses members and the second check never refuses (DECISIONS 203).
#[derive(Clone)]
pub struct ConsentFilter {
    store: Store,
}

impl DeliveryFilter for ConsentFilter {
    fn admit<'a>(&'a self, subscriber: &'a Manifest, event: &'a Event) -> BoxFuture<'a, Admission> {
        Box::pin(async move {
            // The subjects `HostDeliver` runs the subscriber for.
            match delivery_subjects(&self.store, subscriber, event.owner()).await {
                Ok(subjects) if !subjects.is_empty() => Admission::Allow,
                Ok(_) => Admission::Refuse(
                    "plugin is not on for the event's owner, or consent does not allow it".into(),
                ),
                // Cannot tell: refuse, do not guess.
                Err(_) => Admission::Refuse("could not check enablement or consent".into()),
            }
        })
    }
}

/// Schedule subjects: every subject the plugin is on for.
#[derive(Clone)]
pub struct EnabledSubjects {
    store: Store,
}

impl ScheduleSubjects for EnabledSubjects {
    fn subjects<'a>(&'a self, plugin: &'a Manifest) -> BoxFuture<'a, Vec<Subject>> {
        Box::pin(async move {
            let all = match self.store.enablement().subjects_of(&plugin.id).await {
                Ok(all) => all,
                Err(e) => {
                    tracing::error!(error = %e, "could not list subjects for a schedule");
                    return Vec::new();
                }
            };
            let mut out = Vec::new();
            for s in all {
                if matches!(is_on(&self.store, plugin, &s).await, Ok(true)) {
                    out.push(s);
                }
            }
            out
        })
    }
}

/// Wraps the consent filter: a suspended subscriber (WP-2.8) gets nothing,
/// and its deliveries are held, not refused or dead-lettered, so they go out
/// after an admin resumes it (DECISIONS 186). Consent is still decided by the
/// wrapped filter; this only adds the hold.
pub struct HoldWhileSuspended<F> {
    inner: F,
    registry: Registry,
}

impl<F: DeliveryFilter> DeliveryFilter for HoldWhileSuspended<F> {
    fn admit<'a>(&'a self, subscriber: &'a Manifest, event: &'a Event) -> BoxFuture<'a, Admission> {
        Box::pin(async move {
            if self.registry.runtime().is_suspended(&subscriber.id) {
                return Admission::Hold("plugin is suspended".into());
            }
            self.inner.admit(subscriber, event).await
        })
    }
}

/// Wraps the schedule subjects: a suspended plugin's schedules fire for
/// nobody (the slot passes; nothing piles up for after the resume).
pub struct NoneWhileSuspended<S> {
    inner: S,
    registry: Registry,
}

impl<S: ScheduleSubjects> ScheduleSubjects for NoneWhileSuspended<S> {
    fn subjects<'a>(&'a self, plugin: &'a Manifest) -> BoxFuture<'a, Vec<Subject>> {
        Box::pin(async move {
            if self.registry.runtime().is_suspended(&plugin.id) {
                return Vec::new();
            }
            self.inner.subjects(plugin).await
        })
    }
}

/// Builds the bus over the plugin host. The caller attaches it to the
/// plugins (`Plugins::attach_bus`) and starts it (`Bus::spawn`).
#[must_use]
pub fn build(store: Store, registry: Registry, timezone: chrono_tz::Tz, clock: Clock) -> Bus {
    build_with_gateway(store, registry, timezone, clock, None)
}

/// As [`build`], with the decision gateway whose results `HostDeliver` adds
/// to `decide.result` events (WP-4.1).
#[must_use]
pub fn build_with_gateway(
    store: Store,
    registry: Registry,
    timezone: chrono_tz::Tz,
    clock: Clock,
    gateway: Option<fa_gateway::Gateway>,
) -> Bus {
    let wiring = Wiring {
        directory: Arc::new(HostDirectory {
            registry: registry.clone(),
        }),
        deliver: Arc::new(HostDeliver {
            store: store.clone(),
            registry: registry.clone(),
            timezone,
            gateway,
        }),
        filter: Arc::new(HoldWhileSuspended {
            inner: ConsentFilter {
                store: store.clone(),
            },
            registry: registry.clone(),
        }),
        subjects: Arc::new(NoneWhileSuspended {
            inner: EnabledSubjects {
                store: store.clone(),
            },
            registry: registry.clone(),
        }),
    };
    Bus::new(store, Config::new(timezone), clock, wiring)
}

#[cfg(test)]
mod tests {
    use fa_core::{DataClass, EventId, MemberId, Mode, Role, Topic};
    use fa_store::{MasterKey, NewMember};
    use serde_json::json;

    use super::*;

    fn manifest(audience: &str, scope: &str) -> Manifest {
        Manifest::from_toml(&format!(
            r#"
id = "notes"
contract = "0.1"
name = "Notes"
version = "1.0.0"
family = "growth"
archetypes = ["tracker"]
audience = "{audience}"
scope = "{scope}"
description = "Notes."

[permissions]
services = ["store"]
data_class_max = "personal"

[[views]]
id = "home"
title = "Notes"
"#
        ))
        .unwrap()
    }

    fn event(owner: &str) -> Event {
        Event::new(
            EventId::parse("evt_1").unwrap(),
            Topic::parse("note.added").unwrap(),
            Subject::parse(owner).unwrap(),
            PluginId::parse("notes").unwrap(),
            DataClass::Personal,
            chrono::DateTime::parse_from_rfc3339("2027-01-01T00:00:00Z").unwrap(),
            json!({}),
        )
        .unwrap()
    }

    async fn store_with(adult: &str, child: &str) -> Store {
        let store = Store::open_in_memory(&MasterKey::from_bytes([9; 32]))
            .await
            .unwrap();
        let now = chrono::DateTime::parse_from_rfc3339("2027-01-01T00:00:00Z").unwrap();
        for (id, role, mode) in [
            (adult, Role::Adult, Mode::Standard),
            (child, Role::Child, Mode::Kid),
        ] {
            store
                .members()
                .insert(
                    NewMember {
                        id: MemberId::parse(id).unwrap(),
                        name: id.to_owned(),
                        role,
                        mode,
                        birth_year: None,
                        email: None,
                    },
                    now,
                )
                .await
                .unwrap();
        }
        store
    }

    async fn turn_on(store: &Store, plugin: &str, subjects: &[&str]) {
        let by = MemberId::parse("m_adult").unwrap();
        let now = chrono::DateTime::parse_from_rfc3339("2027-01-01T00:00:00Z").unwrap();
        let id = PluginId::parse(plugin).unwrap();
        store
            .enablement()
            .make_available(&id, &by, now)
            .await
            .unwrap();
        for s in subjects {
            store
                .enablement()
                .enable(&id, &Subject::parse(*s).unwrap(), &by, now)
                .await
                .unwrap();
        }
    }

    #[tokio::test]
    async fn filter_needs_the_plugin_on_for_the_owner() {
        let store = store_with("m_adult", "m_child").await;
        let filter = ConsentFilter {
            store: store.clone(),
        };
        let allowed = |m: &Manifest, owner: &str| {
            let (m, e) = (m.clone(), event(owner));
            let filter = filter.clone();
            async move { filter.admit(&m, &e).await == Admission::Allow }
        };
        let everyone = manifest("everyone", "member");
        let adults = manifest("adults", "member");
        let household = manifest("everyone", "household");
        // Nothing is on at install.
        assert!(!allowed(&everyone, "m_adult").await);
        turn_on(&store, "notes", &["m_adult", "m_child"]).await;
        assert!(allowed(&everyone, "m_adult").await);
        assert!(allowed(&everyone, "m_child").await);
        // The audience still holds even with a stored switch.
        assert!(allowed(&adults, "m_adult").await);
        assert!(!allowed(&adults, "m_child").await);
        // Not a member, a household owner, or a household-scoped plugin.
        assert!(!allowed(&everyone, "m_nobody").await);
        assert!(!allowed(&everyone, "h_home").await);
        assert!(!allowed(&household, "m_adult").await);
        // Off for one member: only that member stops.
        store
            .enablement()
            .disable(
                &PluginId::parse("notes").unwrap(),
                &Subject::parse("m_child").unwrap(),
            )
            .await
            .unwrap();
        assert!(allowed(&everyone, "m_adult").await);
        assert!(!allowed(&everyone, "m_child").await);
    }

    #[tokio::test]
    async fn schedule_subjects_are_the_subjects_it_is_on_for() {
        let store = store_with("m_adult", "m_child").await;
        let subjects = EnabledSubjects {
            store: store.clone(),
        };
        let everyone = manifest("everyone", "member");
        assert!(subjects.subjects(&everyone).await.is_empty());
        turn_on(&store, "notes", &["m_adult", "m_child"]).await;
        assert_eq!(subjects.subjects(&everyone).await.len(), 2);
        // An adults-only manifest never fires for the child.
        let got = subjects.subjects(&manifest("adults", "member")).await;
        assert_eq!(got, vec![Subject::parse("m_adult").unwrap()]);
    }
}
