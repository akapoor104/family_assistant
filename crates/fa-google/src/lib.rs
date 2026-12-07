//! Google OAuth for features beyond sign-in (WP-3.3, reused by WP-3.4).
//!
//! Sign-in (`fa-server`'s OpenID Connect client) asks only for `openid email
//! profile`. Everything else is **incremental**: a member who turns on a
//! feature is sent to Google once, for that feature's scope, with
//! `include_granted_scopes=true` and `access_type=offline`, so the scopes add
//! up on one refresh token (see [`fa_store::GoogleGrants`]). Nothing is asked
//! before the member chooses it (ARCHITECTURE section 9).
//!
//! This crate is plain library code with no server dependency, so `fa-cli`
//! can use [`GoogleAccess`] while the server is stopped (Drive backup):
//!
//! ```ignore
//! let access = GoogleAccess::new(oauth, store);
//! let token = access.access_token(&member, GoogleScope::Drive, now).await?;
//! // ... call the Drive API with `token` ...
//! ```
//!
//! No token or code ever appears in an error message or log line.

use std::collections::{BTreeSet, HashMap};
use std::sync::Mutex;
use std::time::Duration;

use base64::Engine;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use fa_core::{MemberId, Timestamp};
use fa_store::{GoogleScope, GrantStatus, Store, StoreError};
use serde::Deserialize;
use sha2::{Digest, Sha256};
use thiserror::Error;
use url::Url;

pub use fa_store::GoogleScope as Scope;

const HTTP_TIMEOUT: Duration = Duration::from_secs(15);
/// Access tokens are refreshed this long before they expire.
const EXPIRY_MARGIN_SECS: i64 = 60;

/// Where the Google endpoints are. The defaults are Google's; settings
/// override them so tests can point at a fake.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GoogleEndpoints {
    /// The consent screen.
    pub auth_url: Url,
    /// Code exchange and token refresh.
    pub token_url: Url,
    /// Token revocation.
    pub revoke_url: Url,
    /// Base of the Calendar and Tasks REST APIs (`/calendar/v3/...`, `/tasks/v1/...`).
    pub api_base: Url,
}

impl Default for GoogleEndpoints {
    fn default() -> Self {
        let u = |s: &str| Url::parse(s).expect("constant URL");
        Self {
            auth_url: u("https://accounts.google.com/o/oauth2/v2/auth"),
            token_url: u("https://oauth2.googleapis.com/token"),
            revoke_url: u("https://oauth2.googleapis.com/revoke"),
            api_base: u("https://www.googleapis.com"),
        }
    }
}

/// Why a call to Google's OAuth endpoints failed. Never carries a token.
#[derive(Debug, Error)]
pub enum GoogleError {
    /// Google no longer honours the grant (revoked, expired, password change).
    #[error("google refused the grant")]
    Revoked,
    /// Network trouble, a timeout, `429` or a `5xx`: try again later.
    #[error("google is unreachable or busy: {0}")]
    Transient(String),
    /// Google refused for another reason (bad request, wrong client).
    #[error("google refused the request (status {0})")]
    Refused(u16),
    /// The answer could not be understood.
    #[error("unexpected answer from google")]
    Malformed,
    /// The random source failed.
    #[error("random source unavailable")]
    Random,
}

/// One consent attempt's secrets (PKCE verifier and state), kept by the
/// caller until Google sends the browser back.
#[derive(Clone)]
pub struct Pkce {
    /// Ties the callback to this attempt.
    pub state: String,
    /// PKCE verifier, sent when the code is exchanged.
    pub verifier: String,
}

impl Pkce {
    /// Fresh random values.
    pub fn generate() -> Result<Self, GoogleError> {
        Ok(Self {
            state: random_token()?,
            verifier: random_token()?,
        })
    }

    fn challenge(&self) -> String {
        URL_SAFE_NO_PAD.encode(Sha256::digest(self.verifier.as_bytes()))
    }
}

fn random_token() -> Result<String, GoogleError> {
    let mut bytes = [0u8; 32];
    getrandom::fill(&mut bytes).map_err(|_| GoogleError::Random)?;
    Ok(URL_SAFE_NO_PAD.encode(bytes))
}

/// What Google gave back for an authorisation code.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CodeGrant {
    /// A short-lived access token (not kept).
    pub access_token: String,
    /// Present when Google issued a new refresh token.
    pub refresh_token: Option<String>,
    /// The scopes the member actually allowed (they can untick some).
    pub scopes: BTreeSet<GoogleScope>,
}

/// A short-lived access token.
#[derive(Clone, PartialEq, Eq)]
pub struct AccessToken {
    /// The bearer token.
    pub token: String,
    /// When it stops working.
    pub expires_at: Timestamp,
}

impl std::fmt::Debug for AccessToken {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("AccessToken")
            .field("expires_at", &self.expires_at)
            .finish_non_exhaustive()
    }
}

#[derive(Deserialize)]
struct TokenBody {
    access_token: Option<String>,
    refresh_token: Option<String>,
    expires_in: Option<i64>,
    scope: Option<String>,
}

#[derive(Deserialize)]
struct ErrorBody {
    error: Option<String>,
}

/// The OAuth client: builds the consent URL, exchanges codes, refreshes and
/// revokes tokens.
#[derive(Clone)]
pub struct OAuthClient {
    http: reqwest::Client,
    client_id: String,
    client_secret: String,
    endpoints: GoogleEndpoints,
}

impl std::fmt::Debug for OAuthClient {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("OAuthClient")
            .field("client_id", &self.client_id)
            .finish_non_exhaustive()
    }
}

fn transient(e: reqwest::Error) -> GoogleError {
    GoogleError::Transient(e.without_url().to_string())
}

impl OAuthClient {
    /// A client for the family's Google OAuth client id and secret.
    pub fn new(
        client_id: impl Into<String>,
        client_secret: impl Into<String>,
        endpoints: GoogleEndpoints,
    ) -> Result<Self, GoogleError> {
        let http = reqwest::Client::builder()
            .timeout(HTTP_TIMEOUT)
            .redirect(reqwest::redirect::Policy::none())
            .build()
            .map_err(|e| GoogleError::Transient(e.without_url().to_string()))?;
        Ok(Self {
            http,
            client_id: client_id.into(),
            client_secret: client_secret.into(),
            endpoints,
        })
    }

    /// The endpoints in use.
    #[must_use]
    pub fn endpoints(&self) -> &GoogleEndpoints {
        &self.endpoints
    }

    /// Where to send the browser to ask for `scopes`. `include_granted_scopes`
    /// keeps what the member allowed before; `access_type=offline` with
    /// `prompt=consent` makes Google issue a refresh token.
    #[must_use]
    pub fn authorization_url(
        &self,
        scopes: &BTreeSet<GoogleScope>,
        redirect_uri: &Url,
        pkce: &Pkce,
        login_hint: Option<&str>,
    ) -> Url {
        let scope = scopes.iter().map(|s| s.url()).collect::<Vec<_>>().join(" ");
        let mut url = self.endpoints.auth_url.clone();
        {
            let mut q = url.query_pairs_mut();
            q.append_pair("response_type", "code")
                .append_pair("client_id", &self.client_id)
                .append_pair("redirect_uri", redirect_uri.as_str())
                .append_pair("scope", &scope)
                .append_pair("state", &pkce.state)
                .append_pair("code_challenge", &pkce.challenge())
                .append_pair("code_challenge_method", "S256")
                .append_pair("access_type", "offline")
                .append_pair("include_granted_scopes", "true")
                .append_pair("prompt", "consent");
            if let Some(hint) = login_hint {
                q.append_pair("login_hint", hint);
            }
        }
        url
    }

    async fn post_token(&self, form: &[(&str, &str)]) -> Result<TokenBody, GoogleError> {
        let response = self
            .http
            .post(self.endpoints.token_url.clone())
            .form(form)
            .send()
            .await
            .map_err(transient)?;
        let status = response.status();
        if status.is_success() {
            return response.json().await.map_err(|_| GoogleError::Malformed);
        }
        if status.as_u16() == 429 || status.is_server_error() {
            return Err(GoogleError::Transient(format!(
                "status {}",
                status.as_u16()
            )));
        }
        let error = response
            .json::<ErrorBody>()
            .await
            .ok()
            .and_then(|b| b.error);
        if error.as_deref() == Some("invalid_grant") {
            Err(GoogleError::Revoked)
        } else {
            Err(GoogleError::Refused(status.as_u16()))
        }
    }

    /// Trades the code Google sent to the callback for tokens.
    pub async fn exchange_code(
        &self,
        code: &str,
        pkce: &Pkce,
        redirect_uri: &Url,
    ) -> Result<CodeGrant, GoogleError> {
        let body = self
            .post_token(&[
                ("grant_type", "authorization_code"),
                ("code", code),
                ("redirect_uri", redirect_uri.as_str()),
                ("client_id", &self.client_id),
                ("client_secret", &self.client_secret),
                ("code_verifier", &pkce.verifier),
            ])
            .await?;
        let access_token = body.access_token.ok_or(GoogleError::Malformed)?;
        let scopes = body
            .scope
            .as_deref()
            .unwrap_or_default()
            .split(' ')
            .filter_map(|url| GoogleScope::ALL.into_iter().find(|s| s.url() == url))
            .collect();
        Ok(CodeGrant {
            access_token,
            refresh_token: body.refresh_token,
            scopes,
        })
    }

    /// Gets a fresh access token. [`GoogleError::Revoked`] means the member
    /// must connect again.
    pub async fn refresh(
        &self,
        refresh_token: &str,
        now: Timestamp,
    ) -> Result<AccessToken, GoogleError> {
        let body = self
            .post_token(&[
                ("grant_type", "refresh_token"),
                ("refresh_token", refresh_token),
                ("client_id", &self.client_id),
                ("client_secret", &self.client_secret),
            ])
            .await?;
        let token = body.access_token.ok_or(GoogleError::Malformed)?;
        let lifetime = body.expires_in.unwrap_or(3600).clamp(60, 24 * 3600);
        Ok(AccessToken {
            token,
            expires_at: now + chrono::Duration::seconds(lifetime),
        })
    }

    /// Revokes a refresh (or access) token at Google. A token Google already
    /// considers invalid counts as revoked.
    pub async fn revoke(&self, token: &str) -> Result<(), GoogleError> {
        let response = self
            .http
            .post(self.endpoints.revoke_url.clone())
            .form(&[("token", token)])
            .send()
            .await
            .map_err(transient)?;
        let status = response.status();
        if status.is_success() || status.as_u16() == 400 {
            Ok(())
        } else if status.as_u16() == 429 || status.is_server_error() {
            Err(GoogleError::Transient(format!(
                "status {}",
                status.as_u16()
            )))
        } else {
            Err(GoogleError::Refused(status.as_u16()))
        }
    }
}

/// Why an access token could not be had for a member.
#[derive(Debug, Error)]
pub enum AccessError {
    /// The member has not turned this feature on.
    #[error("not connected")]
    NotConnected,
    /// The grant was already marked broken; the member must connect again.
    #[error("the Google connection is broken")]
    Broken,
    /// Google just refused the token; the grant is now marked broken.
    #[error("google revoked the grant")]
    Revoked,
    /// Try again later.
    #[error("{0}")]
    Transient(String),
    /// Google refused for another reason.
    #[error("google refused the request (status {0})")]
    Refused(u16),
    /// The store failed.
    #[error(transparent)]
    Store(#[from] StoreError),
}

impl AccessError {
    /// True if retrying later may help.
    #[must_use]
    pub fn is_transient(&self) -> bool {
        matches!(self, Self::Transient(_) | Self::Store(_))
    }
}

/// Access tokens for members' grants: reads the refresh token from the store,
/// refreshes, caches the access token until shortly before it expires, and
/// marks the grant broken when Google refuses it.
pub struct GoogleAccess {
    oauth: OAuthClient,
    store: Store,
    cache: Mutex<HashMap<String, AccessToken>>,
}

impl std::fmt::Debug for GoogleAccess {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("GoogleAccess").finish_non_exhaustive()
    }
}

impl GoogleAccess {
    /// Access over `store`'s grants.
    #[must_use]
    pub fn new(oauth: OAuthClient, store: Store) -> Self {
        Self {
            oauth,
            store,
            cache: Mutex::new(HashMap::new()),
        }
    }

    /// The OAuth client.
    #[must_use]
    pub fn oauth(&self) -> &OAuthClient {
        &self.oauth
    }

    fn cache(&self) -> std::sync::MutexGuard<'_, HashMap<String, AccessToken>> {
        self.cache
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    /// A working access token for `member`, who must have `scope` turned on.
    pub async fn access_token(
        &self,
        member: &MemberId,
        scope: GoogleScope,
        now: Timestamp,
    ) -> Result<String, AccessError> {
        let grant = self
            .store
            .google()
            .get(member)
            .await?
            .filter(|g| g.scopes.contains(&scope))
            .ok_or(AccessError::NotConnected)?;
        if grant.status == GrantStatus::Broken {
            return Err(AccessError::Broken);
        }
        if let Some(t) = self.cache().get(member.as_str())
            && t.expires_at - now > chrono::Duration::seconds(EXPIRY_MARGIN_SECS)
        {
            return Ok(t.token.clone());
        }
        let Some(refresh) = self.store.google().refresh_token(member).await? else {
            self.store.google().mark_broken(member, now).await?;
            return Err(AccessError::Revoked);
        };
        let refresh = String::from_utf8_lossy(&refresh).into_owned();
        match self.oauth.refresh(&refresh, now).await {
            Ok(t) => {
                let token = t.token.clone();
                self.cache().insert(member.as_str().to_owned(), t);
                Ok(token)
            }
            Err(GoogleError::Revoked) => {
                self.cache().remove(member.as_str());
                self.store.google().mark_broken(member, now).await?;
                Err(AccessError::Revoked)
            }
            Err(GoogleError::Refused(s)) => Err(AccessError::Refused(s)),
            Err(e) => Err(AccessError::Transient(e.to_string())),
        }
    }

    /// Forgets the cached access token (after Google answered `401` to it).
    pub fn forget(&self, member: &MemberId) {
        self.cache().remove(member.as_str());
    }

    /// Turns `scopes` off for the member. When none is left, the refresh
    /// token is revoked at Google and deleted. A revoke that cannot reach
    /// Google is reported as transient and nothing is deleted, so the member
    /// can try again; a token Google already rejects is simply deleted.
    pub async fn disconnect(
        &self,
        member: &MemberId,
        scopes: &BTreeSet<GoogleScope>,
        now: Timestamp,
    ) -> Result<(), AccessError> {
        let Some(grant) = self.store.google().get(member).await? else {
            return Ok(());
        };
        let left: BTreeSet<_> = grant.scopes.difference(scopes).copied().collect();
        if left.is_empty() {
            if let Some(refresh) = self.store.google().refresh_token(member).await? {
                let refresh = String::from_utf8_lossy(&refresh).into_owned();
                match self.oauth.revoke(&refresh).await {
                    Ok(()) => {}
                    Err(GoogleError::Transient(e)) => return Err(AccessError::Transient(e)),
                    Err(_) => {}
                }
            }
            self.cache().remove(member.as_str());
        }
        self.store
            .google()
            .remove_scopes(member, scopes, now)
            .await?;
        Ok(())
    }
}

#[cfg(test)]
mod tests;
