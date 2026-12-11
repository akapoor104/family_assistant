//! The [`Notifier`]: one API for everything that notifies a member.

use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use chrono::Duration as ChronoDuration;
use chrono_tz::Tz;
use fa_core::{DataClass, HouseholdId, MemberId, Role, Subject, Timestamp};
use fa_store::{
    DeliveryRow, DeliverySlot, NewNotification, NotifyDeliveryState, Store, StoreError,
    StoredNotification,
};
use tokio::sync::{Notify, broadcast};

use crate::model::{
    Channel, InboxItem, InboxPage, LiveNotice, MAX_BODY_CHARS, MAX_TITLE_CHARS, Notification,
    Prefs, Severity,
};
use crate::outbound::{Content, Outbound, email_text, outbound};
use crate::send::{
    BoxFuture, EmailMessage, EmailSender, PushRequest, PushSender, PushSubscription, SendError,
    SendErrorKind,
};
use crate::{Clock, MAX_SUBSCRIPTIONS_PER_MEMBER, webpush};

/// Why a notifier call failed.
#[derive(Debug, thiserror::Error)]
pub enum NotifyError {
    /// The store failed.
    #[error(transparent)]
    Store(#[from] StoreError),
    /// The input is not acceptable.
    #[error("invalid: {0}")]
    Invalid(String),
    /// The item or subscription does not exist or is not the caller's.
    #[error("not found")]
    NotFound,
}

/// Resolves a household to the members who should hear about its items.
pub trait Households: Send + Sync {
    /// The adults (including admins) of `household`.
    fn adults<'a>(
        &'a self,
        household: &'a HouseholdId,
    ) -> BoxFuture<'a, Result<Vec<MemberId>, NotifyError>>;
}

/// Until households exist (WP-2.1), the family is one household: every
/// adult and admin is an adult of it.
struct AllAdults(Store);

impl Households for AllAdults {
    fn adults<'a>(
        &'a self,
        _household: &'a HouseholdId,
    ) -> BoxFuture<'a, Result<Vec<MemberId>, NotifyError>> {
        Box::pin(async move {
            Ok(self
                .0
                .members()
                .list()
                .await?
                .into_iter()
                .filter(|m| m.role.is_adult())
                .map(|m| m.id)
                .collect())
        })
    }
}

/// How failed outside sends are retried.
#[derive(Debug, Clone)]
pub struct RetryPolicy {
    /// Attempts before a delivery is marked failed.
    pub max_attempts: u32,
    /// Wait after the n-th failure (the last entry repeats).
    pub delays: Vec<Duration>,
}

impl Default for RetryPolicy {
    fn default() -> Self {
        Self {
            max_attempts: 5,
            delays: vec![
                Duration::from_secs(60),
                Duration::from_secs(5 * 60),
                Duration::from_secs(30 * 60),
                Duration::from_secs(2 * 3600),
            ],
        }
    }
}

impl RetryPolicy {
    fn delay(&self, failures: u32) -> Duration {
        let i = usize::try_from(failures.saturating_sub(1)).unwrap_or(usize::MAX);
        self.delays
            .get(i)
            .or(self.delays.last())
            .copied()
            .unwrap_or(Duration::from_secs(60))
    }
}

/// What the notifier is built from.
pub struct Config {
    /// The family's time zone (quiet hours, digest time).
    pub timezone: Tz,
    /// The family's public URL, for links in outside messages.
    pub public_url: String,
    /// Email, if configured.
    pub email: Option<Arc<dyn EmailSender>>,
    /// Web push, if configured.
    pub push: Option<Arc<dyn PushSender>>,
    /// The VAPID public key browsers subscribe with, if push is on.
    pub vapid_public_key: Option<String>,
    /// Retries.
    pub retry: RetryPolicy,
    /// Household resolution; defaults to every adult.
    pub households: Option<Arc<dyn Households>>,
}

impl Config {
    /// A configuration with no outside channels.
    #[must_use]
    pub fn new(timezone: Tz, public_url: impl Into<String>) -> Self {
        Self {
            timezone,
            public_url: public_url.into(),
            email: None,
            push: None,
            vapid_public_key: None,
            retry: RetryPolicy::default(),
            households: None,
        }
    }
}

/// Which outside channels this server has.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize)]
pub struct ChannelStatus {
    /// Email is configured (`FA_SMTP_*`).
    pub email: bool,
    /// Web push is available.
    pub push: bool,
}

/// What one worker pass did.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct PassReport {
    /// Outside messages sent.
    pub sent: u32,
    /// Sends that failed and will be retried.
    pub retried: u32,
    /// Deliveries given up on.
    pub failed: u32,
    /// Digests sent.
    pub digests: u32,
}

struct Inner {
    store: Store,
    tz: Tz,
    public_url: String,
    email: Option<Arc<dyn EmailSender>>,
    push: Option<Arc<dyn PushSender>>,
    vapid_public_key: Option<String>,
    retry: RetryPolicy,
    households: Arc<dyn Households>,
    clock: Clock,
    wake: Notify,
    live: broadcast::Sender<LiveNotice>,
    digest_backoff: Mutex<HashMap<MemberId, Timestamp>>,
}

/// Sends notifications: inbox first, then the outside channels the member
/// chose. Cheap to clone.
///
/// **Calling it.** Core code and later packages call
/// [`Notifier::notify`] (one member), [`Notifier::notify_subject`] (a member
/// or a household's adults) or [`Notifier::notify_admins`]. Each returns
/// once the inbox row is stored; outside delivery happens in the worker
/// ([`Notifier::spawn`]), so a slow mail server never blocks a caller. Every
/// call carries a data class; for `sensitive` items only a generic title
/// leaves the server.
#[derive(Clone)]
pub struct Notifier {
    inner: Arc<Inner>,
}

impl std::fmt::Debug for Notifier {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Notifier").finish_non_exhaustive()
    }
}

fn new_id() -> String {
    let mut random = [0u8; 6];
    // A failed random source gives a zero suffix; the timestamp part still varies.
    let _ = getrandom::fill(&mut random);
    let mut id = format!(
        "ntf_{:012x}",
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| d.as_millis())
    );
    for b in random {
        use std::fmt::Write;
        let _ = write!(id, "{b:02x}");
    }
    id
}

fn short(text: &str, max: usize) -> String {
    text.chars()
        .map(|c| if c.is_control() { ' ' } else { c })
        .take(max)
        .collect()
}

impl Notifier {
    /// Builds a notifier over `store`. Nothing is sent until the worker runs.
    #[must_use]
    pub fn new(store: Store, config: Config, clock: Clock) -> Self {
        let (live, _) = broadcast::channel(256);
        let households = config
            .households
            .unwrap_or_else(|| Arc::new(AllAdults(store.clone())));
        Self {
            inner: Arc::new(Inner {
                store,
                tz: config.timezone,
                public_url: config.public_url,
                email: config.email,
                push: config.push,
                vapid_public_key: config.vapid_public_key,
                retry: config.retry,
                households,
                clock,
                wake: Notify::new(),
                live,
                digest_backoff: Mutex::new(HashMap::new()),
            }),
        }
    }

    fn now(&self) -> Timestamp {
        (self.inner.clock)()
    }

    /// Which outside channels exist on this server.
    #[must_use]
    pub fn channels(&self) -> ChannelStatus {
        ChannelStatus {
            email: self.inner.email.is_some(),
            push: self.inner.push.is_some(),
        }
    }

    /// The key browsers pass as `applicationServerKey`, if push is on.
    #[must_use]
    pub fn vapid_public_key(&self) -> Option<&str> {
        self.inner.vapid_public_key.as_deref()
    }

    /// New-item messages for open screens (id and severity only).
    #[must_use]
    pub fn subscribe(&self) -> broadcast::Receiver<LiveNotice> {
        self.inner.live.subscribe()
    }

    // ---- sending -------------------------------------------------------

    /// Notifies one member. Stores the inbox item, queues the outside
    /// deliveries their preferences ask for, and returns the item's id.
    pub async fn notify(&self, member: &MemberId, n: &Notification) -> Result<String, NotifyError> {
        if n.title.trim().is_empty() {
            return Err(NotifyError::Invalid("title is empty".into()));
        }
        if n.title.chars().count() > MAX_TITLE_CHARS || n.body.chars().count() > MAX_BODY_CHARS {
            return Err(NotifyError::Invalid("title or body is too long".into()));
        }
        let store = &self.inner.store;
        let now = self.now();
        let content = Content {
            title: n.title.clone(),
            body: n.body.clone(),
            link: n.link.clone(),
            public_title: n.public_title.clone(),
        };
        let id = new_id();
        let new = NewNotification {
            id: id.clone(),
            member: member.clone(),
            severity: n.severity.as_str().to_owned(),
            data_class: n.data_class,
            source: n.source.clone(),
            category: n.category.clone(),
            content: serde_json::to_string(&content)
                .map_err(|_| NotifyError::Invalid("content".into()))?,
        };
        let notifications = store.notifications();
        notifications.insert(&new, now).await?;

        let prefs = self.prefs(member).await?;
        let due = prefs.release_time(n.severity, &now, self.inner.tz);
        for channel in prefs.channels_for(n.severity) {
            match channel {
                Channel::Email => {
                    self.queue_email(&id, member, n.severity, &prefs, due, now)
                        .await?
                }
                Channel::Push => self.queue_push(&id, member, due, now).await?,
            }
        }
        let _ = self.inner.live.send(LiveNotice {
            member: member.clone(),
            id: id.clone(),
            severity: n.severity,
        });
        self.inner.wake.notify_one();
        tracing::debug!(notification = %id, severity = n.severity.as_str(), class = ?n.data_class, "notification stored");
        Ok(id)
    }

    async fn skip(
        &self,
        id: &str,
        channel: Channel,
        target: &str,
        why: &str,
        now: Timestamp,
    ) -> Result<(), NotifyError> {
        self.inner
            .store
            .notifications()
            .add_delivery(
                DeliverySlot {
                    notification_id: id,
                    channel: channel.as_str(),
                    target,
                },
                NotifyDeliveryState {
                    state: "skipped",
                    attempts: 0,
                    next_attempt_at: now,
                    detail: Some(why),
                },
                now,
            )
            .await?;
        Ok(())
    }

    async fn queue_email(
        &self,
        id: &str,
        member: &MemberId,
        severity: Severity,
        prefs: &Prefs,
        due: Timestamp,
        now: Timestamp,
    ) -> Result<(), NotifyError> {
        if self.inner.email.is_none() {
            return self
                .skip(id, Channel::Email, "email", "email is off", now)
                .await;
        }
        let has_address = self
            .inner
            .store
            .members()
            .get(member)
            .await?
            .is_some_and(|m| m.email.is_some());
        if !has_address {
            return self
                .skip(
                    id,
                    Channel::Email,
                    "email",
                    "member has no email address",
                    now,
                )
                .await;
        }
        let digest = prefs.digest.enabled && severity != Severity::Urgent;
        let (state, due) = if digest {
            ("digest", self.next_digest_time(prefs, &now))
        } else {
            ("pending", due)
        };
        self.inner
            .store
            .notifications()
            .add_delivery(
                DeliverySlot {
                    notification_id: id,
                    channel: "email",
                    target: "email",
                },
                NotifyDeliveryState {
                    state,
                    attempts: 0,
                    next_attempt_at: due,
                    detail: None,
                },
                now,
            )
            .await?;
        Ok(())
    }

    /// The next time the family clock reads the digest time, after `now`.
    fn next_digest_time(&self, prefs: &Prefs, now: &Timestamp) -> Timestamp {
        let local = now.with_timezone(&self.inner.tz);
        let at = prefs.digest_time();
        let today = local.date_naive();
        let date = if local.time() < at {
            today
        } else {
            today + ChronoDuration::days(1)
        };
        crate::model::resolve_local(self.inner.tz, date.and_time(at))
            .map_or(*now + ChronoDuration::days(1), |d| d.fixed_offset())
    }

    async fn queue_push(
        &self,
        id: &str,
        member: &MemberId,
        due: Timestamp,
        now: Timestamp,
    ) -> Result<(), NotifyError> {
        if self.inner.push.is_none() {
            return self
                .skip(id, Channel::Push, "push", "push is off", now)
                .await;
        }
        let subs = self
            .inner
            .store
            .notifications()
            .subscriptions(member)
            .await?;
        if subs.is_empty() {
            return self
                .skip(id, Channel::Push, "push", "no device registered", now)
                .await;
        }
        for sub in subs {
            self.inner
                .store
                .notifications()
                .add_delivery(
                    DeliverySlot {
                        notification_id: id,
                        channel: "push",
                        target: &sub.id,
                    },
                    NotifyDeliveryState {
                        state: "pending",
                        attempts: 0,
                        next_attempt_at: due,
                        detail: None,
                    },
                    now,
                )
                .await?;
        }
        Ok(())
    }

    /// Notifies a member, or the adults of a household.
    pub async fn notify_subject(
        &self,
        subject: &Subject,
        n: &Notification,
    ) -> Result<Vec<String>, NotifyError> {
        let members = match subject {
            Subject::Member(m) => vec![m.clone()],
            Subject::Household(h) => self.inner.households.adults(h).await?,
        };
        let mut ids = Vec::new();
        for m in &members {
            ids.push(self.notify(m, n).await?);
        }
        Ok(ids)
    }

    /// Notifies every admin, for example "action needed" from core code.
    pub async fn notify_admins(&self, n: &Notification) -> Result<Vec<String>, NotifyError> {
        let admins: Vec<MemberId> = self
            .inner
            .store
            .members()
            .list()
            .await?
            .into_iter()
            .filter(|m| m.role == Role::Admin)
            .map(|m| m.id)
            .collect();
        let mut ids = Vec::new();
        for m in &admins {
            ids.push(self.notify(m, n).await?);
        }
        Ok(ids)
    }

    // ---- inbox ---------------------------------------------------------

    fn item(s: &StoredNotification) -> Result<InboxItem, NotifyError> {
        let content: Content = serde_json::from_str(&s.content)
            .map_err(|_| NotifyError::Store(StoreError::Corrupt("notification content")))?;
        Ok(InboxItem {
            id: s.id.clone(),
            severity: Severity::parse(&s.severity)
                .ok_or(NotifyError::Store(StoreError::Corrupt("severity")))?,
            title: content.title,
            body: content.body,
            data_class: s.data_class,
            source: s.source.clone(),
            link: content.link,
            read: s.read_at.is_some(),
            archived: s.archived_at.is_some(),
            created_at: s.created_at,
        })
    }

    /// One page of a member's inbox (or archive), newest first.
    pub async fn list(
        &self,
        member: &MemberId,
        archived: bool,
        before: Option<&str>,
        limit: u32,
    ) -> Result<InboxPage, NotifyError> {
        let cursor = before
            .map(|c| {
                let (ts, id) = c
                    .split_once('~')
                    .ok_or_else(|| NotifyError::Invalid("bad cursor".into()))?;
                let ts = chrono::DateTime::parse_from_rfc3339(ts)
                    .map_err(|_| NotifyError::Invalid("bad cursor".into()))?;
                Ok::<_, NotifyError>((ts, id.to_owned()))
            })
            .transpose()?;
        let limit = limit.clamp(1, 100);
        let rows = self
            .inner
            .store
            .notifications()
            .list(
                member,
                archived,
                cursor.as_ref().map(|(t, i)| (t, i.as_str())),
                limit + 1,
            )
            .await?;
        let more = rows.len() > limit as usize;
        let rows = &rows[..rows.len().min(limit as usize)];
        let items = rows.iter().map(Self::item).collect::<Result<Vec<_>, _>>()?;
        let next_cursor = if more {
            rows.last().map(|r| {
                format!(
                    "{}~{}",
                    r.created_at
                        .with_timezone(&chrono::Utc)
                        .to_rfc3339_opts(chrono::SecondsFormat::Millis, true),
                    r.id
                )
            })
        } else {
            None
        };
        Ok(InboxPage { items, next_cursor })
    }

    /// How many inbox items the member has not read.
    pub async fn unread_count(&self, member: &MemberId) -> Result<u32, NotifyError> {
        Ok(self
            .inner
            .store
            .notifications()
            .unread_count(member)
            .await?)
    }

    /// Marks an item read or unread.
    pub async fn set_read(
        &self,
        member: &MemberId,
        id: &str,
        read: bool,
    ) -> Result<(), NotifyError> {
        let ok = self
            .inner
            .store
            .notifications()
            .set_read(member, id, read, self.now())
            .await?;
        ok.then_some(()).ok_or(NotifyError::NotFound)
    }

    /// Marks every inbox item read.
    pub async fn mark_all_read(&self, member: &MemberId) -> Result<u64, NotifyError> {
        Ok(self
            .inner
            .store
            .notifications()
            .mark_all_read(member, self.now())
            .await?)
    }

    /// Archives or restores an item.
    pub async fn set_archived(
        &self,
        member: &MemberId,
        id: &str,
        archived: bool,
    ) -> Result<(), NotifyError> {
        let ok = self
            .inner
            .store
            .notifications()
            .set_archived(member, id, archived, self.now())
            .await?;
        ok.then_some(()).ok_or(NotifyError::NotFound)
    }

    // ---- preferences and devices --------------------------------------

    /// The member's preferences (the defaults if never saved).
    pub async fn prefs(&self, member: &MemberId) -> Result<Prefs, NotifyError> {
        match self.inner.store.notifications().prefs(member).await? {
            Some(body) => Ok(serde_json::from_str(&body).unwrap_or_default()),
            None => Ok(Prefs::default()),
        }
    }

    /// Saves the member's preferences.
    pub async fn set_prefs(&self, member: &MemberId, prefs: &Prefs) -> Result<(), NotifyError> {
        prefs
            .validate()
            .map_err(|e| NotifyError::Invalid(e.to_owned()))?;
        let body =
            serde_json::to_string(prefs).map_err(|_| NotifyError::Invalid("preferences".into()))?;
        self.inner
            .store
            .notifications()
            .put_prefs(member, &body, self.now())
            .await?;
        Ok(())
    }

    /// Registers a browser for web push. Returns the subscription id.
    pub async fn subscribe_push(
        &self,
        member: &MemberId,
        subscription: &PushSubscription,
        label: &str,
    ) -> Result<String, NotifyError> {
        if self.inner.push.is_none() {
            return Err(NotifyError::Invalid("web push is not available".into()));
        }
        webpush::check_endpoint(&subscription.endpoint)
            .map_err(|e| NotifyError::Invalid(e.to_owned()))?;
        use base64::Engine;
        use base64::engine::general_purpose::URL_SAFE_NO_PAD as B64;
        let key = B64.decode(&subscription.p256dh).unwrap_or_default();
        let auth = B64.decode(&subscription.auth).unwrap_or_default();
        if key.len() != 65 || key[0] != 4 || auth.len() != 16 {
            return Err(NotifyError::Invalid(
                "subscription keys are not valid".into(),
            ));
        }
        let existing = self
            .inner
            .store
            .notifications()
            .subscriptions(member)
            .await?;
        if existing.len() >= MAX_SUBSCRIPTIONS_PER_MEMBER
            && !existing
                .iter()
                .any(|s| s.sealed.contains(&subscription.endpoint))
        {
            return Err(NotifyError::Invalid("too many devices registered".into()));
        }
        let sealed = serde_json::to_string(subscription)
            .map_err(|_| NotifyError::Invalid("subscription".into()))?;
        let id = format!("psub_{}", &new_id()[4..]);
        let label = short(label, 60);
        Ok(self
            .inner
            .store
            .notifications()
            .put_subscription(
                &id,
                member,
                &subscription.endpoint,
                &sealed,
                &label,
                self.now(),
            )
            .await?)
    }

    /// Removes the member's registration for `endpoint`.
    pub async fn unsubscribe_push(
        &self,
        member: &MemberId,
        endpoint: &str,
    ) -> Result<(), NotifyError> {
        let ok = self
            .inner
            .store
            .notifications()
            .delete_subscription_by_endpoint(member, endpoint)
            .await?;
        ok.then_some(()).ok_or(NotifyError::NotFound)
    }

    /// The member's registered devices: id, label and when added.
    pub async fn devices(
        &self,
        member: &MemberId,
    ) -> Result<Vec<(String, String, Timestamp)>, NotifyError> {
        Ok(self
            .inner
            .store
            .notifications()
            .subscriptions(member)
            .await?
            .into_iter()
            .map(|s| (s.id, s.label, s.created_at))
            .collect())
    }

    // ---- the worker ----------------------------------------------------

    /// Does one pass: sends due messages, then due digests, then prunes.
    pub async fn run_pass(&self) -> PassReport {
        let mut report = PassReport::default();
        let now = self.now();
        let store = &self.inner.store;
        match store.notifications().due_deliveries(now, 100).await {
            Ok(rows) => {
                for row in rows {
                    self.deliver(&row, now, &mut report).await;
                }
            }
            Err(e) => tracing::error!(error = %e, "reading due notification deliveries failed"),
        }
        self.run_digests(now, &mut report).await;
        report
    }

    async fn deliver(&self, row: &DeliveryRow, now: Timestamp, report: &mut PassReport) {
        let result = self.deliver_one(row).await;
        let attempts = row.attempts + 1;
        let update = |state: &'static str, next: Timestamp, detail: Option<String>| {
            self.record(row, state, attempts, next, detail, now)
        };
        match result {
            Ok(Outcome::Sent) => {
                report.sent += 1;
                update("sent", now, None).await;
            }
            Ok(Outcome::Skipped(why)) => update("skipped", now, Some(why.to_owned())).await,
            Err(e) => match e.kind {
                SendErrorKind::Gone => {
                    let _ = self
                        .inner
                        .store
                        .notifications()
                        .delete_subscription(&row.target, None)
                        .await;
                    update("skipped", now, Some("subscription expired".to_owned())).await;
                }
                SendErrorKind::Retry if attempts < self.inner.retry.max_attempts => {
                    report.retried += 1;
                    let wait = ChronoDuration::from_std(self.inner.retry.delay(attempts))
                        .unwrap_or_else(|_| ChronoDuration::minutes(1));
                    tracing::warn!(channel = %row.channel, attempts, reason = %e.message, "notification delivery will be retried");
                    update("pending", now + wait, Some(short(&e.message, 200))).await;
                }
                _ => {
                    report.failed += 1;
                    tracing::warn!(channel = %row.channel, attempts, reason = %e.message, "notification delivery failed");
                    update("failed", now, Some(short(&e.message, 200))).await;
                }
            },
        }
    }

    async fn record(
        &self,
        row: &DeliveryRow,
        state: &str,
        attempts: u32,
        next: Timestamp,
        detail: Option<String>,
        now: Timestamp,
    ) {
        let slot = DeliverySlot {
            notification_id: &row.notification_id,
            channel: &row.channel,
            target: &row.target,
        };
        let state = NotifyDeliveryState {
            state,
            attempts,
            next_attempt_at: next,
            detail: detail.as_deref(),
        };
        if let Err(e) = self
            .inner
            .store
            .notifications()
            .update_delivery(slot, state, now)
            .await
        {
            tracing::error!(error = %e, "recording a notification delivery failed");
        }
    }

    async fn deliver_one(&self, row: &DeliveryRow) -> Result<Outcome, SendError> {
        let store = &self.inner.store;
        let item = store
            .notifications()
            .get(&row.notification_id)
            .await
            .map_err(|_| SendError::retry("store unavailable"))?;
        let Some(item) = item else {
            return Ok(Outcome::Skipped("item deleted"));
        };
        let out = self.outbound_for(&item)?;
        let severity = Severity::parse(&item.severity).unwrap_or(Severity::Info);
        match row.channel.as_str() {
            "email" => {
                let Some(sender) = &self.inner.email else {
                    return Ok(Outcome::Skipped("email is off"));
                };
                let member = store
                    .members()
                    .get(&item.member)
                    .await
                    .map_err(|_| SendError::retry("store unavailable"))?;
                let Some(member) = member else {
                    return Ok(Outcome::Skipped("member removed"));
                };
                let Some(to) = member.email else {
                    return Ok(Outcome::Skipped("member has no email address"));
                };
                sender
                    .send(&EmailMessage {
                        to,
                        to_name: member.name,
                        subject: out.title.clone(),
                        text: email_text(&out),
                    })
                    .await?;
                Ok(Outcome::Sent)
            }
            "push" => {
                let Some(sender) = &self.inner.push else {
                    return Ok(Outcome::Skipped("push is off"));
                };
                if item.read_at.is_some() {
                    return Ok(Outcome::Skipped("already read"));
                }
                let sub = store
                    .notifications()
                    .subscription_by_id(&row.target)
                    .await
                    .map_err(|_| SendError::retry("store unavailable"))?;
                let Some(sub) = sub else {
                    return Ok(Outcome::Skipped("subscription removed"));
                };
                let subscription: PushSubscription = serde_json::from_str(&sub.sealed)
                    .map_err(|_| SendError::permanent("stored subscription is unreadable"))?;
                let payload = serde_json::json!({
                    "id": item.id,
                    "title": out.title,
                    "body": out.body,
                    "url": out.url,
                    "severity": item.severity,
                });
                sender
                    .send(&PushRequest {
                        subscription,
                        payload: payload.to_string().into_bytes(),
                        urgency: match severity {
                            Severity::Info => "low",
                            Severity::ActionNeeded => "normal",
                            Severity::Urgent => "high",
                        },
                        ttl_seconds: if severity == Severity::Urgent {
                            3600
                        } else {
                            86_400
                        },
                    })
                    .await?;
                Ok(Outcome::Sent)
            }
            _ => Ok(Outcome::Skipped("unknown channel")),
        }
    }

    /// The only way the worker turns an item into outside text.
    fn outbound_for(&self, item: &StoredNotification) -> Result<Outbound, SendError> {
        let content: Content = serde_json::from_str(&item.content)
            .map_err(|_| SendError::permanent("stored item is unreadable"))?;
        Ok(outbound(
            item.data_class,
            item.category.as_deref(),
            &content,
            &self.inner.public_url,
        ))
    }

    async fn run_digests(&self, now: Timestamp, report: &mut PassReport) {
        let store = &self.inner.store;
        let Some(sender) = self.inner.email.clone() else {
            return;
        };
        let members = match store.notifications().members_with_digest(now).await {
            Ok(m) => m,
            Err(e) => {
                tracing::error!(error = %e, "reading digests failed");
                return;
            }
        };
        for member in members {
            if self
                .inner
                .digest_backoff
                .lock()
                .is_ok_and(|b| b.get(&member).is_some_and(|until| *until > now))
            {
                continue;
            }
            match self.send_digest(&member, sender.as_ref(), now).await {
                Ok(true) => {
                    report.digests += 1;
                    let _ = store
                        .notifications()
                        .finish_digest(&member, "sent", None, now)
                        .await;
                }
                Ok(false) => {
                    let _ = store
                        .notifications()
                        .finish_digest(&member, "skipped", Some("member has no email address"), now)
                        .await;
                }
                Err(e) => {
                    tracing::warn!(reason = %e.message, "digest delivery failed; will retry");
                    if let Ok(mut b) = self.inner.digest_backoff.lock() {
                        b.insert(member.clone(), now + ChronoDuration::minutes(15));
                    }
                }
            }
        }
    }

    /// Sends the member's waiting items as one email. False if they have no
    /// address.
    async fn send_digest(
        &self,
        member: &MemberId,
        sender: &dyn EmailSender,
        now: Timestamp,
    ) -> Result<bool, SendError> {
        let store = &self.inner.store;
        let m = store
            .members()
            .get(member)
            .await
            .map_err(|_| SendError::retry("store unavailable"))?;
        let Some(m) = m else { return Ok(false) };
        let Some(to) = m.email else { return Ok(false) };
        let items = store
            .notifications()
            .digest_items(member, now)
            .await
            .map_err(|_| SendError::retry("store unavailable"))?;
        if items.is_empty() {
            return Ok(true);
        }
        let mut text = String::from("What happened since the last digest:\n\n");
        let mut app_url = String::new();
        for item in &items {
            let out = self.outbound_for(item)?;
            text.push_str(&format!("- {}\n", out.title));
            if item.data_class != DataClass::Sensitive && !out.body.is_empty() {
                text.push_str(&format!("  {}\n", out.body));
            }
            app_url = out.url;
        }
        text.push_str(&format!("\nOpen the app: {app_url}\n"));
        let subject = match items.len() {
            1 => "Family Assistant: 1 update".to_owned(),
            n => format!("Family Assistant: {n} updates"),
        };
        sender
            .send(&EmailMessage {
                to,
                to_name: m.name,
                subject,
                text,
            })
            .await?;
        Ok(true)
    }

    /// Runs the worker until aborted: a pass, then a sleep until the next
    /// delivery is due (at most a minute) or a new item wakes it.
    #[must_use]
    pub fn spawn(&self) -> tokio::task::JoinHandle<()> {
        let this = self.clone();
        tokio::spawn(async move {
            let mut last_prune = this.now();
            loop {
                let report = this.run_pass().await;
                if report.sent + report.retried + report.failed + report.digests > 0 {
                    tracing::info!(
                        sent = report.sent,
                        retried = report.retried,
                        failed = report.failed,
                        digests = report.digests,
                        "notification pass"
                    );
                }
                let now = this.now();
                if now - last_prune > ChronoDuration::hours(24) {
                    last_prune = now;
                    let cutoff = now - ChronoDuration::days(180);
                    if let Err(e) = this.inner.store.notifications().prune(cutoff).await {
                        tracing::error!(error = %e, "pruning notifications failed");
                    }
                }
                let wait = match this.inner.store.notifications().next_due().await {
                    Ok(Some(due)) => (due - this.now())
                        .to_std()
                        .unwrap_or(Duration::ZERO)
                        .clamp(Duration::from_secs(1), Duration::from_secs(60)),
                    _ => Duration::from_secs(60),
                };
                let _ = tokio::time::timeout(wait, this.inner.wake.notified()).await;
            }
        })
    }
}

enum Outcome {
    Sent,
    Skipped(&'static str),
}

/// The seam core code uses to tell the admins something needs doing
/// (ARCHITECTURE section 11: failed backup, expiring key, a plugin update
/// waiting). WP-2.8 raises its alerts through this trait so it need not know
/// about channels. Alerts are `core` items of class `personal`; callers must
/// not put sensitive text in them.
pub trait AdminAlerts: Send + Sync {
    /// Raises an `action_needed` item for every admin.
    fn action_needed<'a>(
        &'a self,
        title: &'a str,
        body: &'a str,
    ) -> crate::BoxFuture<'a, Result<(), NotifyError>>;
}

impl AdminAlerts for Notifier {
    fn action_needed<'a>(
        &'a self,
        title: &'a str,
        body: &'a str,
    ) -> crate::BoxFuture<'a, Result<(), NotifyError>> {
        Box::pin(async move {
            let mut n = Notification::core(
                Severity::ActionNeeded,
                title,
                body,
                fa_core::DataClass::Personal,
            );
            // Every admin alert is something to see to on the System screen.
            n.link = Some(serde_json::json!({ "app": "/settings/system" }));
            self.notify_admins(&n).await.map(|_| ())
        })
    }
}
