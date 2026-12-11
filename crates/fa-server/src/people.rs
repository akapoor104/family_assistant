//! Members, households and guardian links (WP-2.1).
//!
//! | Route | Who | Does |
//! |---|---|---|
//! | `GET /api/members` | any member | Admins: everyone. Others: themselves and their children |
//! | `POST /api/members` | admin | Invites: adds a member (an adult with an email for the allow-list, or a child without one) |
//! | `POST /api/members/{id}/role` | admin | Admin or adult (a child profile keeps its role) |
//! | `POST /api/members/{id}/mode` | self; a child's guardian | Sets the interface mode |
//! | `POST /api/members/{id}/pin-allowed` | admin | Lets an adult use a PIN on enrolled devices |
//! | `POST /api/members/{id}/pin` | a child's guardian; an adult for themselves | Sets the PIN |
//! | `POST /api/members/{id}/unlock` | a child's guardian; an admin for adults | Unlocks a PIN profile |
//! | `POST /api/members/{id}/guardians`, `DELETE .../{guardian}` | admin | Links or unlinks a guardian |
//! | `GET /api/households` | any member | Admins: all. Others: their own |
//! | `POST /api/households`, `.../{id}/rename`, `.../{id}/members`, `DELETE .../{id}/members/{member}` | admin | Households and membership |
//!
//! Rules that hold throughout:
//!
//! - A member the viewer may not see (not themselves, not their child, and the
//!   viewer is not an admin) answers `404`, the same as one that does not
//!   exist (DECISIONS 75).
//! - Admin changes need a session that began with Google sign-in: a PIN session
//!   may look but not change (DECISIONS 116).
//! - Setting a PIN for an adult needs a Google sign-in within the last
//!   [`RECENT_GOOGLE_SIGN_IN`].

use axum::extract::{FromRequest, Path, Request, State};
use axum::http::StatusCode;
use axum::routing::{delete, get, post};
use axum::{Json, Router};
use fa_core::{HouseholdId, MemberId, Mode, Role};
use fa_store::{Generation, Member, NewMember, StoreError};
use serde::Deserialize;
use serde::de::DeserializeOwned;
use serde_json::{Value, json};

use crate::bootstrap::new_member_id;
use crate::{ApiError, AppState, CurrentSession, pin};

/// How recent a Google sign-in must be for sensitive changes.
pub(crate) const RECENT_GOOGLE_SIGN_IN: chrono::Duration = chrono::Duration::minutes(15);
/// Wrong PINs before a profile locks.
pub(crate) const MAX_PIN_ATTEMPTS: u32 = 5;
const MAX_NAME_CHARS: usize = 80;

pub(crate) fn routes() -> Router<AppState> {
    Router::new()
        .route("/members", get(list_members).post(invite))
        .route("/members/{id}/role", post(set_role))
        .route("/members/{id}/mode", post(set_mode))
        .route("/members/{id}/generation", post(set_generation))
        .route("/members/{id}/pin-allowed", post(set_pin_allowed))
        .route("/members/{id}/pin", post(set_pin))
        .route("/members/{id}/unlock", post(unlock))
        .route("/members/{id}/guardians", post(link_guardian))
        .route(
            "/members/{id}/guardians/{guardian}",
            delete(unlink_guardian),
        )
        .route("/households", get(list_households).post(create_household))
        .route("/households/{id}/rename", post(rename_household))
        .route("/households/{id}/members", post(add_to_household))
        .route(
            "/households/{id}/members/{member}",
            delete(remove_from_household),
        )
}

// ---------------------------------------------------------------- helpers

/// A JSON body whose problems answer `400 {"error":"invalid"}` like every
/// other error, instead of axum's plain-text rejection.
pub(crate) struct JsonBody<T>(pub T);

impl<S: Send + Sync, T: DeserializeOwned> FromRequest<S> for JsonBody<T> {
    type Rejection = ApiError;

    async fn from_request(req: Request, state: &S) -> Result<Self, ApiError> {
        Json::<T>::from_request(req, state)
            .await
            .map(|Json(v)| Self(v))
            .map_err(|_| invalid())
    }
}

pub(crate) fn invalid() -> ApiError {
    ApiError::Status(StatusCode::BAD_REQUEST, "invalid")
}

pub(crate) fn conflict(code: &'static str) -> ApiError {
    ApiError::Status(StatusCode::CONFLICT, code)
}

/// `prefix` followed by 16 random hex digits.
pub(crate) fn new_id(prefix: &str) -> Result<String, ApiError> {
    let mut bytes = [0u8; 8];
    getrandom::fill(&mut bytes).map_err(|_| ApiError::Internal)?;
    let body: String = bytes.iter().map(|b| format!("{b:02x}")).collect();
    Ok(format!("{prefix}{body}"))
}

/// The viewer is an admin. For reads.
pub(crate) fn require_admin(current: &CurrentSession) -> Result<(), ApiError> {
    if current.member.role == Role::Admin {
        Ok(())
    } else {
        Err(ApiError::Forbidden("not_admin"))
    }
}

/// The viewer is an admin and the session began with Google sign-in. For
/// changes: an admin's PIN session (allowed on enrolled devices) is read-only.
pub(crate) fn require_admin_change(current: &CurrentSession) -> Result<(), ApiError> {
    require_admin(current)?;
    if current.session.google_auth_at.is_none() {
        return Err(ApiError::Forbidden("google_sign_in_required"));
    }
    Ok(())
}

/// A Google sign-in within [`RECENT_GOOGLE_SIGN_IN`]; a PIN session never has one.
pub(crate) fn require_recent_google(
    state: &AppState,
    current: &CurrentSession,
) -> Result<(), ApiError> {
    if current.google_auth_within(state.now(), RECENT_GOOGLE_SIGN_IN) {
        Ok(())
    } else {
        Err(ApiError::Forbidden("recent_sign_in_required"))
    }
}

fn clean_name(name: &str) -> Result<String, ApiError> {
    let name = name.trim();
    let chars = name.chars().count();
    if chars == 0 || chars > MAX_NAME_CHARS || name.chars().any(char::is_control) {
        return Err(invalid());
    }
    Ok(name.to_owned())
}

fn valid_email(email: &str) -> bool {
    let email = email.trim();
    let Some((local, domain)) = email.split_once('@') else {
        return false;
    };
    email.len() <= 254
        && !local.is_empty()
        && domain.contains('.')
        && !domain.contains('@')
        && !domain.starts_with('.')
        && !domain.ends_with('.')
        && !email.chars().any(|c| c.is_whitespace() || c.is_control())
}

/// May `viewer` see `target` at all? Themselves, admins, and a child's guardians.
async fn can_see(state: &AppState, viewer: &Member, target: &Member) -> Result<bool, ApiError> {
    Ok(viewer.id == target.id
        || viewer.role == Role::Admin
        || state
            .store()
            .relations()
            .is_guardian_of(&viewer.id, &target.id)
            .await?)
}

/// The member named in the path, or `404` if absent or not visible to the viewer.
async fn load_visible(
    state: &AppState,
    current: &CurrentSession,
    id: &str,
) -> Result<Member, ApiError> {
    let id = MemberId::parse(id).map_err(|_| ApiError::NotFound)?;
    let member = state
        .store()
        .members()
        .get(&id)
        .await?
        .ok_or(ApiError::NotFound)?;
    if can_see(state, &current.member, &member).await? {
        Ok(member)
    } else {
        Err(ApiError::NotFound)
    }
}

async fn member_json(state: &AppState, viewer: &Member, m: &Member) -> Result<Value, ApiError> {
    let store = state.store();
    let pin = store.pins().get(&m.id).await?;
    let guardians = store.relations().guardians_of(&m.id).await?;
    let households = store.relations().households_of(&m.id).await?;
    let mut v = json!({
        "id": m.id,
        "name": m.name,
        "role": m.role,
        "mode": m.mode,
        "birth_year": m.birth_year,
        "generation": m.generation.map(Generation::as_str),
        "guardians": guardians,
        "households": households,
        "pin": { "allowed": pin.allowed, "set": m.pin_hash.is_some(), "locked": pin.locked },
    });
    // Emails are for the people who manage the allow-list.
    if viewer.role == Role::Admin {
        v["email"] = json!(m.email);
    }
    Ok(v)
}

fn store_error(e: StoreError) -> ApiError {
    match e {
        StoreError::Conflict(_) => conflict("conflict"),
        StoreError::NotFound => ApiError::NotFound,
        StoreError::Invalid(_) => invalid(),
        other => other.into(),
    }
}

// ---------------------------------------------------------------- members

async fn list_members(
    State(state): State<AppState>,
    current: CurrentSession,
) -> Result<Json<Value>, ApiError> {
    let store = state.store();
    let members = if current.member.role == Role::Admin {
        store.members().list().await?
    } else {
        let mut ids = store.relations().children_of(&current.member.id).await?;
        ids.insert(0, current.member.id.clone());
        let mut found = Vec::new();
        for id in ids {
            found.extend(store.members().get(&id).await?);
        }
        found
    };
    let mut out = Vec::with_capacity(members.len());
    for m in &members {
        out.push(member_json(&state, &current.member, m).await?);
    }
    Ok(Json(json!({ "members": out })))
}

#[derive(Debug, Deserialize)]
struct Invite {
    name: String,
    role: Role,
    email: Option<String>,
    mode: Option<Mode>,
    birth_year: Option<i32>,
    /// Parent, grandparent, child or other (DECISIONS 197).
    generation: Option<String>,
    /// For a child: the adults to link as guardians.
    #[serde(default)]
    guardians: Vec<MemberId>,
}

async fn invite(
    State(state): State<AppState>,
    current: CurrentSession,
    JsonBody(body): JsonBody<Invite>,
) -> Result<(StatusCode, Json<Value>), ApiError> {
    require_admin_change(&current)?;
    let store = state.store();
    let name = clean_name(&body.name)?;
    if body.birth_year.is_some_and(|y| !(1900..=2100).contains(&y)) {
        return Err(invalid());
    }
    let (email, default_mode) = match body.role {
        // Children sign in with a PIN, so they have no email. A child can
        // never be an admin: the role is simply not offered.
        Role::Child => {
            if body.email.is_some() {
                return Err(invalid());
            }
            (None, Mode::Kid)
        }
        Role::Admin | Role::Adult => {
            let email = body.email.ok_or_else(invalid)?;
            if !valid_email(&email) {
                return Err(invalid());
            }
            if !body.guardians.is_empty() {
                return Err(invalid());
            }
            (Some(email), Mode::Standard)
        }
    };
    for guardian in &body.guardians {
        match store.members().get(guardian).await? {
            Some(g) if g.role.is_adult() => {}
            _ => return Err(invalid()),
        }
    }
    let generation = parse_generation(body.role, body.generation.as_deref())?;
    let now = state.now();
    let member = store
        .members()
        .insert(
            NewMember {
                id: new_member_id()?,
                name,
                role: body.role,
                mode: body.mode.unwrap_or(default_mode),
                birth_year: body.birth_year,
                email,
            },
            now,
        )
        .await
        .map_err(store_error)?;
    for guardian in &body.guardians {
        store
            .relations()
            .link_guardian(guardian, &member.id, now)
            .await
            .map_err(store_error)?;
    }
    let member = if generation.is_some() {
        store
            .members()
            .set_generation(&member.id, generation, now)
            .await?;
        store
            .members()
            .get(&member.id)
            .await?
            .ok_or(ApiError::Internal)?
    } else {
        member
    };
    tracing::info!(member = %member.id, role = ?member.role, "member added");
    let json = member_json(&state, &current.member, &member).await?;
    Ok((StatusCode::CREATED, Json(json)))
}

#[derive(Debug, Deserialize)]
struct RoleBody {
    role: Role,
}

/// A generation that fits the role: `child` for a child profile, any other
/// for an adult; `None` for not set.
fn parse_generation(role: Role, text: Option<&str>) -> Result<Option<Generation>, ApiError> {
    let Some(text) = text else {
        return Ok(None);
    };
    let g = Generation::parse(text).ok_or_else(invalid)?;
    if (role == Role::Child) != (g == Generation::Child) {
        return Err(invalid());
    }
    Ok(Some(g))
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct GenerationBody {
    /// `null` clears it, so the guess from guardian links applies again.
    generation: Option<String>,
}

/// Sets or clears a member's generation (admins). It decides who is in the
/// `parents` and `grandparents` sharing audiences.
async fn set_generation(
    State(state): State<AppState>,
    current: CurrentSession,
    Path(id): Path<String>,
    JsonBody(body): JsonBody<GenerationBody>,
) -> Result<Json<Value>, ApiError> {
    require_admin_change(&current)?;
    let target = load_visible(&state, &current, &id).await?;
    let generation = parse_generation(target.role, body.generation.as_deref())?;
    state
        .store()
        .members()
        .set_generation(&target.id, generation, state.now())
        .await?;
    tracing::info!(member = %target.id, "generation changed");
    let target = load_visible(&state, &current, &id).await?;
    Ok(Json(member_json(&state, &current.member, &target).await?))
}

async fn set_role(
    State(state): State<AppState>,
    current: CurrentSession,
    Path(id): Path<String>,
    JsonBody(body): JsonBody<RoleBody>,
) -> Result<Json<Value>, ApiError> {
    require_admin_change(&current)?;
    let target = load_visible(&state, &current, &id).await?;
    // Child profiles keep their role; adults never become children.
    if target.role == Role::Child || body.role == Role::Child {
        return Err(invalid());
    }
    let store = state.store();
    if target.role == Role::Admin && body.role != Role::Admin {
        let admins = store
            .members()
            .list()
            .await?
            .iter()
            .filter(|m| m.role == Role::Admin)
            .count();
        if admins <= 1 {
            return Err(conflict("last_admin"));
        }
    }
    store
        .members()
        .set_role(&target.id, body.role, state.now())
        .await?;
    tracing::info!(member = %target.id, role = ?body.role, "role changed");
    let target = load_visible(&state, &current, &id).await?;
    Ok(Json(member_json(&state, &current.member, &target).await?))
}

#[derive(Debug, Deserialize)]
struct ModeBody {
    mode: Mode,
}

async fn set_mode(
    State(state): State<AppState>,
    current: CurrentSession,
    Path(id): Path<String>,
    JsonBody(body): JsonBody<ModeBody>,
) -> Result<Json<Value>, ApiError> {
    let target = load_visible(&state, &current, &id).await?;
    if target.role == Role::Child {
        // A child's mode is set by a guardian only (DESIGN_SPEC section 2).
        let guardian = state
            .store()
            .relations()
            .is_guardian_of(&current.member.id, &target.id)
            .await?;
        if !guardian {
            return Err(ApiError::Forbidden("guardian_only"));
        }
    } else if target.id != current.member.id {
        return Err(ApiError::Forbidden("forbidden"));
    }
    state
        .store()
        .members()
        .set_mode(&target.id, body.mode, state.now())
        .await?;
    let target = load_visible(&state, &current, &id).await?;
    Ok(Json(member_json(&state, &current.member, &target).await?))
}

#[derive(Debug, Deserialize)]
struct AllowedBody {
    allowed: bool,
}

async fn set_pin_allowed(
    State(state): State<AppState>,
    current: CurrentSession,
    Path(id): Path<String>,
    JsonBody(body): JsonBody<AllowedBody>,
) -> Result<Json<Value>, ApiError> {
    require_admin_change(&current)?;
    let target = load_visible(&state, &current, &id).await?;
    // Children always may use a PIN; the flag is for adults.
    if target.role == Role::Child {
        return Err(invalid());
    }
    state
        .store()
        .pins()
        .set_allowed(&target.id, body.allowed)
        .await
        .map_err(store_error)?;
    Ok(Json(member_json(&state, &current.member, &target).await?))
}

#[derive(Debug, Deserialize)]
struct PinBody {
    pin: String,
}

async fn set_pin(
    State(state): State<AppState>,
    current: CurrentSession,
    Path(id): Path<String>,
    JsonBody(body): JsonBody<PinBody>,
) -> Result<Json<Value>, ApiError> {
    let target = load_visible(&state, &current, &id).await?;
    if target.role == Role::Child {
        let guardian = state
            .store()
            .relations()
            .is_guardian_of(&current.member.id, &target.id)
            .await?;
        if !guardian {
            return Err(ApiError::Forbidden("guardian_only"));
        }
    } else {
        // An adult sets their own PIN, once an admin has allowed it, and
        // proves it is them with Google first.
        if target.id != current.member.id {
            return Err(ApiError::Forbidden("forbidden"));
        }
        require_recent_google(&state, &current)?;
        if !state.store().pins().get(&target.id).await?.allowed {
            return Err(ApiError::Forbidden("pin_not_allowed"));
        }
    }
    if !pin::is_valid(&body.pin) {
        return Err(invalid());
    }
    let hash = pin::hash(body.pin).await?;
    state
        .store()
        .members()
        .set_pin_hash(&target.id, Some(&hash), state.now())
        .await?;
    tracing::info!(member = %target.id, "PIN set");
    let target = load_visible(&state, &current, &id).await?;
    Ok(Json(member_json(&state, &current.member, &target).await?))
}

async fn unlock(
    State(state): State<AppState>,
    current: CurrentSession,
    Path(id): Path<String>,
) -> Result<Json<Value>, ApiError> {
    let target = load_visible(&state, &current, &id).await?;
    if target.role == Role::Child {
        let guardian = state
            .store()
            .relations()
            .is_guardian_of(&current.member.id, &target.id)
            .await?;
        if !guardian {
            return Err(ApiError::Forbidden("guardian_only"));
        }
    } else {
        // Adults are unlocked by an admin, using Google sign-in.
        require_admin_change(&current)?;
    }
    state.store().pins().unlock(&target.id).await?;
    tracing::info!(member = %target.id, "PIN profile unlocked");
    Ok(Json(member_json(&state, &current.member, &target).await?))
}

#[derive(Debug, Deserialize)]
struct GuardianBody {
    guardian_id: MemberId,
}

async fn link_guardian(
    State(state): State<AppState>,
    current: CurrentSession,
    Path(id): Path<String>,
    JsonBody(body): JsonBody<GuardianBody>,
) -> Result<Json<Value>, ApiError> {
    require_admin_change(&current)?;
    let child = load_visible(&state, &current, &id).await?;
    if child.role != Role::Child {
        return Err(invalid());
    }
    let store = state.store();
    let guardian = store
        .members()
        .get(&body.guardian_id)
        .await?
        .ok_or(ApiError::NotFound)?;
    if !guardian.role.is_adult() {
        return Err(invalid());
    }
    store
        .relations()
        .link_guardian(&guardian.id, &child.id, state.now())
        .await
        .map_err(store_error)?;
    Ok(Json(member_json(&state, &current.member, &child).await?))
}

async fn unlink_guardian(
    State(state): State<AppState>,
    current: CurrentSession,
    Path((id, guardian)): Path<(String, String)>,
) -> Result<Json<Value>, ApiError> {
    require_admin_change(&current)?;
    let child = load_visible(&state, &current, &id).await?;
    let guardian = MemberId::parse(guardian).map_err(|_| ApiError::NotFound)?;
    let rel = state.store().relations();
    let guardians = rel.guardians_of(&child.id).await?;
    if !guardians.contains(&guardian) {
        return Err(ApiError::NotFound);
    }
    // A child nobody can act for could never be unlocked or helped.
    if guardians.len() == 1 {
        return Err(conflict("last_guardian"));
    }
    rel.unlink_guardian(&guardian, &child.id).await?;
    Ok(Json(member_json(&state, &current.member, &child).await?))
}

// ------------------------------------------------------------- households

async fn household_json(state: &AppState, id: &HouseholdId, name: &str) -> Result<Value, ApiError> {
    let store = state.store();
    let mut members = Vec::new();
    for member_id in store.households().members(id).await? {
        if let Some(m) = store.members().get(&member_id).await? {
            members.push(json!({ "id": m.id, "name": m.name, "role": m.role }));
        }
    }
    Ok(json!({ "id": id, "name": name, "members": members }))
}

async fn list_households(
    State(state): State<AppState>,
    current: CurrentSession,
) -> Result<Json<Value>, ApiError> {
    let store = state.store();
    let all = store.households().list().await?;
    let own = store.relations().households_of(&current.member.id).await?;
    let mut out = Vec::new();
    for h in all {
        if current.member.role == Role::Admin || own.contains(&h.id) {
            out.push(household_json(&state, &h.id, &h.name).await?);
        }
    }
    Ok(Json(json!({ "households": out })))
}

#[derive(Debug, Deserialize)]
struct NameBody {
    name: String,
}

async fn create_household(
    State(state): State<AppState>,
    current: CurrentSession,
    JsonBody(body): JsonBody<NameBody>,
) -> Result<(StatusCode, Json<Value>), ApiError> {
    require_admin_change(&current)?;
    let name = clean_name(&body.name)?;
    let id = HouseholdId::parse(new_id("h_")?).map_err(|_| ApiError::Internal)?;
    let h = state
        .store()
        .households()
        .insert(&id, &name, state.now())
        .await
        .map_err(store_error)?;
    Ok((
        StatusCode::CREATED,
        Json(household_json(&state, &h.id, &h.name).await?),
    ))
}

async fn load_household(state: &AppState, id: &str) -> Result<fa_store::Household, ApiError> {
    let id = HouseholdId::parse(id).map_err(|_| ApiError::NotFound)?;
    state
        .store()
        .households()
        .get(&id)
        .await?
        .ok_or(ApiError::NotFound)
}

async fn rename_household(
    State(state): State<AppState>,
    current: CurrentSession,
    Path(id): Path<String>,
    JsonBody(body): JsonBody<NameBody>,
) -> Result<Json<Value>, ApiError> {
    require_admin_change(&current)?;
    let h = load_household(&state, &id).await?;
    let name = clean_name(&body.name)?;
    state
        .store()
        .households()
        .rename(&h.id, &name, state.now())
        .await?;
    Ok(Json(household_json(&state, &h.id, &name).await?))
}

#[derive(Debug, Deserialize)]
struct MemberBody {
    member_id: MemberId,
}

async fn add_to_household(
    State(state): State<AppState>,
    current: CurrentSession,
    Path(id): Path<String>,
    JsonBody(body): JsonBody<MemberBody>,
) -> Result<Json<Value>, ApiError> {
    require_admin_change(&current)?;
    let h = load_household(&state, &id).await?;
    state
        .store()
        .households()
        .add_member(&h.id, &body.member_id, state.now())
        .await
        .map_err(store_error)?;
    Ok(Json(household_json(&state, &h.id, &h.name).await?))
}

async fn remove_from_household(
    State(state): State<AppState>,
    current: CurrentSession,
    Path((id, member)): Path<(String, String)>,
) -> Result<Json<Value>, ApiError> {
    require_admin_change(&current)?;
    let h = load_household(&state, &id).await?;
    let member = MemberId::parse(member).map_err(|_| ApiError::NotFound)?;
    if !state
        .store()
        .households()
        .remove_member(&h.id, &member)
        .await?
    {
        return Err(ApiError::NotFound);
    }
    Ok(Json(household_json(&state, &h.id, &h.name).await?))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn email_shape() {
        for ok in ["a@b.co", "nan.smith+x@example.org"] {
            assert!(valid_email(ok), "{ok}");
        }
        for bad in [
            "", "a", "a@b", "@b.co", "a@@b.co", "a b@c.de", "a@b.", "a@.b",
        ] {
            assert!(!valid_email(bad), "{bad}");
        }
    }

    #[test]
    fn names_are_trimmed_and_bounded() {
        assert_eq!(clean_name("  Ana ").unwrap(), "Ana");
        assert!(clean_name("   ").is_err());
        assert!(clean_name(&"x".repeat(81)).is_err());
        assert!(clean_name("a\nb").is_err());
    }

    #[test]
    fn generated_ids_have_their_prefix() {
        let id = new_id("h_").unwrap();
        assert_eq!(id.len(), 18);
        assert!(HouseholdId::parse(id).is_ok());
    }
}
