//! Notifier scenarios against an in-memory store and fake senders.

use std::sync::{Arc, Mutex};

use chrono::{DateTime, Duration};
use chrono_tz::Tz;
use fa_core::{DataClass, HouseholdId, MemberId, Mode, Role, Subject, Timestamp};
use fa_store::{MasterKey, NewMember, Store};

use crate::{
    Channel, Clock, Config, FakeEmail, FakePush, Notification, Notifier, Prefs, PushSubscription,
    SendError, Severity,
};

const SENSITIVE_TITLE: &str = "Statin refill: Dr Okafor, 40mg";
const SENSITIVE_BODY: &str = "Balance $4,812.33 on account 99120077";
const SECRET_PARAM: &str = "mortgage-ledger-7";

fn at(s: &str) -> Timestamp {
    DateTime::parse_from_rfc3339(s).unwrap()
}

struct World {
    store: Store,
    notifier: Notifier,
    email: Arc<FakeEmail>,
    push: Arc<FakePush>,
    clock: Arc<Mutex<Timestamp>>,
    parent: MemberId,
    child: MemberId,
}

fn valid_subscription(endpoint: &str) -> PushSubscription {
    use base64::Engine;
    use base64::engine::general_purpose::URL_SAFE_NO_PAD as B64;
    let vapid = crate::webpush::Vapid::from_bytes(&[9u8; 32]).unwrap();
    PushSubscription {
        endpoint: endpoint.into(),
        p256dh: vapid.public_key(),
        auth: B64.encode([5u8; 16]),
    }
}

async fn world_in(tz: Tz, with_email: bool, with_push: bool) -> World {
    let store = Store::open_in_memory(&MasterKey::from_bytes([1; 32]))
        .await
        .unwrap();
    let now = at("2026-12-07T12:00:00Z");
    let parent = MemberId::parse("m_parent1").unwrap();
    let child = MemberId::parse("m_child1").unwrap();
    store
        .members()
        .insert(
            NewMember {
                id: parent.clone(),
                name: "Parent".into(),
                role: Role::Admin,
                mode: Mode::Standard,
                birth_year: None,
                email: Some("parent@example.org".into()),
            },
            now,
        )
        .await
        .unwrap();
    store
        .members()
        .insert(
            NewMember {
                id: child.clone(),
                name: "Child".into(),
                role: Role::Child,
                mode: Mode::Kid,
                birth_year: Some(2018),
                email: None,
            },
            now,
        )
        .await
        .unwrap();
    let email = Arc::new(FakeEmail::new());
    let push = Arc::new(FakePush::new());
    let clock = Arc::new(Mutex::new(now));
    let c = Arc::clone(&clock);
    let clock_fn: Clock = Arc::new(move || *c.lock().unwrap());
    let mut config = Config::new(tz, "https://family.example.org");
    if with_email {
        config.email = Some(email.clone());
    }
    if with_push {
        config.push = Some(push.clone());
        config.vapid_public_key = Some("key".into());
    }
    let notifier = Notifier::new(store.clone(), config, clock_fn);
    World {
        store,
        notifier,
        email,
        push,
        clock,
        parent,
        child,
    }
}

async fn world() -> World {
    world_in(Tz::UTC, true, true).await
}

impl World {
    fn advance(&self, d: Duration) {
        let mut c = self.clock.lock().unwrap();
        *c += d;
    }

    async fn register_device(&self) {
        self.notifier
            .subscribe_push(
                &self.parent,
                &valid_subscription("https://fcm.googleapis.com/abc"),
                "Phone",
            )
            .await
            .unwrap();
    }
}

fn sensitive() -> Notification {
    Notification {
        severity: Severity::ActionNeeded,
        title: SENSITIVE_TITLE.into(),
        body: SENSITIVE_BODY.into(),
        data_class: DataClass::Sensitive,
        source: "health-coach".into(),
        category: Some("health".into()),
        link: Some(
            serde_json::json!({"plugin":"health-coach","view":"meds","params":{"id":SECRET_PARAM}}),
        ),
        public_title: None,
    }
}

fn assert_clean(text: &str) {
    for needle in [
        SENSITIVE_TITLE,
        "Statin",
        "Okafor",
        "4,812",
        "99120077",
        SENSITIVE_BODY,
        SECRET_PARAM,
        "meds",
    ] {
        assert!(!text.contains(needle), "{needle:?} leaked into {text:?}");
    }
}

#[tokio::test]
async fn sensitive_item_is_generic_by_email_with_full_text_in_the_inbox() {
    let w = world().await;
    let id = w.notifier.notify(&w.parent, &sensitive()).await.unwrap();
    let report = w.notifier.run_pass().await;
    assert_eq!(report.sent, 1);

    let mail = w.email.sent();
    assert_eq!(mail.len(), 1);
    let m = &mail[0];
    // Everything the sender is handed: addresses, subject, body.
    assert_clean(&format!("{} {} {} {}", m.to, m.to_name, m.subject, m.text));
    assert_eq!(m.subject, "Health reminder");
    assert!(m.text.contains("https://family.example.org/inbox"));
    assert_eq!(m.to, "parent@example.org");

    // The inbox keeps the real thing.
    let page = w.notifier.list(&w.parent, false, None, 10).await.unwrap();
    assert_eq!(page.items[0].id, id);
    assert_eq!(page.items[0].title, SENSITIVE_TITLE);
    assert_eq!(page.items[0].body, SENSITIVE_BODY);
}

#[tokio::test]
async fn sensitive_item_is_generic_by_web_push() {
    let w = world().await;
    w.register_device().await;
    w.notifier.notify(&w.parent, &sensitive()).await.unwrap();
    w.notifier.run_pass().await;

    let pushes = w.push.sent();
    assert_eq!(pushes.len(), 1);
    let p = &pushes[0];
    let payload = String::from_utf8(p.payload.clone()).unwrap();
    // Payload, endpoint and keys: nothing the push sender gets may carry the text.
    assert_clean(&format!(
        "{payload} {} {} {} {}",
        p.subscription.endpoint, p.subscription.p256dh, p.subscription.auth, p.urgency
    ));
    let json: serde_json::Value = serde_json::from_str(&payload).unwrap();
    assert_eq!(json["title"], "Health reminder");
    assert_eq!(json["url"], "https://family.example.org/inbox");
    assert_eq!(p.urgency, "normal");
}

#[tokio::test]
async fn sensitive_item_is_generic_in_the_digest() {
    let w = world().await;
    let mut prefs = Prefs::default();
    prefs.digest.enabled = true;
    prefs.digest.time = "08:00".into();
    w.notifier.set_prefs(&w.parent, &prefs).await.unwrap();
    w.notifier.notify(&w.parent, &sensitive()).await.unwrap();
    let mut personal = Notification::core(
        Severity::ActionNeeded,
        "Soccer at 5",
        "Bring boots",
        DataClass::Personal,
    );
    personal.source = "event-planner".into();
    w.notifier.notify(&w.parent, &personal).await.unwrap();

    // Before the digest time nothing goes out; at 08:00 next day one email does.
    assert_eq!(w.notifier.run_pass().await.digests, 0);
    assert!(w.email.sent().is_empty());
    w.advance(Duration::hours(21)); // 09:00 next day
    assert_eq!(w.notifier.run_pass().await.digests, 1);
    let mail = w.email.sent();
    assert_eq!(mail.len(), 1);
    assert_clean(&format!("{} {}", mail[0].subject, mail[0].text));
    assert!(mail[0].text.contains("Health reminder"));
    assert!(mail[0].text.contains("Soccer at 5"));
    // Once a day.
    assert_eq!(w.notifier.run_pass().await.digests, 0);
    assert_eq!(w.email.sent().len(), 1);
}

#[tokio::test]
async fn urgent_is_never_held_for_the_digest() {
    let w = world().await;
    let mut prefs = Prefs::default();
    prefs.digest.enabled = true;
    w.notifier.set_prefs(&w.parent, &prefs).await.unwrap();
    let mut n = sensitive();
    n.severity = Severity::Urgent;
    w.notifier.notify(&w.parent, &n).await.unwrap();
    assert_eq!(w.notifier.run_pass().await.sent, 1);
    assert_eq!(w.email.sent().len(), 1);
    assert_clean(&w.email.sent()[0].text);
}

#[tokio::test]
async fn personal_items_go_out_with_their_title() {
    let w = world().await;
    w.register_device().await;
    let n = Notification::core(
        Severity::ActionNeeded,
        "Pick up Sam at 4",
        "School gate",
        DataClass::Personal,
    );
    w.notifier.notify(&w.parent, &n).await.unwrap();
    w.notifier.run_pass().await;
    assert_eq!(w.email.sent()[0].subject, "Pick up Sam at 4");
    let payload = String::from_utf8(w.push.sent()[0].payload.clone()).unwrap();
    assert!(payload.contains("Pick up Sam at 4"));
}

#[tokio::test]
async fn severity_routing_follows_preferences() {
    let w = world().await;
    w.register_device().await;
    // Defaults: info stays in the inbox.
    let info = Notification::core(Severity::Info, "FYI", "x", DataClass::Public);
    w.notifier.notify(&w.parent, &info).await.unwrap();
    w.notifier.run_pass().await;
    assert!(w.email.sent().is_empty() && w.push.sent().is_empty());
    // Choose email only for info, push only for urgent.
    let mut prefs = Prefs::default();
    prefs.channels.info = vec![Channel::Email];
    prefs.channels.urgent = vec![Channel::Push];
    w.notifier.set_prefs(&w.parent, &prefs).await.unwrap();
    w.notifier.notify(&w.parent, &info).await.unwrap();
    let mut urgent = info.clone();
    urgent.severity = Severity::Urgent;
    w.notifier.notify(&w.parent, &urgent).await.unwrap();
    w.notifier.run_pass().await;
    assert_eq!(w.email.sent().len(), 1);
    assert_eq!(w.push.sent().len(), 1);
    assert_eq!(w.push.sent()[0].urgency, "high");
}

#[tokio::test]
async fn quiet_hours_hold_outside_messages_in_the_family_zone() {
    // 12:00 UTC is 07:00 in New York. Move to 23:30 New York = 04:30 UTC.
    let tz: Tz = "America/New_York".parse().unwrap();
    let w = world_in(tz, true, true).await;
    w.register_device().await;
    let mut prefs = Prefs::default();
    prefs.quiet_hours.enabled = true;
    w.notifier.set_prefs(&w.parent, &prefs).await.unwrap();
    w.advance(Duration::hours(16) + Duration::minutes(30)); // 04:30 UTC next day
    let n = Notification::core(
        Severity::ActionNeeded,
        "Bins out",
        "Tonight",
        DataClass::Personal,
    );
    let id = w.notifier.notify(&w.parent, &n).await.unwrap();
    // Held: the inbox has it, nothing went out.
    assert_eq!(w.notifier.run_pass().await.sent, 0);
    assert!(w.email.sent().is_empty() && w.push.sent().is_empty());
    assert_eq!(w.notifier.unread_count(&w.parent).await.unwrap(), 1);
    // Still quiet at 05:30 local (10:30 UTC)? Quiet ends 07:00 local = 12:00 UTC.
    w.advance(Duration::hours(6)); // 10:30 UTC = 05:30 local
    assert_eq!(w.notifier.run_pass().await.sent, 0);
    w.advance(Duration::hours(2)); // 12:30 UTC = 07:30 local
    assert_eq!(w.notifier.run_pass().await.sent, 2);
    let rows = w.store.notifications().deliveries_of(&id).await.unwrap();
    assert!(rows.iter().all(|r| r.state == "sent"));
}

#[tokio::test]
async fn urgent_breaks_quiet_hours_only_when_allowed() {
    let w = world().await;
    let mut prefs = Prefs::default();
    prefs.quiet_hours.enabled = true;
    w.notifier.set_prefs(&w.parent, &prefs).await.unwrap();
    w.advance(Duration::hours(11)); // 23:00 UTC
    let mut urgent = Notification::core(
        Severity::Urgent,
        "Smoke alarm",
        "Kitchen",
        DataClass::Personal,
    );
    urgent.source = "home-safety".into();
    w.notifier.notify(&w.parent, &urgent).await.unwrap();
    assert_eq!(
        w.notifier.run_pass().await.sent,
        0,
        "default holds urgent too"
    );

    prefs.quiet_hours.urgent_breaks_through = true;
    w.notifier.set_prefs(&w.parent, &prefs).await.unwrap();
    w.notifier.notify(&w.parent, &urgent).await.unwrap();
    assert_eq!(w.notifier.run_pass().await.sent, 1);
}

#[tokio::test]
async fn failed_sends_retry_then_give_up() {
    let w = world().await;
    w.email.fail_with(vec![
        SendError::retry("smtp down"),
        SendError::retry("smtp down"),
    ]);
    let n = Notification::core(
        Severity::ActionNeeded,
        "Backup failed",
        "Check it",
        DataClass::Public,
    );
    let id = w.notifier.notify(&w.parent, &n).await.unwrap();
    let r = w.notifier.run_pass().await;
    assert_eq!((r.sent, r.retried), (0, 1));
    // Not due yet.
    assert_eq!(w.notifier.run_pass().await.retried, 0);
    w.advance(Duration::minutes(2));
    assert_eq!(w.notifier.run_pass().await.retried, 1);
    w.advance(Duration::minutes(10));
    assert_eq!(w.notifier.run_pass().await.sent, 1);
    let rows = w.store.notifications().deliveries_of(&id).await.unwrap();
    assert_eq!(rows[0].state, "sent");
    assert_eq!(rows[0].attempts, 3);

    // A permanent failure is final.
    w.email.fail_with(vec![SendError::permanent("rejected")]);
    let id = w.notifier.notify(&w.parent, &n).await.unwrap();
    assert_eq!(w.notifier.run_pass().await.failed, 1);
    let rows = w.store.notifications().deliveries_of(&id).await.unwrap();
    assert_eq!(rows[0].state, "failed");
}

#[tokio::test]
async fn a_gone_subscription_is_dropped() {
    let w = world().await;
    w.register_device().await;
    w.push.fail_with(vec![SendError::gone()]);
    let n = Notification::core(Severity::Urgent, "Now", "x", DataClass::Public);
    w.notifier.notify(&w.parent, &n).await.unwrap();
    w.notifier.run_pass().await;
    assert!(w.notifier.devices(&w.parent).await.unwrap().is_empty());
}

#[tokio::test]
async fn missing_channels_are_reported_not_fatal() {
    let w = world_in(Tz::UTC, false, false).await;
    assert!(!w.notifier.channels().email && !w.notifier.channels().push);
    let n = Notification::core(Severity::Urgent, "Now", "x", DataClass::Public);
    let id = w.notifier.notify(&w.parent, &n).await.unwrap();
    let rows = w.store.notifications().deliveries_of(&id).await.unwrap();
    assert!(rows.iter().all(|r| r.state == "skipped"));
    assert_eq!(w.notifier.unread_count(&w.parent).await.unwrap(), 1);
    // A member without an address is skipped too.
    let w = world().await;
    let id = w.notifier.notify(&w.child, &n).await.unwrap();
    let rows = w.store.notifications().deliveries_of(&id).await.unwrap();
    assert!(
        rows.iter()
            .any(|r| r.channel == "email" && r.state == "skipped")
    );
}

#[tokio::test]
async fn household_items_reach_adults_only() {
    let w = world().await;
    let n = Notification::core(Severity::Info, "Hi", "x", DataClass::Public);
    let h = Subject::Household(HouseholdId::parse("h_home").unwrap());
    let ids = w.notifier.notify_subject(&h, &n).await.unwrap();
    assert_eq!(ids.len(), 1);
    assert_eq!(w.notifier.unread_count(&w.parent).await.unwrap(), 1);
    assert_eq!(w.notifier.unread_count(&w.child).await.unwrap(), 0);
    let admins = w.notifier.notify_admins(&n).await.unwrap();
    assert_eq!(admins.len(), 1);
}

#[tokio::test]
async fn inbox_paging_read_and_archive_are_per_member() {
    let w = world().await;
    let mut ids = Vec::new();
    for i in 0..5 {
        w.advance(Duration::seconds(1));
        let n = Notification::core(Severity::Info, format!("Item {i}"), "b", DataClass::Public);
        ids.push(w.notifier.notify(&w.parent, &n).await.unwrap());
    }
    let p1 = w.notifier.list(&w.parent, false, None, 2).await.unwrap();
    assert_eq!(p1.items.len(), 2);
    assert_eq!(p1.items[0].title, "Item 4");
    let p2 = w
        .notifier
        .list(&w.parent, false, p1.next_cursor.as_deref(), 2)
        .await
        .unwrap();
    assert_eq!(p2.items[0].title, "Item 2");
    let p3 = w
        .notifier
        .list(&w.parent, false, p2.next_cursor.as_deref(), 2)
        .await
        .unwrap();
    assert_eq!(p3.items.len(), 1);
    assert!(p3.next_cursor.is_none());
    assert!(
        w.notifier
            .list(&w.parent, false, Some("junk"), 2)
            .await
            .is_err()
    );

    assert_eq!(w.notifier.unread_count(&w.parent).await.unwrap(), 5);
    w.notifier.set_read(&w.parent, &ids[0], true).await.unwrap();
    assert_eq!(w.notifier.unread_count(&w.parent).await.unwrap(), 4);
    // Someone else's item is "not found".
    assert!(w.notifier.set_read(&w.child, &ids[1], true).await.is_err());
    assert!(
        w.notifier
            .set_archived(&w.child, &ids[1], true)
            .await
            .is_err()
    );
    w.notifier
        .set_archived(&w.parent, &ids[1], true)
        .await
        .unwrap();
    assert_eq!(w.notifier.unread_count(&w.parent).await.unwrap(), 3);
    let archive = w.notifier.list(&w.parent, true, None, 10).await.unwrap();
    assert_eq!(archive.items.len(), 1);
    assert!(archive.items[0].read && archive.items[0].archived);
    assert_eq!(w.notifier.mark_all_read(&w.parent).await.unwrap(), 3);
    assert_eq!(w.notifier.unread_count(&w.parent).await.unwrap(), 0);
}

#[tokio::test]
async fn inbox_text_is_sealed_at_rest() {
    let w = world().await;
    w.notifier.notify(&w.parent, &sensitive()).await.unwrap();
    let (blob,): (Vec<u8>,) = sqlx_content(&w.store).await;
    let text = String::from_utf8_lossy(&blob);
    assert!(!text.contains("Statin") && !text.contains("4,812"));
}

async fn sqlx_content(store: &Store) -> (Vec<u8>,) {
    sqlx::query_as("SELECT content FROM notifications LIMIT 1")
        .fetch_one(store.pool())
        .await
        .unwrap()
}

#[tokio::test]
async fn preferences_and_subscriptions_are_validated() {
    let w = world().await;
    assert_eq!(w.notifier.prefs(&w.parent).await.unwrap(), Prefs::default());
    let mut prefs = Prefs::default();
    prefs.quiet_hours.start = "bad".into();
    assert!(w.notifier.set_prefs(&w.parent, &prefs).await.is_err());

    let mut bad = valid_subscription("http://fcm.googleapis.com/x");
    assert!(
        w.notifier
            .subscribe_push(&w.parent, &bad, "p")
            .await
            .is_err()
    );
    bad = valid_subscription("https://fcm.googleapis.com/x");
    bad.auth = "short".into();
    assert!(
        w.notifier
            .subscribe_push(&w.parent, &bad, "p")
            .await
            .is_err()
    );

    let good = valid_subscription("https://fcm.googleapis.com/x");
    let a = w
        .notifier
        .subscribe_push(&w.parent, &good, "Phone")
        .await
        .unwrap();
    let b = w
        .notifier
        .subscribe_push(&w.parent, &good, "Phone again")
        .await
        .unwrap();
    assert_eq!(a, b, "the same endpoint is one device");
    assert_eq!(w.notifier.devices(&w.parent).await.unwrap().len(), 1);
    w.notifier
        .unsubscribe_push(&w.parent, &good.endpoint)
        .await
        .unwrap();
    assert!(
        w.notifier
            .unsubscribe_push(&w.parent, &good.endpoint)
            .await
            .is_err()
    );
}

#[tokio::test]
async fn new_items_announce_without_text() {
    let w = world().await;
    let mut rx = w.notifier.subscribe();
    let id = w.notifier.notify(&w.parent, &sensitive()).await.unwrap();
    let live = rx.recv().await.unwrap();
    assert_eq!(live.id, id);
    assert_eq!(live.member, w.parent);
    assert_eq!(live.severity, Severity::ActionNeeded);
}
