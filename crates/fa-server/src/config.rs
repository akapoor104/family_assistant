//! Server settings.
//!
//! [`Settings::from_lookup`] reads them from environment variables (the binary
//! passes `std::env::var`); tests build [`ServerConfig`] directly.
//!
//! | Variable | Meaning | Default |
//! |---|---|---|
//! | `FA_PUBLIC_URL` | URL the family opens, e.g. `https://family.example.org` | required |
//! | `FA_LISTEN` | Address to bind | `127.0.0.1:8080` |
//! | `FA_DATA_DIR` | Folder holding `fa.db` | `./data` |
//! | `FA_MASTER_KEY_FILE` | 32-byte master key file, outside the data folder | required |
//! | `FA_WEB_DIR` | Built web app | `./web/build` |
//! | `FA_GOOGLE_CLIENT_ID`, `FA_GOOGLE_CLIENT_SECRET` | Google OAuth client; sign-in is off without them | — |
//! | `FA_OIDC_ISSUER` | OpenID Connect issuer | `https://accounts.google.com` |
//! | `FA_GOOGLE_AUTH_URL`, `FA_GOOGLE_TOKEN_URL`, `FA_GOOGLE_REVOKE_URL`, `FA_GOOGLE_API_URL` | Google OAuth consent, token and revoke endpoints and the Calendar/Tasks API base, for Calendar and Tasks sync (WP-3.3); only tests and proxies change them | Google's own |
//! | `FA_CLIENT_IP_HEADER` | Header carrying the client address from the tunnel, e.g. `CF-Connecting-IP` | — |
//! | `FA_ADMIN_EMAIL`, `FA_ADMIN_NAME` | First admin, created only while there are no members | — |
//! | `FA_BACKUP_DIR` | Folder `fa-cli backup` writes to, read (never written) by the System screen to show the last backup | — |
//! | `FA_SMTP_HOST` | Mail server for the email channel; email is off without it | — |
//! | `FA_SMTP_PORT` | Mail server port | `587` |
//! | `FA_SMTP_FROM` | Sender, `Name <address>` or an address; required with `FA_SMTP_HOST` | — |
//! | `FA_SMTP_USERNAME`, `FA_SMTP_PASSWORD` | Mail login, both or neither | — |
//! | `FA_SMTP_TLS` | `starttls`, `tls` or `none` | `starttls` |
//! | `FA_TIMEZONE` | The family's IANA time zone, e.g. `Europe/London`; plugins get the time in it | `UTC` |
//! | `FA_LOCAL_MODEL_URL`, `FA_LOCAL_MODEL` | The local language model (step 2 of the decision ladder): the base URL of any OpenAI-compatible server including the version path (Ollama: `http://localhost:11434/v1`) and the model name; both or neither | off |
//! | `FA_SPEECH_URL`, `FA_SPEECH_MODEL` | The speech server (WP-4.6): the base URL of any OpenAI-compatible transcription server including the version path (`http://speech:8000/v1`); the server posts to `<URL>/audio/transcriptions`. The model name is optional and ignored without the URL. The voice button is hidden without the URL | off |
//! | `FA_JEV_API_KEY` | Jev (step 3, public text only) API key; Jev is off without it | — |
//! | `FA_JEV_URL`, `FA_JEV_MODEL` | Jev API root and model; only tests and proxies change the URL | `https://api.typesafe.ai`, `jev-latest` |
//! | `FA_CLOUD_API_KEY` | Cloud language model (step 4, public text only) API key; step 4 is off without it | — |
//! | `FA_CLOUD_PROVIDER` | `anthropic`, `openai` (any hosted OpenAI-compatible service) or `gemini` | `anthropic` |
//! | `FA_CLOUD_MODEL` | Cloud model name; required for `openai` and `gemini` | `claude-haiku-5-5` for `anthropic` |
//! | `FA_CLOUD_URL` | Cloud API root: tests, proxies and other OpenAI-compatible hosts | the provider's own |
//! | `FA_AI_BUDGET_USD` | Default monthly cap for hosted AI, in dollars; an admin can change it on the AI budget screen | `20` |
//! | `FA_AI_RESEARCH_USD` | Default research share of that cap, in dollars (not more than the cap) | `8` |
//! | `FA_AI_PRICING_FILE` | A copy of the pricing pack (`crates/fa-gateway/data/pricing.json`) whose `reviewer` names the person who checked the prices; hosted steps stay off until the pack in use is reviewed | the built-in, unreviewed pack |
//!
//! Installed plugins live in `<FA_DATA_DIR>/plugins/` (DECISIONS 94).

use std::net::SocketAddr;
use std::path::PathBuf;
use std::time::Duration;

use axum::http::HeaderName;
use thiserror::Error;
use url::Url;

/// Default OpenID Connect issuer.
pub const GOOGLE_ISSUER: &str = "https://accounts.google.com";

/// A configuration problem, found at start-up.
#[derive(Debug, Error)]
pub enum ConfigError {
    /// A required variable is missing.
    #[error("{0} is required")]
    Missing(&'static str),
    /// A variable could not be parsed.
    #[error("{0} is invalid: {1}")]
    Invalid(&'static str, String),
    /// Building the HTTP client for sign-in failed.
    #[error("http client: {0}")]
    HttpClient(String),
}

/// Google (or test) OpenID Connect client settings.
#[derive(Clone)]
pub struct GoogleConfig {
    /// Issuer; discovery is read from `<issuer>/.well-known/openid-configuration`.
    pub issuer: Url,
    /// OAuth client id.
    pub client_id: String,
    /// OAuth client secret. Never printed.
    pub client_secret: SecretString,
}

impl std::fmt::Debug for GoogleConfig {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("GoogleConfig")
            .field("issuer", &self.issuer.as_str())
            .field("client_id", &self.client_id)
            .finish_non_exhaustive()
    }
}

/// Limits on the login routes (start and callback together), per fixed window.
#[derive(Debug, Clone, Copy)]
pub struct LoginLimits {
    /// Requests allowed from one client address per window.
    pub per_client: u32,
    /// Requests allowed from everyone together per window.
    pub global: u32,
    /// Window length.
    pub window: Duration,
}

impl Default for LoginLimits {
    fn default() -> Self {
        Self {
            per_client: 20,
            global: 120,
            window: Duration::from_secs(60),
        }
    }
}

/// The speech server (WP-4.6).
#[derive(Debug, Clone)]
pub struct SpeechConfig {
    /// Base URL including the version path; transcription is `<url>/audio/transcriptions`.
    pub url: Url,
    /// The `model` form field, if the server needs one.
    pub model: Option<String>,
    /// How long one transcription may take.
    pub timeout: Duration,
    /// How long a health outcome is trusted before the server is asked again.
    pub health_ttl: Duration,
}

impl SpeechConfig {
    /// Settings with the default timeouts.
    #[must_use]
    pub fn new(url: Url, model: Option<String>) -> Self {
        Self {
            url,
            model,
            timeout: Duration::from_secs(60),
            health_ttl: Duration::from_secs(30),
        }
    }
}

/// Per-member limits on the intake routes, per minute (DECISIONS 410).
#[derive(Debug, Clone, Copy)]
pub struct IntakeLimits {
    /// `POST /api/intake` calls a member may make per minute.
    pub text_per_minute: u32,
    /// `POST /api/intake/audio` calls a member may make per minute.
    pub audio_per_minute: u32,
}

impl Default for IntakeLimits {
    fn default() -> Self {
        Self {
            text_per_minute: 30,
            audio_per_minute: 10,
        }
    }
}

/// What the router needs.
#[derive(Debug, Clone)]
pub struct ServerConfig {
    /// The URL members open. Its origin is the only origin allowed to send
    /// state-changing requests, and the sign-in callback is under it.
    pub public_url: Url,
    /// The built web app.
    pub web_dir: PathBuf,
    /// Google sign-in; `None` turns sign-in off.
    pub google: Option<GoogleConfig>,
    /// Where Google's OAuth and API endpoints are (Calendar and Tasks sync).
    pub google_endpoints: fa_google::GoogleEndpoints,
    /// Header holding the real client address when behind the tunnel.
    pub client_ip_header: Option<HeaderName>,
    /// Idle lifetime of a session; each use extends it.
    pub session_ttl: chrono::Duration,
    /// Idle lifetime of a PIN session on an enrolled device (shorter, since
    /// the device may be shared).
    pub pin_session_ttl: chrono::Duration,
    /// Login rate limits.
    pub login_limits: LoginLimits,
    /// The family's time zone.
    pub timezone: chrono_tz::Tz,
    /// The data folder, for the System screen's disk and database figures.
    pub data_dir: PathBuf,
    /// The backup folder, if the server knows of one (`FA_BACKUP_DIR`).
    pub backup_dir: Option<PathBuf>,
    /// The speech server; `None` turns voice off.
    pub speech: Option<SpeechConfig>,
    /// Per-member limits on the intake routes.
    pub intake_limits: IntakeLimits,
}

impl ServerConfig {
    /// A configuration with defaults for everything but the URL and web folder.
    #[must_use]
    pub fn new(public_url: Url, web_dir: PathBuf) -> Self {
        Self {
            public_url,
            web_dir,
            google: None,
            google_endpoints: fa_google::GoogleEndpoints::default(),
            client_ip_header: None,
            session_ttl: chrono::Duration::days(30),
            pin_session_ttl: chrono::Duration::hours(4),
            login_limits: LoginLimits::default(),
            timezone: chrono_tz::Tz::UTC,
            data_dir: PathBuf::from("./data"),
            backup_dir: None,
            speech: None,
            intake_limits: IntakeLimits::default(),
        }
    }

    /// Where Google sends the browser back to.
    #[must_use]
    pub fn callback_url(&self) -> Url {
        let mut url = self.public_url.clone();
        url.set_path("/auth/google/callback");
        url.set_query(None);
        url.set_fragment(None);
        url
    }

    pub(crate) fn validate(&self) -> Result<(), ConfigError> {
        check_http_url("FA_PUBLIC_URL", &self.public_url)?;
        if self.public_url.path() != "/" {
            return Err(ConfigError::Invalid(
                "FA_PUBLIC_URL",
                "must be served at the root path".into(),
            ));
        }
        if let Some(google) = &self.google {
            check_http_url("FA_OIDC_ISSUER", &google.issuer)?;
            if google.client_id.is_empty() {
                return Err(ConfigError::Missing("FA_GOOGLE_CLIENT_ID"));
            }
            if google.client_secret.expose().is_empty() {
                return Err(ConfigError::Missing("FA_GOOGLE_CLIENT_SECRET"));
            }
        }
        let e = &self.google_endpoints;
        check_http_url("FA_GOOGLE_AUTH_URL", &e.auth_url)?;
        check_http_url("FA_GOOGLE_TOKEN_URL", &e.token_url)?;
        check_http_url("FA_GOOGLE_REVOKE_URL", &e.revoke_url)?;
        check_http_url("FA_GOOGLE_API_URL", &e.api_base)?;
        if self.session_ttl <= chrono::Duration::zero() {
            return Err(ConfigError::Invalid(
                "session_ttl",
                "must be positive".into(),
            ));
        }
        Ok(())
    }
}

/// HTTPS everywhere, except plain HTTP to this machine for development and tests.
fn check_http_url(name: &'static str, url: &Url) -> Result<(), ConfigError> {
    match url.scheme() {
        "https" => Ok(()),
        "http" if is_loopback(url) => Ok(()),
        _ => Err(ConfigError::Invalid(
            name,
            "must be https (plain http only for localhost)".into(),
        )),
    }
}

pub(crate) fn is_loopback(url: &Url) -> bool {
    match url.host() {
        Some(url::Host::Domain(d)) => d.eq_ignore_ascii_case("localhost"),
        Some(url::Host::Ipv4(ip)) => ip.is_loopback(),
        Some(url::Host::Ipv6(ip)) => ip.is_loopback(),
        None => false,
    }
}

/// Everything the binary needs at start-up.
#[derive(Debug, Clone)]
pub struct Settings {
    /// Address to bind.
    pub listen: SocketAddr,
    /// Folder holding the database.
    pub data_dir: PathBuf,
    /// The master key file.
    pub master_key_file: PathBuf,
    /// First admin's email and name.
    pub first_admin: Option<(String, String)>,
    /// Router configuration.
    pub server: ServerConfig,
    /// The email channel; `None` turns email off.
    pub smtp: Option<fa_notify::smtp::SmtpConfig>,
    /// The decision ladder's steps; a step without settings is off.
    pub gateway: fa_gateway::GatewayConfig,
}

impl Settings {
    /// Reads settings through `lookup` (normally `std::env::var(..).ok()`).
    pub fn from_lookup(lookup: impl Fn(&str) -> Option<String>) -> Result<Self, ConfigError> {
        let get = |name: &str| lookup(name).filter(|v| !v.trim().is_empty());

        let public_url = get("FA_PUBLIC_URL").ok_or(ConfigError::Missing("FA_PUBLIC_URL"))?;
        let public_url = Url::parse(&public_url)
            .map_err(|e| ConfigError::Invalid("FA_PUBLIC_URL", e.to_string()))?;
        let listen = get("FA_LISTEN")
            .unwrap_or_else(|| "127.0.0.1:8080".into())
            .parse()
            .map_err(|e: std::net::AddrParseError| {
                ConfigError::Invalid("FA_LISTEN", e.to_string())
            })?;
        let data_dir = PathBuf::from(get("FA_DATA_DIR").unwrap_or_else(|| "./data".into()));
        let master_key_file = PathBuf::from(
            get("FA_MASTER_KEY_FILE").ok_or(ConfigError::Missing("FA_MASTER_KEY_FILE"))?,
        );
        let web_dir = PathBuf::from(get("FA_WEB_DIR").unwrap_or_else(|| "./web/build".into()));

        let google = match (get("FA_GOOGLE_CLIENT_ID"), get("FA_GOOGLE_CLIENT_SECRET")) {
            (Some(client_id), Some(secret)) => {
                let issuer = get("FA_OIDC_ISSUER").unwrap_or_else(|| GOOGLE_ISSUER.into());
                let issuer = Url::parse(&issuer)
                    .map_err(|e| ConfigError::Invalid("FA_OIDC_ISSUER", e.to_string()))?;
                Some(GoogleConfig {
                    issuer,
                    client_id,
                    client_secret: SecretString::new(secret),
                })
            }
            (None, None) => None,
            (Some(_), None) => return Err(ConfigError::Missing("FA_GOOGLE_CLIENT_SECRET")),
            (None, Some(_)) => return Err(ConfigError::Missing("FA_GOOGLE_CLIENT_ID")),
        };

        let client_ip_header = get("FA_CLIENT_IP_HEADER")
            .map(|h| {
                HeaderName::try_from(h.trim().to_ascii_lowercase())
                    .map_err(|e| ConfigError::Invalid("FA_CLIENT_IP_HEADER", e.to_string()))
            })
            .transpose()?;

        let first_admin = get("FA_ADMIN_EMAIL").map(|email| {
            let name = get("FA_ADMIN_NAME").unwrap_or_else(|| "Admin".into());
            (email.trim().to_owned(), name)
        });

        let timezone = match get("FA_TIMEZONE") {
            Some(name) => name.trim().parse::<chrono_tz::Tz>().map_err(|_| {
                ConfigError::Invalid("FA_TIMEZONE", format!("unknown time zone {name:?}"))
            })?,
            None => chrono_tz::Tz::UTC,
        };

        let smtp = smtp_from(&get)?;
        let gateway = gateway_from(&get, timezone)?;
        let mut google_endpoints = fa_google::GoogleEndpoints::default();
        for (name, slot) in [
            ("FA_GOOGLE_AUTH_URL", &mut google_endpoints.auth_url),
            ("FA_GOOGLE_TOKEN_URL", &mut google_endpoints.token_url),
            ("FA_GOOGLE_REVOKE_URL", &mut google_endpoints.revoke_url),
            ("FA_GOOGLE_API_URL", &mut google_endpoints.api_base),
        ] {
            if let Some(value) = get(name) {
                *slot = Url::parse(value.trim())
                    .map_err(|e| ConfigError::Invalid(name, e.to_string()))?;
            }
        }

        let mut server = ServerConfig::new(public_url, web_dir);
        server.google = google;
        server.google_endpoints = google_endpoints;
        server.timezone = timezone;
        server.client_ip_header = client_ip_header;
        server.data_dir = data_dir.clone();
        server.backup_dir = get("FA_BACKUP_DIR").map(PathBuf::from);
        // A plain-http server on the home network is expected, so only the
        // scheme is checked. A model name without a URL is ignored.
        server.speech = get("FA_SPEECH_URL")
            .map(|u| {
                let parsed = Url::parse(u.trim())
                    .map_err(|e| ConfigError::Invalid("FA_SPEECH_URL", e.to_string()))?;
                if !matches!(parsed.scheme(), "http" | "https") || parsed.host().is_none() {
                    return Err(ConfigError::Invalid(
                        "FA_SPEECH_URL",
                        "must be http or https".into(),
                    ));
                }
                Ok(SpeechConfig::new(
                    parsed,
                    get("FA_SPEECH_MODEL").map(|m| m.trim().to_owned()),
                ))
            })
            .transpose()?;
        server.validate()?;

        Ok(Self {
            listen,
            data_dir,
            master_key_file,
            first_admin,
            server,
            smtp,
            gateway,
        })
    }
}

/// The decision ladder's steps from the environment (WP-4.1). A step is off
/// unless its settings are there; half a step is an error.
fn gateway_from(
    get: &impl Fn(&str) -> Option<String>,
    timezone: chrono_tz::Tz,
) -> Result<fa_gateway::GatewayConfig, ConfigError> {
    use fa_gateway::{CloudConfig, CloudKind, Endpoint, Secret};
    let url = |name: &'static str, value: String| -> Result<Url, ConfigError> {
        Url::parse(value.trim()).map_err(|e| ConfigError::Invalid(name, e.to_string()))
    };

    // Step 2. Often a plain-http server on the home network, so only the
    // scheme is checked.
    let local = match (get("FA_LOCAL_MODEL_URL"), get("FA_LOCAL_MODEL")) {
        (Some(u), Some(model)) => {
            let parsed = url("FA_LOCAL_MODEL_URL", u)?;
            if !matches!(parsed.scheme(), "http" | "https") {
                return Err(ConfigError::Invalid(
                    "FA_LOCAL_MODEL_URL",
                    "must be http or https".into(),
                ));
            }
            Some(Endpoint {
                url: parsed.to_string(),
                api_key: None,
                model: model.trim().to_owned(),
            })
        }
        (None, None) => None,
        (Some(_), None) => return Err(ConfigError::Missing("FA_LOCAL_MODEL")),
        (None, Some(_)) => return Err(ConfigError::Missing("FA_LOCAL_MODEL_URL")),
    };

    // Step 3.
    let jev = match get("FA_JEV_API_KEY") {
        Some(key) => {
            let u = url(
                "FA_JEV_URL",
                get("FA_JEV_URL").unwrap_or_else(|| fa_gateway::JEV_URL.into()),
            )?;
            check_http_url("FA_JEV_URL", &u)?;
            Some(Endpoint {
                url: u.to_string(),
                api_key: Some(Secret::new(key.trim())),
                model: get("FA_JEV_MODEL")
                    .unwrap_or_else(|| fa_gateway::JEV_MODEL.into())
                    .trim()
                    .to_owned(),
            })
        }
        None => None,
    };

    // Step 4.
    let cloud = match get("FA_CLOUD_API_KEY") {
        Some(key) => {
            let kind = match get("FA_CLOUD_PROVIDER")
                .map(|v| v.trim().to_ascii_lowercase())
                .as_deref()
            {
                None | Some("anthropic") => CloudKind::Anthropic,
                Some("openai") => CloudKind::OpenAi,
                Some("gemini") => CloudKind::Gemini,
                Some(other) => {
                    return Err(ConfigError::Invalid(
                        "FA_CLOUD_PROVIDER",
                        format!("{other:?} is not anthropic, openai or gemini"),
                    ));
                }
            };
            let (default_url, default_model) = match kind {
                CloudKind::Anthropic => {
                    (fa_gateway::ANTHROPIC_URL, Some(fa_gateway::ANTHROPIC_MODEL))
                }
                CloudKind::OpenAi => (fa_gateway::OPENAI_URL, None),
                CloudKind::Gemini => (fa_gateway::GEMINI_URL, None),
            };
            let model = get("FA_CLOUD_MODEL")
                .map(|m| m.trim().to_owned())
                .or_else(|| default_model.map(str::to_owned))
                .ok_or(ConfigError::Missing("FA_CLOUD_MODEL"))?;
            let u = url(
                "FA_CLOUD_URL",
                get("FA_CLOUD_URL").unwrap_or_else(|| default_url.into()),
            )?;
            check_http_url("FA_CLOUD_URL", &u)?;
            Some(CloudConfig {
                kind,
                endpoint: Endpoint {
                    url: u.to_string(),
                    api_key: Some(Secret::new(key.trim())),
                    model,
                },
            })
        }
        None => {
            for name in ["FA_CLOUD_PROVIDER", "FA_CLOUD_MODEL", "FA_CLOUD_URL"] {
                if get(name).is_some() {
                    return Err(ConfigError::Missing("FA_CLOUD_API_KEY"));
                }
            }
            None
        }
    };

    let budget = budget_from(get, timezone)?;
    Ok(fa_gateway::GatewayConfig {
        local,
        jev,
        cloud,
        budget,
    })
}

/// The budget's defaults and prices (WP-4.3).
fn budget_from(
    get: &impl Fn(&str) -> Option<String>,
    timezone: chrono_tz::Tz,
) -> Result<fa_gateway::BudgetConfig, ConfigError> {
    use fa_gateway::budget::{DEFAULT_FAMILY_CAP_MICRO, DEFAULT_RESEARCH_CAP_MICRO, MAX_CAP_MICRO};
    let dollars = |name: &'static str, default: u64| -> Result<u64, ConfigError> {
        let Some(text) = get(name) else {
            return Ok(default);
        };
        let usd: f64 = text
            .trim()
            .parse()
            .map_err(|_| ConfigError::Invalid(name, "must be a number of dollars".into()))?;
        let micro = (usd * 1_000_000.0).round();
        if !usd.is_finite() || micro < 0.0 || micro > MAX_CAP_MICRO as f64 {
            return Err(ConfigError::Invalid(
                name,
                "must be between 0 and 10000".into(),
            ));
        }
        #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
        Ok(micro as u64)
    };
    let family = dollars("FA_AI_BUDGET_USD", DEFAULT_FAMILY_CAP_MICRO)?;
    let research = dollars("FA_AI_RESEARCH_USD", DEFAULT_RESEARCH_CAP_MICRO.min(family))?;
    if research > family {
        return Err(ConfigError::Invalid(
            "FA_AI_RESEARCH_USD",
            "must not be more than FA_AI_BUDGET_USD".into(),
        ));
    }
    let pricing = match get("FA_AI_PRICING_FILE") {
        None => fa_gateway::Pricing::embedded(),
        Some(path) => {
            let text = std::fs::read_to_string(path.trim()).map_err(|e| {
                ConfigError::Invalid(
                    "FA_AI_PRICING_FILE",
                    format!("cannot read it: {}", e.kind()),
                )
            })?;
            fa_gateway::Pricing::parse(&text)
                .map_err(|e| ConfigError::Invalid("FA_AI_PRICING_FILE", e.to_string()))?
        }
    };
    Ok(fa_gateway::BudgetConfig {
        timezone,
        family_cap_micro: family,
        research_cap_micro: research,
        pricing,
        ..fa_gateway::BudgetConfig::default()
    })
}

fn smtp_from(
    get: &impl Fn(&str) -> Option<String>,
) -> Result<Option<fa_notify::smtp::SmtpConfig>, ConfigError> {
    use fa_notify::smtp::{SmtpConfig, SmtpTls};
    let Some(host) = get("FA_SMTP_HOST") else {
        return Ok(None);
    };
    let from = get("FA_SMTP_FROM").ok_or(ConfigError::Missing("FA_SMTP_FROM"))?;
    let tls = match get("FA_SMTP_TLS").map(|v| v.trim().to_ascii_lowercase()) {
        None => SmtpTls::StartTls,
        Some(v) if v == "starttls" => SmtpTls::StartTls,
        Some(v) if v == "tls" => SmtpTls::Tls,
        Some(v) if v == "none" => SmtpTls::None,
        Some(v) => {
            return Err(ConfigError::Invalid(
                "FA_SMTP_TLS",
                format!("{v:?} is not starttls, tls or none"),
            ));
        }
    };
    let port = match get("FA_SMTP_PORT") {
        Some(p) => p
            .trim()
            .parse::<u16>()
            .map_err(|e| ConfigError::Invalid("FA_SMTP_PORT", e.to_string()))?,
        None => 587,
    };
    let (username, password) = match (get("FA_SMTP_USERNAME"), get("FA_SMTP_PASSWORD")) {
        (Some(u), Some(p)) => (Some(u), Some(p)),
        (None, None) => (None, None),
        (Some(_), None) => return Err(ConfigError::Missing("FA_SMTP_PASSWORD")),
        (None, Some(_)) => return Err(ConfigError::Missing("FA_SMTP_USERNAME")),
    };
    Ok(Some(SmtpConfig {
        host: host.trim().to_owned(),
        port,
        username,
        password,
        from: from.trim().to_owned(),
        tls,
    }))
}

/// A secret string. `Debug` prints a placeholder.
#[derive(Clone)]
pub struct SecretString(String);

impl SecretString {
    /// Wraps a secret.
    #[must_use]
    pub fn new(value: impl Into<String>) -> Self {
        Self(value.into())
    }

    /// The secret, for sending to the identity provider.
    #[must_use]
    pub fn expose(&self) -> &str {
        &self.0
    }
}

impl std::fmt::Debug for SecretString {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("SecretString(..)")
    }
}

#[cfg(test)]
mod tests {
    use std::collections::HashMap;

    use super::*;

    fn lookup(vars: &[(&str, &str)]) -> impl Fn(&str) -> Option<String> {
        let map: HashMap<String, String> = vars
            .iter()
            .map(|(k, v)| ((*k).to_owned(), (*v).to_owned()))
            .collect();
        move |k| map.get(k).cloned()
    }

    const BASE: &[(&str, &str)] = &[
        ("FA_PUBLIC_URL", "https://family.example.org"),
        ("FA_MASTER_KEY_FILE", "/etc/fa/master.key"),
    ];

    #[test]
    fn smtp_is_optional_and_checked() {
        let base = [
            ("FA_PUBLIC_URL", "https://family.example.org"),
            ("FA_MASTER_KEY_FILE", "/etc/fa/master.key"),
        ];
        let s = Settings::from_lookup(lookup(&base)).unwrap();
        assert!(s.smtp.is_none());
        let mut v = base.to_vec();
        v.push(("FA_SMTP_HOST", "smtp.example.org"));
        assert!(matches!(
            Settings::from_lookup(lookup(&v)),
            Err(ConfigError::Missing("FA_SMTP_FROM"))
        ));
        v.push(("FA_SMTP_FROM", "fa@example.org"));
        let s = Settings::from_lookup(lookup(&v)).unwrap();
        let smtp = s.smtp.unwrap();
        assert_eq!((smtp.port, smtp.host.as_str()), (587, "smtp.example.org"));
        let mut half = v.clone();
        half.push(("FA_SMTP_USERNAME", "u"));
        assert!(Settings::from_lookup(lookup(&half)).is_err());
        let mut bad = v.clone();
        bad.push(("FA_SMTP_TLS", "maybe"));
        assert!(Settings::from_lookup(lookup(&bad)).is_err());
    }

    #[test]
    fn the_ai_budget_has_defaults_and_checks_its_settings() {
        let with = |extra: &[(&'static str, &'static str)]| {
            let mut v = BASE.to_vec();
            v.extend_from_slice(extra);
            Settings::from_lookup(lookup(&v))
        };
        let b = with(&[("FA_TIMEZONE", "America/New_York")])
            .unwrap()
            .gateway
            .budget;
        assert_eq!(b.family_cap_micro, 20_000_000);
        assert_eq!(b.research_cap_micro, 8_000_000);
        assert_eq!(b.timezone, chrono_tz::America::New_York);
        assert!(
            !b.pricing.is_reviewed(),
            "the built-in pack has no reviewer"
        );

        let b = with(&[("FA_AI_BUDGET_USD", "12.5"), ("FA_AI_RESEARCH_USD", "3")])
            .unwrap()
            .gateway
            .budget;
        assert_eq!(
            (b.family_cap_micro, b.research_cap_micro),
            (12_500_000, 3_000_000)
        );
        // A small budget lowers the research default with it.
        let b = with(&[("FA_AI_BUDGET_USD", "5")]).unwrap().gateway.budget;
        assert_eq!(b.research_cap_micro, 5_000_000);

        assert!(with(&[("FA_AI_BUDGET_USD", "lots")]).is_err());
        assert!(with(&[("FA_AI_BUDGET_USD", "-1")]).is_err());
        assert!(with(&[("FA_AI_BUDGET_USD", "1000000")]).is_err());
        assert!(with(&[("FA_AI_BUDGET_USD", "5"), ("FA_AI_RESEARCH_USD", "6")]).is_err());
        assert!(with(&[("FA_AI_PRICING_FILE", "/nonexistent/pricing.json")]).is_err());
    }

    #[test]
    fn speech_is_off_without_a_url_and_takes_plain_http() {
        let with = |extra: &[(&'static str, &'static str)]| {
            let mut v = BASE.to_vec();
            v.extend_from_slice(extra);
            Settings::from_lookup(lookup(&v))
        };
        assert!(with(&[]).unwrap().server.speech.is_none());
        // A model name alone changes nothing (the compose file always passes it).
        let only_model = [("FA_SPEECH_MODEL", "small")];
        assert!(with(&only_model).unwrap().server.speech.is_none());
        let both = [
            ("FA_SPEECH_URL", "http://speech:8000/v1"),
            ("FA_SPEECH_MODEL", " Systran/faster-whisper-small "),
        ];
        let speech = with(&both).unwrap().server.speech.unwrap();
        assert_eq!(speech.url.as_str(), "http://speech:8000/v1");
        assert_eq!(
            speech.model.as_deref(),
            Some("Systran/faster-whisper-small")
        );
        let url_only = with(&both[..1]).unwrap().server.speech.unwrap();
        assert!(url_only.model.is_none());
        assert!(with(&[("FA_SPEECH_URL", "ftp://x/v1")]).is_err());
        assert!(with(&[("FA_SPEECH_URL", "not a url")]).is_err());
    }

    #[test]
    fn decision_steps_are_off_unless_configured() {
        let with = |extra: &[(&'static str, &'static str)]| {
            let mut v = BASE.to_vec();
            v.extend_from_slice(extra);
            Settings::from_lookup(lookup(&v))
        };
        let s = with(&[]).unwrap();
        assert!(s.gateway.local.is_none() && s.gateway.jev.is_none() && s.gateway.cloud.is_none());

        // The local model needs both settings and an http(s) address.
        let ollama = [
            ("FA_LOCAL_MODEL_URL", "http://ollama:11434/v1"),
            ("FA_LOCAL_MODEL", "llama3.2"),
        ];
        let local = with(&ollama).unwrap().gateway.local.unwrap();
        assert_eq!(local.model, "llama3.2");
        assert!(with(&ollama[..1]).is_err() && with(&ollama[1..]).is_err());
        assert!(
            with(&[
                ("FA_LOCAL_MODEL_URL", "ftp://x/v1"),
                ("FA_LOCAL_MODEL", "m")
            ])
            .is_err()
        );

        // Jev defaults.
        let jev = with(&[("FA_JEV_API_KEY", "jk")])
            .unwrap()
            .gateway
            .jev
            .unwrap();
        assert_eq!(jev.model, "jev-latest");
        assert!(jev.url.starts_with("https://api.typesafe.ai"));
        assert!(
            with(&[
                ("FA_JEV_API_KEY", "jk"),
                ("FA_JEV_URL", "http://example.org")
            ])
            .is_err()
        );

        // The cloud defaults to Anthropic's cheapest model.
        let cloud = with(&[("FA_CLOUD_API_KEY", "ck")])
            .unwrap()
            .gateway
            .cloud
            .unwrap();
        assert_eq!(cloud.kind, fa_gateway::CloudKind::Anthropic);
        assert_eq!(cloud.endpoint.model, "claude-haiku-5-5");
        // Other providers need a model; settings without a key are an error.
        assert!(matches!(
            with(&[("FA_CLOUD_API_KEY", "ck"), ("FA_CLOUD_PROVIDER", "gemini")]),
            Err(ConfigError::Missing("FA_CLOUD_MODEL"))
        ));
        let gemini = with(&[
            ("FA_CLOUD_API_KEY", "ck"),
            ("FA_CLOUD_PROVIDER", "Gemini"),
            ("FA_CLOUD_MODEL", "gemini-x"),
        ])
        .unwrap();
        assert_eq!(
            gemini.gateway.cloud.unwrap().kind,
            fa_gateway::CloudKind::Gemini
        );
        assert!(matches!(
            with(&[("FA_CLOUD_MODEL", "m")]),
            Err(ConfigError::Missing("FA_CLOUD_API_KEY"))
        ));
        assert!(with(&[("FA_CLOUD_API_KEY", "ck"), ("FA_CLOUD_PROVIDER", "grok")]).is_err());
        // Keys never print.
        assert!(
            !format!("{:?}", with(&[("FA_JEV_API_KEY", "jk-secret")]).unwrap())
                .contains("jk-secret")
        );
    }

    #[test]
    fn minimal_settings_use_defaults() {
        let s = Settings::from_lookup(lookup(BASE)).unwrap();
        assert_eq!(s.listen.to_string(), "127.0.0.1:8080");
        assert_eq!(s.data_dir, PathBuf::from("./data"));
        assert!(s.server.google.is_none());
        assert!(s.first_admin.is_none());
        assert_eq!(
            s.server.callback_url().as_str(),
            "https://family.example.org/auth/google/callback"
        );
    }

    #[test]
    fn google_and_admin_settings() {
        let mut vars = BASE.to_vec();
        vars.extend([
            ("FA_GOOGLE_CLIENT_ID", "client"),
            ("FA_GOOGLE_CLIENT_SECRET", "s3cret"),
            ("FA_CLIENT_IP_HEADER", "CF-Connecting-IP"),
            ("FA_ADMIN_EMAIL", " admin@example.org "),
        ]);
        let s = Settings::from_lookup(lookup(&vars)).unwrap();
        let google = s.server.google.as_ref().unwrap();
        assert_eq!(google.issuer.as_str(), "https://accounts.google.com/");
        assert!(!format!("{google:?}").contains("s3cret"));
        assert_eq!(
            s.server.client_ip_header.unwrap().as_str(),
            "cf-connecting-ip"
        );
        assert_eq!(
            s.first_admin,
            Some(("admin@example.org".into(), "Admin".into()))
        );
    }

    #[test]
    fn google_api_endpoints_default_to_google_and_can_be_overridden() {
        let s = Settings::from_lookup(lookup(BASE)).unwrap();
        assert_eq!(
            s.server.google_endpoints,
            fa_google::GoogleEndpoints::default()
        );
        let mut vars = BASE.to_vec();
        vars.extend([
            ("FA_GOOGLE_TOKEN_URL", "http://localhost:9000/token"),
            ("FA_GOOGLE_API_URL", "http://127.0.0.1:9000"),
        ]);
        let s = Settings::from_lookup(lookup(&vars)).unwrap();
        assert_eq!(
            s.server.google_endpoints.token_url.as_str(),
            "http://localhost:9000/token"
        );
        // Plain http to another machine is refused, as for sign-in.
        let mut vars = BASE.to_vec();
        vars.push(("FA_GOOGLE_API_URL", "http://example.org"));
        assert!(matches!(
            Settings::from_lookup(lookup(&vars)),
            Err(ConfigError::Invalid("FA_GOOGLE_API_URL", _))
        ));
    }

    #[test]
    fn bad_settings_are_refused() {
        assert!(matches!(
            Settings::from_lookup(lookup(&[("FA_MASTER_KEY_FILE", "k")])),
            Err(ConfigError::Missing("FA_PUBLIC_URL"))
        ));
        let mut plain_http = BASE.to_vec();
        plain_http[0] = ("FA_PUBLIC_URL", "http://family.example.org");
        assert!(Settings::from_lookup(lookup(&plain_http)).is_err());
        let mut local = BASE.to_vec();
        local[0] = ("FA_PUBLIC_URL", "http://localhost:8080");
        assert!(Settings::from_lookup(lookup(&local)).is_ok());
        let mut half_google = BASE.to_vec();
        half_google.push(("FA_GOOGLE_CLIENT_ID", "client"));
        assert!(matches!(
            Settings::from_lookup(lookup(&half_google)),
            Err(ConfigError::Missing("FA_GOOGLE_CLIENT_SECRET"))
        ));
        let mut sub_path = BASE.to_vec();
        sub_path[0] = ("FA_PUBLIC_URL", "https://example.org/family/");
        assert!(Settings::from_lookup(lookup(&sub_path)).is_err());
    }
}
