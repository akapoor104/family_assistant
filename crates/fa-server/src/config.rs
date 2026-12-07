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
        server.validate()?;

        Ok(Self {
            listen,
            data_dir,
            master_key_file,
            first_admin,
            server,
            smtp,
        })
    }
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
