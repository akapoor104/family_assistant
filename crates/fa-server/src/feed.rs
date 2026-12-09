//! The family feed (WP-6.6; DESIGN_SPEC section 7, ARCHITECTURE section 6).
//!
//! A core service, not a plugin. It holds milestones, cheers, short notes
//! between members, ask-to-see requests and a list of who uses what.
//!
//! | Route | Who | Does |
//! |---|---|---|
//! | `GET /api/feed?before&limit` | any member | The items the viewer may see, newest first |
//! | `GET /api/feed/people` | any member | The members and households a note may go to |
//! | `POST /api/feed/notes` | any member | A note to a member, a household or `family` |
//! | `POST /api/feed/{id}/cheer`, `DELETE ...` | who can see the item | Cheer, or take it back |
//! | `POST /api/feed/asks` | any member | Ask for Summary or Full of a plugin |
//! | `POST /api/feed/asks/{id}/approve`, `.../decline` | the owner (a guardian, for a child; a household adult) | Answer; approving sets the level |
//! | `GET /api/feed/discovery` | any member | Plugins available to the family and who has said they use them |
//! | `PUT /api/feed/discovery/{plugin}` | an adult, for themselves | Say whether the family may see that you use a plugin |
//!
//! Every read is filtered here, per viewer, at read time. A milestone is
//! shown to the viewers the owner's *current* level for that plugin lets see
//! at least a Summary (so a later change applies to old items); notes go to
//! the sender, the recipients and the guardians of a child who sent or
//! received them; a request goes to the one asking, the ones who can answer
//! it and the asker's guardians. Anything else is `404`.
//!
//! Other core code posts through [`post_note`] (WP-6.7's cheers on tasks) and
//! [`ingest_milestones`] (called by every read of the feed).

use std::collections::HashMap;

use axum::extract::{Path, Query, State};
use axum::http::StatusCode;
use axum::routing::{get, post, put};
use axum::{Json, Router};
use fa_contract::{Manifest, Scope};
use fa_core::{
    Audience, ConsentLevel, DataClass, FeedId, HouseholdId, MemberId, PluginId, Role, Subject,
    Timestamp,
};
use fa_notify::{Notification, Severity};
use fa_store::{
    AskState, AuditAction, AuditVia, FeedKind, FeedRow, MAX_FEED_PAGE, MAX_FEED_TEXT, Member,
    MilestoneEvent, NewAuditEntry, NewFeedItem, Store, StoreError, level_str,
};
use serde::Deserialize;
use serde_json::{Value, json};

use crate::consent::{self, PluginKind};
use crate::enablement::{is_money, is_on};
use crate::people::{JsonBody, conflict, invalid, require_recent_google};
use crate::plugin_api::plugins;
use crate::{ApiError, AppState, CurrentSession};

/// Items per page by default.
const PAGE: u32 = 30;
/// Milestone events looked at per round of [`ingest_milestones`].
const INGEST_BATCH: u32 = 200;
/// Longest milestone title kept, in characters.
const MAX_TITLE: usize = 100;

pub(crate) fn routes() -> Router<AppState> {
    Router::new()
        .route("/feed", get(list))
        .route("/feed/people", get(people))
        .route("/feed/notes", post(send_note))
        .route("/feed/asks", post(ask))
        .route("/feed/asks/{id}/approve", post(approve))
        .route("/feed/asks/{id}/decline", post(decline))
        .route("/feed/discovery", get(discovery))
        .route("/feed/discovery/{plugin}", put(set_discoverable))
        .route("/feed/{id}/cheer", post(cheer).delete(uncheer))
}

// ----- the service other core code calls ------------------------------------

/// Why the feed service refused.
#[derive(Debug, thiserror::Error)]
pub enum FeedError {
    /// The text, recipient or request is not acceptable.
    #[error("invalid feed request")]
    Invalid,
    /// No such member, household, item or plugin.
    #[error("not found")]
    NotFound,
    /// The item is not visible to the viewer.
    #[error("not allowed")]
    Denied,
    /// Storage failed.
    #[error(transparent)]
    Store(#[from] StoreError),
    /// No random source for an id.
    #[error("random source unavailable")]
    Random,
}

impl From<FeedError> for ApiError {
    fn from(e: FeedError) -> Self {
        match e {
            FeedError::Invalid => invalid(),
            FeedError::NotFound | FeedError::Denied => ApiError::NotFound,
            FeedError::Store(e) => e.into(),
            FeedError::Random => ApiError::Internal,
        }
    }
}

/// Who a note is for.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum NoteTarget {
    /// One member.
    Member(MemberId),
    /// Every member of a household.
    Household(HouseholdId),
    /// The whole family.
    Family,
}

impl NoteTarget {
    fn parse(text: &str) -> Result<Self, FeedError> {
        if text == "family" {
            return Ok(Self::Family);
        }
        match Subject::parse(text).map_err(|_| FeedError::Invalid)? {
            Subject::Member(m) => Ok(Self::Member(m)),
            Subject::Household(h) => Ok(Self::Household(h)),
        }
    }

    fn as_text(&self) -> String {
        match self {
            Self::Member(m) => m.to_string(),
            Self::Household(h) => h.to_string(),
            Self::Family => "family".to_owned(),
        }
    }
}

fn new_feed_id() -> Result<String, FeedError> {
    let mut bytes = [0u8; 10];
    getrandom::fill(&mut bytes).map_err(|_| FeedError::Random)?;
    let body: String = bytes.iter().map(|b| format!("{b:02x}")).collect();
    Ok(FeedId::parse(format!("fd_{body}"))
        .map_err(|_| FeedError::Random)?
        .to_string())
}

/// Checks and trims a note: one to [`MAX_FEED_TEXT`] characters, no control
/// characters except line breaks.
fn clean_note(text: &str) -> Result<String, FeedError> {
    let text = text.trim();
    let chars = text.chars().count();
    if chars == 0 || chars > MAX_FEED_TEXT || text.chars().any(|c| c.is_control() && c != '\n') {
        return Err(FeedError::Invalid);
    }
    Ok(text.to_owned())
}

/// Posts a note from `from` to `to`: stores it (class `personal`) and tells
/// the recipients in their inbox, without the text. There is no way to
/// write to anyone outside the family: members and households are this
/// family's. WP-6.7 calls this to put a guardian's cheer in a child's feed.
pub async fn post_note(
    state: &AppState,
    from: &MemberId,
    to: &NoteTarget,
    text: &str,
) -> Result<FeedId, FeedError> {
    let text = clean_note(text)?;
    let store = state.store();
    let sender = store
        .members()
        .get(from)
        .await?
        .ok_or(FeedError::NotFound)?;
    let recipients: Vec<MemberId> = match to {
        NoteTarget::Member(m) => {
            if *m == sender.id {
                return Err(FeedError::Invalid);
            }
            store.members().get(m).await?.ok_or(FeedError::NotFound)?;
            vec![m.clone()]
        }
        NoteTarget::Household(h) => {
            store
                .households()
                .get(h)
                .await?
                .ok_or(FeedError::NotFound)?;
            store.households().members(h).await?
        }
        NoteTarget::Family => store
            .members()
            .list()
            .await?
            .into_iter()
            .map(|m| m.id)
            .collect(),
    };
    let id = new_feed_id()?;
    store
        .feed()
        .insert(&NewFeedItem {
            id: id.clone(),
            kind: FeedKind::Note,
            from: sender.id.clone(),
            to: to.as_text(),
            plugin: None,
            text,
            level: None,
            state: None,
            data_class: DataClass::Personal,
            source_event: None,
            at: state.now(),
        })
        .await?;
    for r in recipients.iter().filter(|r| **r != sender.id) {
        tell(
            state,
            r,
            format!("New note from {}", sender.name),
            "Open the Feed to read it.",
        )
        .await;
    }
    FeedId::parse(id).map_err(|_| FeedError::Random)
}

/// A generic inbox item: names and no content (CLAUDE.md rule 6).
async fn tell(state: &AppState, to: &MemberId, title: String, body: &str) {
    let Some(notifier) = state.notifier() else {
        tracing::info!("no notifier: feed notification not sent");
        return;
    };
    let n = Notification::core(Severity::Info, title, body, DataClass::Personal);
    if let Err(e) = notifier.notify(to, &n).await {
        tracing::error!(error = %e, "could not send a feed notification");
    }
}

// ----- milestones -------------------------------------------------------------

fn generic_milestone(kind: PluginKind) -> &'static str {
    match kind {
        PluginKind::Health => "Reached a health milestone",
        PluginKind::Money => "Reached a money milestone",
        PluginKind::General => "Reached a milestone",
    }
}

/// The only payload field used: `title`, cleaned and shortened.
fn milestone_title(payload: &Value) -> String {
    let title: String = payload
        .get("title")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .chars()
        .filter(|c| !c.is_control())
        .collect();
    let title: String = title.trim().chars().take(MAX_TITLE).collect();
    if title.is_empty() {
        generic_milestone(PluginKind::General).to_owned()
    } else {
        title
    }
}

/// The live manifests by plugin id.
async fn manifests(state: &AppState) -> Result<HashMap<PluginId, Manifest>, ApiError> {
    let plugins = plugins(state)?;
    let mut out = HashMap::new();
    for id in plugins.registry().live_ids() {
        if let Some(active) = plugins.registry().active(&id).await {
            out.insert(id, active.manifest().clone());
        }
    }
    Ok(out)
}

/// The feed item a milestone event makes, if any: an event about a member,
/// from a live plugin. A plugin with sensitive data gets a `sensitive` item
/// with no text of its own.
fn milestone_item(
    ev: &MilestoneEvent,
    manifests: &HashMap<PluginId, Manifest>,
    id: String,
) -> Option<NewFeedItem> {
    let Subject::Member(owner) = &ev.owner else {
        return None;
    };
    let plugin = PluginId::parse(&ev.source).ok()?;
    let manifest = manifests.get(&plugin)?;
    let kind = PluginKind::of(manifest);
    let sensitive = kind != PluginKind::General;
    Some(NewFeedItem {
        id,
        kind: FeedKind::Milestone,
        from: owner.clone(),
        to: "family".to_owned(),
        plugin: Some(plugin),
        text: if sensitive {
            String::new()
        } else {
            milestone_title(&ev.payload)
        },
        level: None,
        state: None,
        data_class: if sensitive {
            DataClass::Sensitive
        } else {
            DataClass::Personal
        },
        source_event: Some(ev.id.clone()),
        at: ev.at,
    })
}

/// Makes a feed item of every `goal.milestone.reached` event not yet seen.
/// Safe to call at any time and as often as wanted: an event makes at most
/// one item, however often the bus delivers it. Without the plugin host
/// nothing is done (the events wait).
pub async fn ingest_milestones(state: &AppState) -> Result<u32, ApiError> {
    let store = state.store();
    let manifests = manifests(state).await?;
    let mut made = 0;
    loop {
        let events = store.feed().unseen_milestone_events(INGEST_BATCH).await?;
        let n = events.len();
        for ev in &events {
            let item = milestone_item(ev, &manifests, new_feed_id()?);
            let item = match store.feed().record_event(&ev.id, item.as_ref()).await {
                Ok(()) => item,
                // The member is gone: nothing to show.
                Err(StoreError::NotFound) => {
                    store.feed().record_event(&ev.id, None).await?;
                    None
                }
                Err(e) => return Err(e.into()),
            };
            made += u32::from(item.is_some());
        }
        if n < INGEST_BATCH as usize {
            return Ok(made);
        }
    }
}

// ----- who sees what ---------------------------------------------------------

/// Who may answer a request to see more of `to`'s data: the member, their
/// guardians when they are a child, or a household's adults.
async fn deciders(store: &Store, to: &str) -> Result<Vec<MemberId>, StoreError> {
    Ok(match Subject::parse(to) {
        Ok(Subject::Member(m)) => match store.members().get(&m).await? {
            Some(member) if member.role == Role::Child => {
                store.relations().guardians_of(&m).await?
            }
            Some(member) => vec![member.id],
            None => Vec::new(),
        },
        Ok(Subject::Household(h)) => store.relations().adults_of_household(&h).await?,
        Err(_) => Vec::new(),
    })
}

/// Is `viewer` an adult guardian of `child`?
async fn guards(store: &Store, viewer: &Member, child: &MemberId) -> Result<bool, StoreError> {
    Ok(viewer.role.is_adult() && store.relations().is_guardian_of(&viewer.id, child).await?)
}

/// May `viewer` see this item? The one feed visibility decision; the sharing
/// level of a milestone comes from `consent::level` (CLAUDE.md rule 4).
async fn visible(
    store: &Store,
    manifests: &HashMap<PluginId, Manifest>,
    viewer: &Member,
    row: &FeedRow,
) -> Result<bool, ApiError> {
    Ok(match row.kind {
        FeedKind::Milestone => {
            let Some(manifest) = row.plugin.as_ref().and_then(|p| manifests.get(p)) else {
                return Ok(false);
            };
            let access =
                consent::level(store, viewer, &Subject::Member(row.from.clone()), manifest).await?;
            access.level >= ConsentLevel::Summary
        }
        FeedKind::Note => {
            if row.from == viewer.id || row.to == "family" || row.to == viewer.id.as_str() {
                return Ok(true);
            }
            match Subject::parse(&row.to) {
                Ok(Subject::Household(h))
                    if store
                        .relations()
                        .households_of(&viewer.id)
                        .await?
                        .contains(&h) =>
                {
                    true
                }
                Ok(Subject::Member(child)) if guards(store, viewer, &child).await? => true,
                _ => guards(store, viewer, &row.from).await?,
            }
        }
        FeedKind::AskToSee => {
            row.from == viewer.id
                || deciders(store, &row.to).await?.contains(&viewer.id)
                || guards(store, viewer, &row.from).await?
        }
    })
}

// ----- reading -----------------------------------------------------------------

struct Names(HashMap<String, String>);

impl Names {
    async fn load(store: &Store) -> Result<Self, StoreError> {
        let mut map = HashMap::new();
        for m in store.members().list().await? {
            map.insert(m.id.to_string(), m.name);
        }
        for h in store.households().list().await? {
            map.insert(h.id.to_string(), h.name);
        }
        map.insert("family".to_owned(), "The family".to_owned());
        Ok(Self(map))
    }

    fn of(&self, id: &str) -> String {
        self.0.get(id).cloned().unwrap_or_default()
    }
}

/// The item as `schemas/feed-item.schema.json` has it, plus what the screen
/// needs beside it (names, whether the viewer cheered, whether they may
/// answer).
fn entry(
    row: &FeedRow,
    manifests: &HashMap<PluginId, Manifest>,
    names: &Names,
    cheers: &[MemberId],
    viewer: &Member,
    can_decide: bool,
) -> Value {
    let manifest = row.plugin.as_ref().and_then(|p| manifests.get(p));
    let plugin_name = manifest.map(|m| m.name.clone());
    let text = match row.kind {
        FeedKind::Milestone if row.data_class.is_sensitive() => {
            generic_milestone(manifest.map_or(PluginKind::General, PluginKind::of)).to_owned()
        }
        FeedKind::AskToSee => format!(
            "Asked to see {} at the {} level.",
            plugin_name
                .clone()
                .or_else(|| row.plugin.as_ref().map(ToString::to_string))
                .unwrap_or_default(),
            row.level.as_deref().unwrap_or("summary")
        ),
        _ => row.text.clone(),
    };
    let mut item = json!({
        "id": row.id,
        "kind": row.kind.as_str(),
        "from": row.from,
        "to": row.to,
        "text": text,
        "reactions": cheers.iter().map(|by| json!({ "by": by, "kind": "cheer" })).collect::<Vec<_>>(),
        "at": row.created_at.to_rfc3339(),
    });
    if let Some(p) = &row.plugin {
        item["plugin"] = json!(p);
    }
    if let Some(l) = &row.level {
        item["level"] = json!(l);
    }
    if let Some(s) = row.state {
        item["state"] = json!(s.as_str());
    }
    json!({
        "item": item,
        "from_name": names.of(row.from.as_str()),
        "to_name": names.of(&row.to),
        "plugin_name": plugin_name,
        "cheered_by_me": cheers.contains(&viewer.id),
        "can_decide": can_decide,
    })
}

/// One item as the viewer sees it, with its cheers.
async fn entry_for(state: &AppState, viewer: &Member, row: &FeedRow) -> Result<Value, ApiError> {
    let store = state.store();
    let manifests = manifests(state).await?;
    let names = Names::load(store).await?;
    let cheers = store
        .feed()
        .cheers(std::slice::from_ref(&row.id))
        .await?
        .remove(&row.id)
        .unwrap_or_default();
    let can_decide = row.state == Some(AskState::Pending)
        && deciders(store, &row.to).await?.contains(&viewer.id);
    Ok(entry(row, &manifests, &names, &cheers, viewer, can_decide))
}

/// The row if it exists and the viewer may see it; `404` otherwise.
async fn visible_row(state: &AppState, viewer: &Member, id: &str) -> Result<FeedRow, ApiError> {
    let store = state.store();
    let row = store.feed().get(id).await?.ok_or(ApiError::NotFound)?;
    if !visible(store, &manifests(state).await?, viewer, &row).await? {
        return Err(ApiError::NotFound);
    }
    Ok(row)
}

#[derive(Debug, Deserialize)]
struct ListQuery {
    before: Option<i64>,
    limit: Option<u32>,
}

async fn list(
    State(state): State<AppState>,
    current: CurrentSession,
    Query(q): Query<ListQuery>,
) -> Result<Json<Value>, ApiError> {
    let store = state.store();
    let viewer = &current.member;
    if let Err(e) = ingest_milestones(&state).await {
        tracing::warn!("feed: milestones not read this time: {e}");
    }
    let manifests = manifests(&state).await?;
    let names = Names::load(store).await?;
    let limit = q.limit.unwrap_or(PAGE).clamp(1, MAX_FEED_PAGE) as usize;
    let mut cursor = q.before;
    let mut shown: Vec<(FeedRow, bool)> = Vec::new();
    'pages: loop {
        let rows = store.feed().page(cursor, MAX_FEED_PAGE).await?;
        let exhausted = rows.len() < MAX_FEED_PAGE as usize;
        for row in rows {
            cursor = Some(row.seq);
            if visible(store, &manifests, viewer, &row).await? {
                let can_decide = row.state == Some(AskState::Pending)
                    && deciders(store, &row.to).await?.contains(&viewer.id);
                shown.push((row, can_decide));
                if shown.len() == limit {
                    break 'pages;
                }
            }
        }
        if exhausted {
            cursor = None;
            break;
        }
    }
    let ids: Vec<String> = shown.iter().map(|(r, _)| r.id.clone()).collect();
    let cheers = store.feed().cheers(&ids).await?;
    let entries: Vec<Value> = shown
        .iter()
        .map(|(row, can_decide)| {
            let by = cheers.get(&row.id).map_or(&[][..], Vec::as_slice);
            entry(row, &manifests, &names, by, viewer, *can_decide)
        })
        .collect();
    Ok(Json(json!({ "entries": entries, "next_before": cursor })))
}

// ----- notes and cheers --------------------------------------------------------

/// Who a note may go to: the other members and the households, by name.
async fn people(
    State(state): State<AppState>,
    current: CurrentSession,
) -> Result<Json<Value>, ApiError> {
    let store = state.store();
    let members: Vec<Value> = store
        .members()
        .list()
        .await?
        .into_iter()
        .filter(|m| m.id != current.member.id)
        .map(|m| json!({ "id": m.id, "name": m.name }))
        .collect();
    let households: Vec<Value> = store
        .households()
        .list()
        .await?
        .into_iter()
        .map(|h| json!({ "id": h.id, "name": h.name }))
        .collect();
    Ok(Json(
        json!({ "members": members, "households": households }),
    ))
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct NoteBody {
    /// A member id, a household id or `family`.
    to: String,
    text: String,
}

async fn send_note(
    State(state): State<AppState>,
    current: CurrentSession,
    JsonBody(body): JsonBody<NoteBody>,
) -> Result<(StatusCode, Json<Value>), ApiError> {
    let to = NoteTarget::parse(&body.to)?;
    let id = post_note(&state, &current.member.id, &to, &body.text).await?;
    let row = state
        .store()
        .feed()
        .get(id.as_str())
        .await?
        .ok_or(ApiError::Internal)?;
    let viewer = current.member;
    Ok((
        StatusCode::CREATED,
        Json(entry_for(&state, &viewer, &row).await?),
    ))
}

async fn cheer(
    State(state): State<AppState>,
    current: CurrentSession,
    Path(id): Path<String>,
) -> Result<Json<Value>, ApiError> {
    let viewer = &current.member;
    let row = visible_row(&state, viewer, &id).await?;
    if row.kind == FeedKind::AskToSee {
        return Err(invalid());
    }
    let added = state
        .store()
        .feed()
        .cheer(&row.id, &viewer.id, state.now())
        .await?;
    // The owner hears once, and not about their own cheer.
    if added && row.from != viewer.id {
        tell(
            &state,
            &row.from,
            format!("{} cheered you on", viewer.name),
            "Open the Feed to see it.",
        )
        .await;
    }
    Ok(Json(entry_for(&state, viewer, &row).await?))
}

async fn uncheer(
    State(state): State<AppState>,
    current: CurrentSession,
    Path(id): Path<String>,
) -> Result<Json<Value>, ApiError> {
    let viewer = &current.member;
    let row = visible_row(&state, viewer, &id).await?;
    state.store().feed().uncheer(&row.id, &viewer.id).await?;
    Ok(Json(entry_for(&state, viewer, &row).await?))
}

// ----- ask to see --------------------------------------------------------------

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct AskBody {
    /// A member id, or a household id for a household plugin.
    to: String,
    plugin: String,
    /// `summary` or `full`.
    level: String,
}

fn parse_ask_level(text: &str) -> Option<ConsentLevel> {
    match text {
        "summary" => Some(ConsentLevel::Summary),
        "full" => Some(ConsentLevel::Full),
        _ => None,
    }
}

/// A live plugin that is available to the family; `404` otherwise (the same
/// answer whoever uses it, so a request never shows what the owner uses).
async fn available_plugin(state: &AppState, plugin: &str) -> Result<Manifest, ApiError> {
    let id = PluginId::parse(plugin).map_err(|_| ApiError::NotFound)?;
    let manifest = manifests(state)
        .await?
        .remove(&id)
        .ok_or(ApiError::NotFound)?;
    if !state.store().enablement().is_available(&id).await? {
        return Err(ApiError::NotFound);
    }
    Ok(manifest)
}

async fn ask(
    State(state): State<AppState>,
    current: CurrentSession,
    JsonBody(body): JsonBody<AskBody>,
) -> Result<(StatusCode, Json<Value>), ApiError> {
    let store = state.store();
    let viewer = &current.member;
    let manifest = available_plugin(&state, &body.plugin).await?;
    let level = parse_ask_level(&body.level).ok_or_else(invalid)?;
    let subject = Subject::parse(&body.to).map_err(|_| invalid())?;
    match &subject {
        Subject::Member(m) => {
            if *m == viewer.id
                || manifest.scope == Scope::Household
                || store.members().get(m).await?.is_none()
            {
                return Err(invalid());
            }
        }
        Subject::Household(h) => {
            if manifest.scope == Scope::Member
                || store.households().get(h).await?.is_none()
                || store
                    .relations()
                    .is_adult_of_household(&viewer.id, h)
                    .await?
            {
                return Err(invalid());
            }
        }
    }
    // A fixed rule: a child never gets more than Summary of money. This says
    // nothing about what the owner uses.
    if viewer.role == Role::Child && is_money(&manifest) && level == ConsentLevel::Full {
        return Err(conflict("fixed_rule"));
    }
    if consent::level(store, viewer, &subject, &manifest)
        .await?
        .level
        >= level
    {
        return Err(conflict("already_allowed"));
    }
    let to = subject.to_string();
    if let Some(open) = store
        .feed()
        .pending_ask(&viewer.id, &to, &manifest.id)
        .await?
    {
        // Asking twice changes nothing: the same answer, no second notice.
        let open = if open.level.as_deref() == Some(level_str(level)) {
            open
        } else {
            return Err(conflict("already_asked"));
        };
        return Ok((
            StatusCode::OK,
            Json(entry_for(&state, viewer, &open).await?),
        ));
    }
    let id = new_feed_id()?;
    store
        .feed()
        .insert(&NewFeedItem {
            id: id.clone(),
            kind: FeedKind::AskToSee,
            from: viewer.id.clone(),
            to,
            plugin: Some(manifest.id.clone()),
            text: String::new(),
            level: Some(level_str(level).to_owned()),
            state: Some(AskState::Pending),
            data_class: DataClass::Personal,
            source_event: None,
            at: state.now(),
        })
        .await?;
    let row = store.feed().get(&id).await?.ok_or(ApiError::Internal)?;
    for d in deciders(store, &row.to).await? {
        tell(
            &state,
            &d,
            format!("{} asked to see more", viewer.name),
            "Open the Feed to answer.",
        )
        .await;
    }
    Ok((
        StatusCode::CREATED,
        Json(entry_for(&state, viewer, &row).await?),
    ))
}

/// The pending request this viewer may answer; `404` for anyone else.
async fn answerable(state: &AppState, viewer: &Member, id: &str) -> Result<FeedRow, ApiError> {
    let store = state.store();
    let row = store.feed().get(id).await?.ok_or(ApiError::NotFound)?;
    if row.kind != FeedKind::AskToSee || !deciders(store, &row.to).await?.contains(&viewer.id) {
        return Err(ApiError::NotFound);
    }
    if row.state != Some(AskState::Pending) {
        return Err(conflict("wrong_state"));
    }
    Ok(row)
}

async fn tell_requester(state: &AppState, row: &FeedRow, decider: &Member, approved: bool) {
    let what = if approved { "approved" } else { "declined" };
    tell(
        state,
        &row.from,
        format!("{} {what} your request", decider.name),
        "Open the Feed to see it.",
    )
    .await;
}

async fn approve(
    State(state): State<AppState>,
    current: CurrentSession,
    Path(id): Path<String>,
) -> Result<Json<Value>, ApiError> {
    let store = state.store();
    let viewer = &current.member;
    let row = answerable(&state, viewer, &id).await?;
    // Changing sharing is a sensitive action (DESIGN_SPEC section 3).
    require_recent_google(&state, &current)?;
    let plugin = row.plugin.clone().ok_or(ApiError::Internal)?;
    let manifest = available_plugin(&state, plugin.as_str()).await?;
    let level = row
        .level
        .as_deref()
        .and_then(parse_ask_level)
        .ok_or(ApiError::Internal)?;
    let subject = Subject::parse(&row.to).map_err(|_| ApiError::Internal)?;
    let requester = store
        .members()
        .get(&row.from)
        .await?
        .ok_or(ApiError::NotFound)?;
    // The same fixed rule the sharing screen has.
    if requester.role == Role::Child && is_money(&manifest) && level == ConsentLevel::Full {
        return Err(conflict("fixed_rule"));
    }
    let now = state.now();
    if !store
        .feed()
        .decide(&row.id, AskState::Approved, &viewer.id, now)
        .await?
    {
        return Err(conflict("wrong_state"));
    }
    set_level(
        &state,
        viewer,
        &subject,
        &manifest,
        &requester.id,
        level,
        now,
    )
    .await?;
    tell_requester(&state, &row, viewer, true).await;
    let row = store.feed().get(&row.id).await?.ok_or(ApiError::Internal)?;
    Ok(Json(entry_for(&state, viewer, &row).await?))
}

/// Gives `requester` `level` of `subject`'s data in the plugin, through the
/// consent store, never lowering a level they already have.
async fn set_level(
    state: &AppState,
    by: &Member,
    subject: &Subject,
    manifest: &Manifest,
    requester: &MemberId,
    level: ConsentLevel,
    now: Timestamp,
) -> Result<(), ApiError> {
    let store = state.store();
    let audience = Audience::Member(requester.clone());
    let current = store
        .consent()
        .for_plugin(subject, &manifest.id)
        .await?
        .into_iter()
        .find(|g| g.audience == audience)
        .map(|g| g.level);
    if current.is_some_and(|c| c >= level) {
        return Ok(());
    }
    store
        .consent()
        .set(subject, &manifest.id, &audience, level, &by.id, now)
        .await?;
    store
        .audit()
        .record(
            &NewAuditEntry {
                actor: Some(by.id.clone()),
                action: AuditAction::SharingChanged,
                via: Some(AuditVia::Owner),
                subject: subject.clone(),
                plugin: Some(manifest.id.clone()),
                detail: format!("{audience}={} (ask to see)", level_str(level)),
            },
            now,
        )
        .await?;
    Ok(())
}

async fn decline(
    State(state): State<AppState>,
    current: CurrentSession,
    Path(id): Path<String>,
) -> Result<Json<Value>, ApiError> {
    let store = state.store();
    let viewer = &current.member;
    let row = answerable(&state, viewer, &id).await?;
    if !store
        .feed()
        .decide(&row.id, AskState::Declined, &viewer.id, state.now())
        .await?
    {
        return Err(conflict("wrong_state"));
    }
    tell_requester(&state, &row, viewer, false).await;
    let row = store.feed().get(&row.id).await?.ok_or(ApiError::Internal)?;
    Ok(Json(entry_for(&state, viewer, &row).await?))
}

// ----- discovery ---------------------------------------------------------------

/// Plugins available to the family, with who has said they use each. Names
/// and nothing else: no level, no data, whatever the sharing level is.
async fn discovery(
    State(state): State<AppState>,
    current: CurrentSession,
) -> Result<Json<Value>, ApiError> {
    let store = state.store();
    let viewer = &current.member;
    let manifests = manifests(&state).await?;
    let available = store.enablement().available().await?;
    let names = Names::load(store).await?;
    let mut shown: HashMap<PluginId, Vec<MemberId>> = HashMap::new();
    for (member, plugin) in store.feed().discoverable().await? {
        let Some(manifest) = manifests.get(&plugin) else {
            continue;
        };
        // Turned off for them: the choice goes with it.
        if !is_on(store, manifest, &Subject::Member(member.clone())).await? {
            store
                .feed()
                .set_discoverable(&member, &plugin, false, state.now())
                .await?;
            continue;
        }
        shown.entry(plugin).or_default().push(member);
    }
    let mut ids: Vec<&PluginId> = manifests
        .keys()
        .filter(|id| available.contains(id))
        .collect();
    ids.sort();
    let mut plugins_out = Vec::new();
    for id in ids {
        let m = &manifests[id];
        let users = shown.get(id).map_or(&[][..], Vec::as_slice);
        let mine = users.contains(&viewer.id);
        plugins_out.push(json!({
            "id": m.id,
            "name": m.name,
            "family": m.family,
            "description": m.description,
            "on": is_on(store, m, &Subject::Member(viewer.id.clone())).await?,
            "discoverable": mine,
            "users": users
                .iter()
                .filter(|u| **u != viewer.id)
                .map(|u| json!({ "id": u, "name": names.of(u.as_str()) }))
                .collect::<Vec<_>>(),
        }));
    }
    Ok(Json(json!({ "plugins": plugins_out })))
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct DiscoverableBody {
    discoverable: bool,
}

async fn set_discoverable(
    State(state): State<AppState>,
    current: CurrentSession,
    Path(plugin): Path<String>,
    JsonBody(body): JsonBody<DiscoverableBody>,
) -> Result<Json<Value>, ApiError> {
    let store = state.store();
    let viewer = &current.member;
    // A child's use of a plugin is not announced to the family.
    if viewer.role == Role::Child {
        return Err(ApiError::Forbidden("adults_only"));
    }
    let manifest = available_plugin(&state, &plugin).await?;
    if body.discoverable && !is_on(store, &manifest, &Subject::Member(viewer.id.clone())).await? {
        return Err(conflict("not_on"));
    }
    store
        .feed()
        .set_discoverable(&viewer.id, &manifest.id, body.discoverable, state.now())
        .await?;
    Ok(Json(
        json!({ "plugin": manifest.id, "discoverable": body.discoverable }),
    ))
}
