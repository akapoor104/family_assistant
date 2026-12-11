//! Missed check-ins (DECISIONS 556, PLUGIN_CATALOG section 4:
//! `health.checkin.missed` "notifies per consent").
//!
//! A plugin publishes the topic, with no payload, only when the member chose
//! to have others told after some days without a check-in. The core tells
//! everyone else who sees that member's plugin at Summary or more, the same
//! decision the family feed makes for a milestone (`consent::level`, rule
//! 4). The notification names the member and nothing about the habit; for a
//! health or money plugin it is `sensitive`, so outside the server it goes
//! only under a generic title (rule 6).

use std::collections::HashMap;

use fa_core::{ConsentLevel, DataClass, MemberId, PluginId, Subject};
use fa_notify::{Notification, Severity};
use fa_store::StoreError;

use crate::consent::{self, PluginKind};
use crate::{ApiError, AppState};

/// The topic.
pub const TOPIC: &str = "health.checkin.missed";

/// Events looked at per round.
const BATCH: u32 = 100;

/// An event older than this is marked as seen without telling anyone: after
/// a long outage, old news is no news.
const STALE: chrono::Duration = chrono::Duration::days(2);

/// Tells people about every missed check-in not yet seen. Safe to call as
/// often as wanted: each event is acted on once (a failure part way through
/// may tell someone twice on the next round, never nobody). Without the
/// plugin host or the notifier nothing is done and the events wait.
pub async fn announce_missed(state: &AppState) -> Result<u32, ApiError> {
    let (Some(plugins), Some(notifier)) = (state.plugins(), state.notifier()) else {
        return Ok(0);
    };
    let store = state.store();
    let now = state.now();
    let mut manifests = HashMap::new();
    for id in plugins.registry().live_ids() {
        if let Some(active) = plugins.registry().active(&id).await {
            manifests.insert(id, active.manifest().clone());
        }
    }
    let members = store.members().list().await?;
    let mut told = 0;
    loop {
        let events = store.feed().unseen_events(TOPIC, BATCH).await?;
        let n = events.len();
        for ev in &events {
            if now - ev.at <= STALE {
                for (to, n) in
                    recipients(state, &manifests, &members, &ev.owner, &ev.source).await?
                {
                    notifier
                        .notify_subject(&Subject::Member(to), &n)
                        .await
                        .map_err(|e| {
                            tracing::warn!(error = %e, "missed check-in notice");
                            ApiError::Internal
                        })?;
                    told += 1;
                }
            }
            store.feed().record_event(&ev.id, None).await?;
        }
        if n < BATCH as usize {
            return Ok(told);
        }
    }
}

/// Who is told, and what: every member other than the owner who sees the
/// owner's plugin at Summary or more. Nobody for a household's event, a
/// plugin that is not live, or an owner who has gone.
async fn recipients(
    state: &AppState,
    manifests: &HashMap<PluginId, fa_contract::Manifest>,
    members: &[fa_store::Member],
    owner: &Subject,
    source: &str,
) -> Result<Vec<(MemberId, Notification)>, StoreError> {
    let store = state.store();
    let Subject::Member(owner_id) = owner else {
        return Ok(Vec::new());
    };
    let Some(manifest) = PluginId::parse(source).ok().and_then(|p| manifests.get(&p)) else {
        return Ok(Vec::new());
    };
    let Some(who) = members.iter().find(|m| &m.id == owner_id) else {
        return Ok(Vec::new());
    };
    let n = notice(&who.name, &manifest.name, PluginKind::of(manifest), source);
    let mut out = Vec::new();
    for viewer in members.iter().filter(|m| &m.id != owner_id) {
        let access = consent::level(store, viewer, owner, manifest).await?;
        if access.level >= ConsentLevel::Summary {
            out.push((viewer.id.clone(), n.clone()));
        }
    }
    Ok(out)
}

/// The notice: who, and which plugin, nothing more.
fn notice(name: &str, plugin_name: &str, kind: PluginKind, source: &str) -> Notification {
    let sensitive = matches!(kind, PluginKind::Health | PluginKind::Money);
    Notification {
        severity: Severity::Info,
        title: format!("{name} has not checked in for a few days"),
        body: format!(
            "{name} asked {plugin_name} to tell you when they miss check-ins. A friendly word may help."
        ),
        data_class: if sensitive {
            DataClass::Sensitive
        } else {
            DataClass::Personal
        },
        source: source.to_owned(),
        category: Some(
            match kind {
                PluginKind::Health => "health",
                PluginKind::Money => "money",
                PluginKind::General => "general",
            }
            .to_owned(),
        ),
        link: None,
        public_title: None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_notice_names_the_member_and_nothing_of_the_habit() {
        let n = notice("Gran", "Health Coach", PluginKind::Health, "health-coach");
        assert_eq!(n.title, "Gran has not checked in for a few days");
        assert!(n.data_class.is_sensitive());
        assert_eq!(n.category.as_deref(), Some("health"));
        assert!(n.public_title.is_none());
        let g = notice("Kit", "Reading Buddy", PluginKind::General, "reading");
        assert_eq!(g.data_class, DataClass::Personal);
    }
}
