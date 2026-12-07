//! The event bus in the server: the glue between `fa-bus` and the plugin
//! host (WP-2.4).
//!
//! `fa-bus` knows nothing of the host. Here the registry supplies the live
//! manifests ([`HostDirectory`]) and `handle_event` calls ([`HostDeliver`]),
//! and consent is decided ([`StrictFilter`], [`MemberSubjects`]; CLAUDE.md
//! rule 4). Until enablement (WP-2.2) and consent (WP-2.3) exist the rule is
//! the strictest one, the same as for the plugin routes (DECISIONS 101): an
//! event reaches a live plugin only when its owner is a member the plugin's
//! `audience` admits and the plugin is not household-scoped. A plugin always
//! runs with the event's owner as its subject, so an event never gives one
//! member's data to another member's plugin data. WP-2.2 and WP-2.3 replace
//! these two types and keep the rest.

use std::sync::Arc;

use fa_bus::{
    Admission, BoxFuture, Bus, Config, Deliver, DeliveryError, DeliveryFilter, PluginDirectory,
    ScheduleSubjects, Wiring,
};
use fa_contract::{Manifest, Scope};
use fa_core::{Event, PluginId, Subject, Timestamp};
use fa_host::{CallContext, CallError, PluginErrorKind, Registry};
use fa_store::Store;

use crate::clock::Clock;
use crate::plugin_api::audience_allows;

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
/// the event's owner as subject.
#[derive(Clone)]
pub struct HostDeliver {
    registry: Registry,
    timezone: chrono_tz::Tz,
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
            let ctx = CallContext::system(event.owner().clone(), now, self.timezone.name());
            self.registry
                .runtime()
                .handle_event(&active, &ctx, event)
                .await
                .map_err(delivery_error)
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

/// The consent filter until WP-2.2 and WP-2.3: see the module comment.
#[derive(Clone)]
pub struct StrictFilter {
    store: Store,
}

impl DeliveryFilter for StrictFilter {
    fn admit<'a>(&'a self, subscriber: &'a Manifest, event: &'a Event) -> BoxFuture<'a, Admission> {
        Box::pin(async move {
            let Subject::Member(owner) = event.owner() else {
                return Admission::Refuse("household events wait for enablement".into());
            };
            if subscriber.scope == Scope::Household {
                return Admission::Refuse("household-scoped plugins wait for households".into());
            }
            match self.store.members().get(owner).await {
                Ok(Some(member)) if audience_allows(subscriber, &member) => Admission::Allow,
                Ok(Some(_)) => {
                    Admission::Refuse("plugin's audience does not admit the owner".into())
                }
                Ok(None) => Admission::Refuse("owner is not a member".into()),
                // Cannot tell: refuse, do not guess.
                Err(_) => Admission::Refuse("could not look up the owner".into()),
            }
        })
    }
}

/// Schedule subjects until WP-2.2: every member the plugin's audience admits.
#[derive(Clone)]
pub struct MemberSubjects {
    store: Store,
}

impl ScheduleSubjects for MemberSubjects {
    fn subjects<'a>(&'a self, plugin: &'a Manifest) -> BoxFuture<'a, Vec<Subject>> {
        Box::pin(async move {
            if plugin.scope == Scope::Household {
                return Vec::new();
            }
            match self.store.members().list().await {
                Ok(members) => members
                    .into_iter()
                    .filter(|m| audience_allows(plugin, m))
                    .map(|m| Subject::Member(m.id))
                    .collect(),
                Err(e) => {
                    tracing::error!(error = %e, "could not list members for a schedule");
                    Vec::new()
                }
            }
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
    let wiring = Wiring {
        directory: Arc::new(HostDirectory {
            registry: registry.clone(),
        }),
        deliver: Arc::new(HostDeliver {
            registry: registry.clone(),
            timezone,
        }),
        filter: Arc::new(HoldWhileSuspended {
            inner: StrictFilter {
                store: store.clone(),
            },
            registry: registry.clone(),
        }),
        subjects: Arc::new(NoneWhileSuspended {
            inner: MemberSubjects {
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

    #[tokio::test]
    async fn strict_filter_follows_the_audience_and_never_widens_scope() {
        let store = store_with("m_adult", "m_child").await;
        let filter = StrictFilter { store };
        let allowed = |m: &Manifest, owner: &str| {
            let (m, e) = (m.clone(), event(owner));
            let filter = filter.clone();
            async move { filter.admit(&m, &e).await == Admission::Allow }
        };
        let everyone = manifest("everyone", "member");
        let adults = manifest("adults", "member");
        assert!(allowed(&everyone, "m_adult").await);
        assert!(allowed(&everyone, "m_child").await);
        assert!(allowed(&adults, "m_adult").await);
        assert!(!allowed(&adults, "m_child").await);
        // Not a member, a household owner, or a household-scoped plugin.
        assert!(!allowed(&everyone, "m_nobody").await);
        assert!(!allowed(&everyone, "h_home").await);
        assert!(!allowed(&manifest("everyone", "household"), "m_adult").await);
    }

    #[tokio::test]
    async fn schedule_subjects_are_the_members_the_audience_admits() {
        let store = store_with("m_adult", "m_child").await;
        let subjects = MemberSubjects { store };
        let got = subjects.subjects(&manifest("everyone", "member")).await;
        assert_eq!(got.len(), 2);
        let got = subjects.subjects(&manifest("adults", "member")).await;
        assert_eq!(got, vec![Subject::parse("m_adult").unwrap()]);
        assert!(
            subjects
                .subjects(&manifest("everyone", "household"))
                .await
                .is_empty()
        );
    }
}
