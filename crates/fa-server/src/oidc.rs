//! OpenID Connect client for Google sign-in.
//!
//! Authorization code flow with PKCE (`S256`), `state` and `nonce`. The ID
//! token from the token endpoint is verified in full even though it arrives
//! over TLS: RS256 signature against the provider's published keys, issuer,
//! audience, authorized party, expiry, issue time and nonce. Only a verified
//! email is accepted.
//!
//! Discovery and keys are fetched on first use, so the server starts when
//! Google is unreachable. Keys are cached for an hour and refetched when a
//! token names an unknown key, at most once a minute.

use std::time::{Duration, Instant};

use base64::Engine;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use fa_core::Timestamp;
use jsonwebtoken::jwk::JwkSet;
use jsonwebtoken::{Algorithm, DecodingKey, Validation};
use serde::Deserialize;
use sha2::{Digest, Sha256};
use thiserror::Error;
use tokio::sync::Mutex;
use url::Url;

use crate::config::{ConfigError, GOOGLE_ISSUER, GoogleConfig};

const HTTP_TIMEOUT: Duration = Duration::from_secs(10);
const KEYS_MAX_AGE: Duration = Duration::from_secs(3600);
const KEYS_MIN_REFETCH: Duration = Duration::from_secs(60);
/// Allowed clock difference with the provider.
const LEEWAY_SECS: i64 = 60;
/// Google's tokens live an hour; anything issued long before now is refused.
const MAX_TOKEN_AGE_SECS: i64 = 3600 + LEEWAY_SECS;

/// Why a sign-in could not be completed. Logged, never shown in detail.
#[derive(Debug, Error)]
pub(crate) enum OidcError {
    #[error("provider request failed: {0}")]
    Http(String),
    #[error("provider discovery document is not acceptable: {0}")]
    Discovery(&'static str),
    #[error("token endpoint refused the code (status {0})")]
    TokenRefused(u16),
    #[error("id token rejected: {0}")]
    Token(&'static str),
    #[error("random source unavailable")]
    Random,
}

/// A verified Google identity.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Identity {
    pub subject: String,
    /// Lower-cased verified email.
    pub email: String,
}

/// The secrets of one sign-in attempt, kept on the server until the callback.
#[derive(Clone)]
pub(crate) struct LoginRequest {
    pub state: String,
    pub nonce: String,
    pub verifier: String,
}

impl LoginRequest {
    pub(crate) fn generate() -> Result<Self, OidcError> {
        Ok(Self {
            state: random_token()?,
            nonce: random_token()?,
            verifier: random_token()?,
        })
    }

    fn challenge(&self) -> String {
        URL_SAFE_NO_PAD.encode(Sha256::digest(self.verifier.as_bytes()))
    }
}

/// 256 random bits, base64url (43 characters).
pub(crate) fn random_token() -> Result<String, OidcError> {
    let mut bytes = [0u8; 32];
    getrandom::fill(&mut bytes).map_err(|_| OidcError::Random)?;
    Ok(URL_SAFE_NO_PAD.encode(bytes))
}

#[derive(Debug, Clone, Deserialize)]
struct Discovery {
    issuer: String,
    authorization_endpoint: Url,
    token_endpoint: Url,
    jwks_uri: Url,
}

struct Keys {
    set: JwkSet,
    fetched: Instant,
}

pub(crate) struct OidcClient {
    http: reqwest::Client,
    config: GoogleConfig,
    redirect_uri: Url,
    discovery: Mutex<Option<Discovery>>,
    keys: Mutex<Option<Keys>>,
}

#[derive(Deserialize)]
struct TokenResponse {
    id_token: String,
}

#[derive(Deserialize)]
struct Claims {
    sub: String,
    exp: i64,
    iat: i64,
    nonce: Option<String>,
    azp: Option<String>,
    email: Option<String>,
    /// Google sends a boolean; some providers send the string `"true"`.
    email_verified: Option<serde_json::Value>,
}

impl OidcClient {
    pub(crate) fn new(config: GoogleConfig, redirect_uri: Url) -> Result<Self, ConfigError> {
        let http = reqwest::Client::builder()
            .timeout(HTTP_TIMEOUT)
            .redirect(reqwest::redirect::Policy::none())
            .build()
            .map_err(|e| ConfigError::HttpClient(e.to_string()))?;
        Ok(Self {
            http,
            config,
            redirect_uri,
            discovery: Mutex::new(None),
            keys: Mutex::new(None),
        })
    }

    /// Issuer strings accepted in `iss`. Google uses both forms.
    fn issuers(&self) -> Vec<String> {
        let configured = self.config.issuer.as_str().trim_end_matches('/').to_owned();
        if configured == GOOGLE_ISSUER {
            vec![configured, "accounts.google.com".to_owned()]
        } else {
            vec![configured]
        }
    }

    async fn discovery(&self) -> Result<Discovery, OidcError> {
        let mut cached = self.discovery.lock().await;
        if let Some(d) = cached.as_ref() {
            return Ok(d.clone());
        }
        let mut url = self.config.issuer.clone();
        let path = format!(
            "{}/.well-known/openid-configuration",
            url.path().trim_end_matches('/')
        );
        url.set_path(&path);
        let d: Discovery = self
            .http
            .get(url)
            .send()
            .await
            .and_then(reqwest::Response::error_for_status)
            .map_err(|e| OidcError::Http(e.without_url().to_string()))?
            .json()
            .await
            .map_err(|e| OidcError::Http(e.without_url().to_string()))?;
        if d.issuer.trim_end_matches('/') != self.issuers()[0] {
            return Err(OidcError::Discovery("issuer does not match configuration"));
        }
        let loopback_ok = crate::config::is_loopback(&self.config.issuer);
        for endpoint in [&d.authorization_endpoint, &d.token_endpoint, &d.jwks_uri] {
            let ok = endpoint.scheme() == "https"
                || (loopback_ok && crate::config::is_loopback(endpoint));
            if !ok {
                return Err(OidcError::Discovery("endpoint is not https"));
            }
        }
        *cached = Some(d.clone());
        Ok(d)
    }

    /// Where to send the browser to sign in.
    pub(crate) async fn authorization_url(&self, req: &LoginRequest) -> Result<Url, OidcError> {
        let d = self.discovery().await?;
        let mut url = d.authorization_endpoint;
        url.query_pairs_mut()
            .append_pair("response_type", "code")
            .append_pair("client_id", &self.config.client_id)
            .append_pair("redirect_uri", self.redirect_uri.as_str())
            .append_pair("scope", "openid email profile")
            .append_pair("state", &req.state)
            .append_pair("nonce", &req.nonce)
            .append_pair("code_challenge", &req.challenge())
            .append_pair("code_challenge_method", "S256")
            .append_pair("prompt", "select_account");
        Ok(url)
    }

    /// Trades the code for an ID token and verifies it.
    pub(crate) async fn exchange(
        &self,
        code: &str,
        req: &LoginRequest,
        now: Timestamp,
    ) -> Result<Identity, OidcError> {
        let d = self.discovery().await?;
        let response = self
            .http
            .post(d.token_endpoint.clone())
            .form(&[
                ("grant_type", "authorization_code"),
                ("code", code),
                ("redirect_uri", self.redirect_uri.as_str()),
                ("client_id", &self.config.client_id),
                ("client_secret", self.config.client_secret.expose()),
                ("code_verifier", &req.verifier),
            ])
            .send()
            .await
            .map_err(|e| OidcError::Http(e.without_url().to_string()))?;
        if !response.status().is_success() {
            return Err(OidcError::TokenRefused(response.status().as_u16()));
        }
        let body: TokenResponse = response
            .json()
            .await
            .map_err(|e| OidcError::Http(e.without_url().to_string()))?;
        self.verify(&d, &body.id_token, &req.nonce, now).await
    }

    async fn verify(
        &self,
        d: &Discovery,
        id_token: &str,
        nonce: &str,
        now: Timestamp,
    ) -> Result<Identity, OidcError> {
        let header =
            jsonwebtoken::decode_header(id_token).map_err(|_| OidcError::Token("malformed"))?;
        if header.alg != Algorithm::RS256 {
            return Err(OidcError::Token("algorithm is not RS256"));
        }
        let kid = header.kid.ok_or(OidcError::Token("no key id"))?;
        let key = self.key(d, &kid).await?;

        let mut validation = Validation::new(Algorithm::RS256);
        // Time is checked below against the server's clock.
        validation.validate_exp = false;
        validation.validate_nbf = false;
        validation.set_audience(&[&self.config.client_id]);
        validation.set_issuer(&self.issuers());
        validation.set_required_spec_claims(&["iss", "aud", "sub", "exp"]);
        let claims = jsonwebtoken::decode::<Claims>(id_token, &key, &validation)
            .map_err(|e| {
                use jsonwebtoken::errors::ErrorKind;
                OidcError::Token(match e.kind() {
                    ErrorKind::InvalidSignature => "bad signature",
                    ErrorKind::InvalidAudience => "wrong audience",
                    ErrorKind::InvalidIssuer => "wrong issuer",
                    ErrorKind::InvalidAlgorithm => "wrong algorithm",
                    _ => "invalid",
                })
            })?
            .claims;

        let now = now.timestamp();
        if claims.exp + LEEWAY_SECS <= now {
            return Err(OidcError::Token("expired"));
        }
        if claims.iat > now + LEEWAY_SECS || claims.iat < now - MAX_TOKEN_AGE_SECS {
            return Err(OidcError::Token("issue time out of range"));
        }
        if claims.nonce.as_deref() != Some(nonce) {
            return Err(OidcError::Token("nonce mismatch"));
        }
        if claims
            .azp
            .as_deref()
            .is_some_and(|azp| azp != self.config.client_id)
        {
            return Err(OidcError::Token("wrong authorized party"));
        }
        let verified = matches!(claims.email_verified, Some(serde_json::Value::Bool(true)))
            || matches!(&claims.email_verified, Some(serde_json::Value::String(s)) if s == "true");
        if !verified {
            return Err(OidcError::Token("email not verified"));
        }
        let email = claims
            .email
            .map(|e| e.trim().to_lowercase())
            .filter(|e| !e.is_empty())
            .ok_or(OidcError::Token("no email"))?;
        if claims.sub.is_empty() {
            return Err(OidcError::Token("empty subject"));
        }
        Ok(Identity {
            subject: claims.sub,
            email,
        })
    }

    async fn key(&self, d: &Discovery, kid: &str) -> Result<DecodingKey, OidcError> {
        let mut keys = self.keys.lock().await;
        let stale = keys
            .as_ref()
            .is_none_or(|k| k.fetched.elapsed() >= KEYS_MAX_AGE);
        let missing = keys
            .as_ref()
            .is_some_and(|k| k.set.find(kid).is_none() && k.fetched.elapsed() >= KEYS_MIN_REFETCH);
        if stale || missing {
            let set: JwkSet = self
                .http
                .get(d.jwks_uri.clone())
                .send()
                .await
                .and_then(reqwest::Response::error_for_status)
                .map_err(|e| OidcError::Http(e.without_url().to_string()))?
                .json()
                .await
                .map_err(|e| OidcError::Http(e.without_url().to_string()))?;
            *keys = Some(Keys {
                set,
                fetched: Instant::now(),
            });
        }
        let jwk = keys
            .as_ref()
            .and_then(|k| k.set.find(kid))
            .ok_or(OidcError::Token("unknown key id"))?;
        DecodingKey::from_jwk(jwk).map_err(|_| OidcError::Token("unusable key"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pkce_challenge_matches_rfc_7636_example() {
        let req = LoginRequest {
            state: String::new(),
            nonce: String::new(),
            verifier: "dBjftJeZ4CVP-mB92K27uhbUJU1p1r_wW1gFWFOEjXk".into(),
        };
        assert_eq!(
            req.challenge(),
            "E9Melhoa2OwvFrEMTJguCHaoeK1t8URWbuGJSstw-cM"
        );
    }

    #[test]
    fn generated_values_are_random_and_long() {
        let a = LoginRequest::generate().unwrap();
        let b = LoginRequest::generate().unwrap();
        assert_eq!(a.state.len(), 43);
        assert_ne!(a.state, b.state);
        assert_ne!(a.nonce, a.verifier);
    }

    #[test]
    fn google_issuer_accepts_both_forms() {
        let client = OidcClient::new(
            GoogleConfig {
                issuer: Url::parse(GOOGLE_ISSUER).unwrap(),
                client_id: "c".into(),
                client_secret: crate::SecretString::new("s"),
            },
            Url::parse("https://family.example.org/auth/google/callback").unwrap(),
        )
        .unwrap();
        assert_eq!(
            client.issuers(),
            ["https://accounts.google.com", "accounts.google.com"]
        );
    }
}
