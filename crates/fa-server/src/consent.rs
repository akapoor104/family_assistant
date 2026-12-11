//! Consent: the one place that decides how much of a subject's data in a
//! plugin a viewer may see (WP-2.3; DESIGN_SPEC section 5, ARCHITECTURE
//! section 6, CLAUDE.md rule 4).
//!
//! [`level`] answers "what may viewer V see of subject S in plugin P". Every
//! plugin route, the files routes, the bus filter, `peer` and the Family view
//! ask it, and nothing else decides it. The rules, in order:
//!
//! 1. **Off is Private.** The plugin must be on for the subject
//!    (`enablement::is_on`, WP-2.2), or the answer is Private (`404`).
//! 2. **Owners see everything.** A member sees their own data at Full; a
//!    household's adults own its data jointly and see it at Full. No audit.
//! 3. **Guardians always see their child's data** at Full. Fixed: no grant
//!    can lower it. Audited.
//! 4. **Delegates** (an active grant for this plugin, DECISIONS 124) see and
//!    act at Full. Audited.
//! 5. **Explicit levels** the owner set: the most specific audience that
//!    includes the viewer decides (member, then household, then `parents` or
//!    `grandparents`, then `adults`, then `everyone`); several at the same
//!    tier give the highest of them.
//! 6. **Defaults** (DESIGN_SPEC section 5) when no explicit level includes
//!    the viewer.
//! 7. **Money for children.** A child viewer never gets more than Summary of
//!    a money plugin ([`is_money`]), and that summary is reduced to status
//!    words ([`status_words_only`]). Fixed: applied last, after any grant.
//!
//! Per-item private records stay hidden from everyone but owners and
//! guardians: other viewers' calls run with [`Visibility::OthersView`]
//! ([`Access::visibility`], DECISIONS 78).

use fa_contract::{Category, Manifest, Scope};
use fa_core::{Audience, ConsentLevel, Group, Role, Subject};
use fa_host::{CallContext, PeerError, PeerRequest, Registry, Viewer};
use fa_store::{
    AuditAction, AuditVia, Generation, Member, NewAuditEntry, Store, StoreError, Visibility,
};
use serde_json::{Value, json};

use crate::enablement::{is_money, is_on};
use crate::{ApiError, AppState};

/// What kind of data a plugin holds, for the defaults.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum PluginKind {
    /// Money (DECISIONS 146's reading; may include other sensitive plugins).
    Money,
    /// Health (`family = "health"`).
    Health,
    /// Everything else: events, shopping, career, home, vehicles.
    General,
}

impl PluginKind {
    pub(crate) fn of(manifest: &Manifest) -> Self {
        match manifest.category {
            Some(Category::Money) => return Self::Money,
            Some(Category::Health) => return Self::Health,
            Some(Category::General) => return Self::General,
            None => {}
        }
        if manifest.family == "health" {
            Self::Health
        } else if is_money(manifest) {
            Self::Money
        } else {
            Self::General
        }
    }

    pub(crate) fn as_str(self) -> &'static str {
        match self {
            Self::Money => "money",
            Self::Health => "health",
            Self::General => "general",
        }
    }

    /// Money and health default to Private for adults (DESIGN_SPEC 5).
    fn private_by_default(self) -> bool {
        matches!(self, Self::Money | Self::Health)
    }
}

/// Why the viewer gets the level they get.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Basis {
    /// Plugin off for the subject, or the subject is unknown.
    Off,
    /// The viewer is the subject.
    Owner,
    /// The viewer is an adult of the subject household.
    HouseholdAdult,
    /// The viewer is a guardian of the subject child (fixed rule).
    Guardian,
    /// The viewer holds a delegate grant for this plugin.
    Delegate,
    /// A level the owner set.
    Grant,
    /// A default level.
    Default,
}

impl Basis {
    pub(crate) fn as_str(self) -> &'static str {
        match self {
            Self::Off => "off",
            Self::Owner => "owner",
            Self::HouseholdAdult => "household_adult",
            Self::Guardian => "guardian",
            Self::Delegate => "delegate",
            Self::Grant => "grant",
            Self::Default => "default",
        }
    }
}

/// The decision for one viewer, subject and plugin.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Access {
    /// How much the viewer sees.
    pub level: ConsentLevel,
    /// Why.
    pub basis: Basis,
    /// A child viewer and a money plugin: the summary keeps status words
    /// only (fixed rule).
    pub status_words_only: bool,
}

impl Access {
    const OFF: Self = Self {
        level: ConsentLevel::Private,
        basis: Basis::Off,
        status_words_only: false,
    };

    fn full(basis: Basis) -> Self {
        Self {
            level: ConsentLevel::Full,
            basis,
            status_words_only: false,
        }
    }

    /// Private records are visible only to owners (the subject, a household
    /// adult for household data) and guardians.
    pub(crate) fn visibility(&self) -> Visibility {
        match self.basis {
            Basis::Owner | Basis::HouseholdAdult | Basis::Guardian => Visibility::Owner,
            _ => Visibility::OthersView,
        }
    }

    /// ARCHITECTURE 5.2: the subject, an adult of the subject household, a
    /// guardian, or a delegate for this plugin may act. A Full grant lets a
    /// viewer look, not act.
    pub(crate) fn may_act(&self) -> bool {
        matches!(
            self.basis,
            Basis::Owner | Basis::HouseholdAdult | Basis::Guardian | Basis::Delegate
        )
    }

    /// How a Full view or an action is written to the audit log; `None` when
    /// the viewer is the owner (nothing to log) or sees nothing.
    pub(crate) fn audit_via(&self) -> Option<AuditVia> {
        match self.basis {
            Basis::Guardian => Some(AuditVia::Guardian),
            Basis::Delegate => Some(AuditVia::Delegate),
            Basis::Grant => Some(AuditVia::Grant),
            Basis::Default => Some(AuditVia::Default),
            Basis::Off | Basis::Owner | Basis::HouseholdAdult => None,
        }
    }
}

/// Is `member` a parent? An adult whose generation an admin set to
/// `parent`; when it is not set, an adult who is the guardian of at least
/// one child (DECISIONS 197).
pub(crate) async fn is_parent(store: &Store, member: &Member) -> Result<bool, StoreError> {
    if !member.role.is_adult() {
        return Ok(false);
    }
    if let Some(g) = member.generation {
        return Ok(g == Generation::Parent);
    }
    Ok(!store.relations().children_of(&member.id).await?.is_empty())
}

/// Is `member` a grandparent? An adult whose generation an admin set to
/// `grandparent`; when it is not set, an adult who is no one's guardian and
/// shares no household with a child (DECISIONS 197).
pub(crate) async fn is_grandparent(store: &Store, member: &Member) -> Result<bool, StoreError> {
    if !member.role.is_adult() {
        return Ok(false);
    }
    if let Some(g) = member.generation {
        return Ok(g == Generation::Grandparent);
    }
    if !store.relations().children_of(&member.id).await?.is_empty() {
        return Ok(false);
    }
    for h in store.relations().households_of(&member.id).await? {
        for id in store.households().members(&h).await? {
            if let Some(m) = store.members().get(&id).await?
                && m.role == Role::Child
            {
                return Ok(false);
            }
        }
    }
    Ok(true)
}

/// How specific an audience is for this viewer: 0 (a member) to 4
/// (`everyone`); `None` when it does not include the viewer.
async fn tier(
    store: &Store,
    viewer: &Member,
    audience: &Audience,
) -> Result<Option<u8>, StoreError> {
    Ok(match audience {
        Audience::Member(id) => (*id == viewer.id).then_some(0),
        Audience::Household(h) => store
            .relations()
            .households_of(&viewer.id)
            .await?
            .contains(h)
            .then_some(1),
        Audience::Group(Group::Parents) => is_parent(store, viewer).await?.then_some(2),
        Audience::Group(Group::Grandparents) => is_grandparent(store, viewer).await?.then_some(2),
        Audience::Group(Group::Adults) => viewer.role.is_adult().then_some(3),
        Audience::Everyone => Some(4),
    })
}

/// The level from the owner's explicit grants: the most specific audience
/// that includes the viewer, the highest level at that tier.
async fn granted(
    store: &Store,
    viewer: &Member,
    subject: &Subject,
    manifest: &Manifest,
) -> Result<Option<ConsentLevel>, StoreError> {
    let mut best: Option<(u8, ConsentLevel)> = None;
    for g in store.consent().for_plugin(subject, &manifest.id).await? {
        let Some(t) = tier(store, viewer, &g.audience).await? else {
            continue;
        };
        best = match best {
            Some((bt, bl)) if bt < t || (bt == t && bl >= g.level) => Some((bt, bl)),
            _ => Some((t, g.level)),
        };
    }
    Ok(best.map(|(_, level)| level))
}

/// DESIGN_SPEC section 5's defaults, for a viewer who is not an owner,
/// guardian or delegate and whom no explicit level includes.
async fn default_level(
    store: &Store,
    viewer: &Member,
    subject: &Subject,
    manifest: &Manifest,
) -> Result<ConsentLevel, StoreError> {
    let kind = PluginKind::of(manifest);
    Ok(match subject {
        Subject::Member(id) => {
            let Some(owner) = store.members().get(id).await? else {
                return Ok(ConsentLevel::Private);
            };
            if owner.role == Role::Child {
                // Full to guardians (fixed, above), Summary to grandparents.
                if is_grandparent(store, viewer).await? {
                    ConsentLevel::Summary
                } else {
                    ConsentLevel::Private
                }
            } else if kind.private_by_default() {
                // Adult money and health; a grandparent's health is only
                // *suggested* as Summary to parents, so Private until they
                // confirm it (DECISIONS 198).
                ConsentLevel::Private
            } else if viewer.role.is_adult()
                && store.relations().share_household(&viewer.id, id).await?
            {
                ConsentLevel::Full
            } else {
                ConsentLevel::Summary
            }
        }
        Subject::Household(h) => {
            if kind.private_by_default() {
                ConsentLevel::Private
            } else if store
                .relations()
                .households_of(&viewer.id)
                .await?
                .contains(h)
            {
                // Its children (its adults are owners, above).
                ConsentLevel::Summary
            } else {
                ConsentLevel::Private
            }
        }
    })
}

/// What `viewer` may see of `subject`'s data in the plugin `manifest`. The
/// only consent decision in the system; see the module documentation.
pub(crate) async fn level(
    store: &Store,
    viewer: &Member,
    subject: &Subject,
    manifest: &Manifest,
) -> Result<Access, StoreError> {
    if !is_on(store, manifest, subject).await? {
        return Ok(Access::OFF);
    }
    let access = match subject {
        Subject::Member(id) if *id == viewer.id => return Ok(Access::full(Basis::Owner)),
        Subject::Household(h)
            if store
                .relations()
                .is_adult_of_household(&viewer.id, h)
                .await? =>
        {
            return Ok(Access::full(Basis::HouseholdAdult));
        }
        Subject::Member(id)
            if viewer.role.is_adult()
                && store.relations().is_guardian_of(&viewer.id, id).await? =>
        {
            Access::full(Basis::Guardian)
        }
        Subject::Member(id)
            if viewer.role.is_adult()
                && store
                    .relations()
                    .has_delegate_grant(id, &viewer.id, &manifest.id)
                    .await? =>
        {
            Access::full(Basis::Delegate)
        }
        _ => match granted(store, viewer, subject, manifest).await? {
            Some(level) => Access {
                level,
                basis: Basis::Grant,
                status_words_only: false,
            },
            None => Access {
                level: default_level(store, viewer, subject, manifest).await?,
                basis: Basis::Default,
                status_words_only: false,
            },
        },
    };
    // Fixed: a child never sees a money plugin above Summary, and its
    // Summary is status words only.
    if viewer.role == Role::Child && is_money(manifest) {
        return Ok(Access {
            level: access.level.min(ConsentLevel::Summary),
            status_words_only: true,
            ..access
        });
    }
    Ok(access)
}

/// What a hub display of `household` may show of `subject`'s data in the
/// plugin `manifest` (WP-6.2, DECISIONS 760 to 763). A display is no member:
/// only what an owner shared with the household itself, or with everyone,
/// reaches it, plus the display's own household's data in a plugin that is
/// not money or health. The answer never goes above Summary, never has an
/// owner basis (so private records stay hidden) and a money plugin's card is
/// reduced to status words.
pub(crate) async fn hub_level(
    store: &Store,
    household: &fa_core::HouseholdId,
    subject: &Subject,
    manifest: &Manifest,
) -> Result<Access, StoreError> {
    if !is_on(store, manifest, subject).await? {
        return Ok(Access::OFF);
    }
    let mut best: Option<(u8, ConsentLevel)> = None;
    for g in store.consent().for_plugin(subject, &manifest.id).await? {
        let t = match &g.audience {
            Audience::Household(h) if h == household => 1,
            Audience::Everyone => 4,
            _ => continue,
        };
        best = match best {
            Some((bt, bl)) if bt < t || (bt == t && bl >= g.level) => Some((bt, bl)),
            _ => Some((t, g.level)),
        };
    }
    let kind = PluginKind::of(manifest);
    let (level, basis) = match best {
        Some((_, level)) => (level, Basis::Grant),
        None if matches!(subject, Subject::Household(h) if h == household)
            && !kind.private_by_default() =>
        {
            (ConsentLevel::Summary, Basis::Default)
        }
        None => (ConsentLevel::Private, Basis::Default),
    };
    if level == ConsentLevel::Private {
        return Ok(Access::OFF);
    }
    Ok(Access {
        level: level.min(ConsentLevel::Summary),
        basis,
        status_words_only: kind == PluginKind::Money,
    })
}

/// The fixed money rule for a child: the card keeps its `status` and gets a
/// fixed status word for a headline; the plugin's headline and every metric
/// are dropped, so no amount or count can reach the child (DECISIONS 199).
pub(crate) fn status_words_only(card: &Value) -> Value {
    let status = card
        .get("status")
        .and_then(Value::as_str)
        .filter(|s| matches!(*s, "ok" | "attention" | "urgent"))
        .unwrap_or("none");
    let headline = match status {
        "ok" => "On track",
        "attention" => "Needs a look",
        "urgent" => "Needs attention now",
        _ => "Nothing to show",
    };
    json!({ "status": status, "headline": headline })
}

/// Applies [`status_words_only`] when the access asks for it.
pub(crate) fn shape_summary(access: &Access, card: Value) -> Value {
    if access.status_words_only {
        status_words_only(&card)
    } else {
        card
    }
}

/// Writes an audit entry for `access` if it is one that is logged (a Full
/// view or an action by anyone but the owner). Errors refuse the request:
/// an unlogged view of someone else's data must not happen.
pub(crate) async fn audit(
    state: &AppState,
    actor: &Member,
    access: &Access,
    action: AuditAction,
    subject: &Subject,
    manifest: &Manifest,
    detail: &str,
) -> Result<(), ApiError> {
    let Some(via) = access.audit_via() else {
        return Ok(());
    };
    state
        .store()
        .audit()
        .record(
            &NewAuditEntry {
                actor: Some(actor.id.clone()),
                action,
                via: Some(via),
                subject: subject.clone(),
                plugin: Some(manifest.id.clone()),
                detail: detail.to_owned(),
            },
            state.now(),
        )
        .await?;
    Ok(())
}

/// May an event owned by `owner` reach `subscriber` running for `run_for`?
/// The subscriber must be on for the owner, and for a cross-member delivery
/// (the subject it runs for differs from the owner) the member it runs for
/// must have Full consent for the owner's data in that plugin. Deliveries
/// always run for the event's owner today (DECISIONS 137), so the second
/// part never refuses one; it holds the rule for the day they do not
/// (DECISIONS 203).
pub(crate) async fn delivery_allowed(
    store: &Store,
    subscriber: &Manifest,
    owner: &Subject,
    run_for: &Subject,
) -> Result<bool, StoreError> {
    if !is_on(store, subscriber, owner).await? {
        return Ok(false);
    }
    if run_for == owner {
        return Ok(true);
    }
    let Subject::Member(id) = run_for else {
        return Ok(false);
    };
    let Some(member) = store.members().get(id).await? else {
        return Ok(false);
    };
    Ok(level(store, &member, owner, subscriber).await?.level == ConsentLevel::Full)
}

/// The subjects a delivery of an event owned by `owner` runs `subscriber`
/// for; empty means the event is refused. Usually the owner itself, if the
/// plugin is on for it ([`delivery_allowed`]). A household-owned event that
/// reaches a member-scope subscriber runs once for each adult of that
/// household who has the plugin on: household data is owned jointly by its
/// adults (DESIGN_SPEC section 2), so a household birthday plan reaches each
/// adult's `shopper` (DECISIONS 463, 882).
pub(crate) async fn delivery_subjects(
    store: &Store,
    subscriber: &Manifest,
    owner: &Subject,
) -> Result<Vec<Subject>, StoreError> {
    if let (Scope::Member, Subject::Household(household)) = (&subscriber.scope, owner) {
        let mut out = Vec::new();
        for adult in store.relations().adults_of_household(household).await? {
            let run_for = Subject::Member(adult);
            if is_on(store, subscriber, &run_for).await? {
                out.push(run_for);
            }
        }
        return Ok(out);
    }
    Ok(
        if delivery_allowed(store, subscriber, owner, owner).await? {
            vec![owner.clone()]
        } else {
            Vec::new()
        },
    )
}

/// Answers a plugin's `peer.summary` (ARCHITECTURE section 4): the peer's
/// summary for the calling plugin's subject, if the peer is live, on for the
/// subject, and the calling context's viewer may see at least its Summary.
/// The system (events, schedules) acts for the subject itself. Anything not
/// allowed is `None`, as the contract says; a failing peer is `unavailable`.
/// The manifest listing was checked by the host before this is asked.
pub(crate) async fn peer_summary(
    store: &Store,
    registry: &Registry,
    request: &PeerRequest,
) -> Result<Option<Value>, PeerError> {
    let Some(active) = registry.active(&request.peer).await else {
        return Ok(None);
    };
    let manifest = active.manifest();
    let decided = match &request.viewer {
        Viewer::Member { id, .. } => match store.members().get(id).await {
            Ok(Some(member)) => level(store, &member, &request.subject, manifest).await,
            Ok(None) => Ok(Access::OFF),
            Err(e) => Err(e),
        },
        Viewer::System => is_on(store, manifest, &request.subject).await.map(|on| {
            if on {
                Access::full(Basis::Owner)
            } else {
                Access::OFF
            }
        }),
        // A display reads what the hub page may show, nothing more.
        Viewer::Display { household } => {
            hub_level(store, household, &request.subject, manifest).await
        }
    };
    let access = decided.map_err(|e| {
        tracing::error!(error = %e, "could not decide a peer summary");
        PeerError::Unavailable
    })?;
    if access.level == ConsentLevel::Private {
        return Ok(None);
    }
    let ctx = CallContext {
        viewer: request.viewer.clone(),
        subject: request.subject.clone(),
        visibility: access.visibility(),
        now: request.now,
        timezone: request.timezone.clone(),
    };
    match registry.runtime().peer_summary(&active, &ctx).await {
        Ok(card) => Ok(Some(shape_summary(&access, card))),
        Err(e) => {
            tracing::info!(caller = %request.caller, peer = %request.peer, error = %e, "peer summary failed");
            Err(PeerError::Unavailable)
        }
    }
}

/// Who may change the sharing of `subject` and read its audit log: the
/// member themselves if adult, a guardian for a child, an adult of a
/// household. `404` when the viewer has no relation (DECISIONS 75), `403`
/// when they belong but may not decide.
pub(crate) async fn may_manage(
    store: &Store,
    viewer: &Member,
    subject: &Subject,
) -> Result<(), ApiError> {
    match subject {
        Subject::Member(id) if *id == viewer.id => {
            if viewer.role.is_adult() {
                Ok(())
            } else {
                Err(ApiError::Forbidden("guardian_only"))
            }
        }
        Subject::Member(id) => {
            if viewer.role.is_adult() && store.relations().is_guardian_of(&viewer.id, id).await? {
                Ok(())
            } else {
                Err(ApiError::NotFound)
            }
        }
        Subject::Household(h) => {
            if store
                .relations()
                .is_adult_of_household(&viewer.id, h)
                .await?
            {
                Ok(())
            } else if store
                .relations()
                .households_of(&viewer.id)
                .await?
                .contains(h)
            {
                Err(ApiError::Forbidden("adults_only"))
            } else {
                Err(ApiError::NotFound)
            }
        }
    }
}

/// May `viewer` read `subject`'s audit log? Owners (a child too), a
/// household's adults, a child's guardians.
pub(crate) async fn may_read_audit(
    store: &Store,
    viewer: &Member,
    subject: &Subject,
) -> Result<bool, StoreError> {
    Ok(match subject {
        Subject::Member(id) if *id == viewer.id => true,
        Subject::Member(id) => {
            viewer.role.is_adult() && store.relations().is_guardian_of(&viewer.id, id).await?
        }
        Subject::Household(h) => {
            store
                .relations()
                .is_adult_of_household(&viewer.id, h)
                .await?
        }
    })
}

#[cfg(test)]
mod tests;
