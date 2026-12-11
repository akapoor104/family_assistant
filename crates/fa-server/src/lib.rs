//! HTTP API, Google login, sessions and the web app host.
//!
//! The binary (`main.rs`) reads its settings from the environment, opens the
//! store and serves [`router`]. Everything else lives here so the integration
//! tests can drive the same router against a fake identity provider.
//!
//! This package (WP-0.5) provides:
//!
//! - Google sign-in (OpenID Connect code flow with PKCE, state and nonce),
//!   limited to member emails on the allow-list;
//! - server-side sessions behind an opaque cookie;
//! - cross-site request protection on every state-changing request;
//! - a rate limit on the login routes;
//! - the built web app from `web/build`, with `200.html` as the fallback;
//! - `GET /api/health` and `GET /api/me`.
//!
//! WP-1.7 adds the plugin host ([`plugins::Plugins`]) and the plugin routes
//! (`/api/plugins/*`, `/api/stream`, `/api/admin/plugins/*`); WP-1.9 adds
//! attachments (`/api/files`). WP-2.1 adds members, households and guardian
//! links ([`people`]), enrolled devices and PIN login (`devices_api`) and
//! delegate grants (`delegates_api`); WP-2.4 adds the event bus glue ([`bus`]);
//! WP-2.8 adds failure handling ([`health`]) and the System screen's routes
//! (`/api/admin/system`, `/api/admin/dead-letters`, plugin resume).
//! WP-2.6 adds notifications ([`notify`], `/api/notifications/*`).
//! WP-2.5 adds tasks (`tasks_api`). WP-3.3 adds the Google Calendar and Tasks
//! connection ([`google`], `/api/google/*`). WP-4.3 adds the AI budget
//! ([`budget_api`], `/api/admin/ai/budget`). WP-4.6 adds voice ([`speech`],
//! `/api/intake/audio`, `/api/intake/voice`).

mod api;
mod auth;
pub mod bootstrap;
pub mod budget_api;
pub mod bus;
pub mod checkins;
mod clock;
pub mod config;
mod consent;
mod cookies;
mod csrf;
pub mod decide;
mod delegates_api;
mod devices_api;
mod enablement;
mod error;
pub mod feed;
pub mod feedback;
mod files_api;
pub mod google;
pub mod health;
mod hub_api;
mod intake_api;
pub mod keyfile;
mod member_data_api;
pub mod notify;
mod notify_api;
mod oidc;
mod people;
mod pin;
mod plugin_api;
pub mod plugins;
mod rate_limit;
pub mod reviews;
mod reviews_api;
mod session;
mod sharing_api;
mod speech;
mod system_api;
mod tasks_api;
mod web;

use std::sync::Arc;

use axum::Router;
use axum::http::{HeaderName, HeaderValue, header};
use axum::middleware;
use fa_store::Store;
use tower_http::set_header::SetResponseHeaderLayer;

pub use clock::{Clock, system_clock};
pub use config::{
    ConfigError, GoogleConfig, IntakeLimits, LoginLimits, SecretString, ServerConfig, Settings,
    SpeechConfig,
};
pub use error::ApiError;
pub use session::CurrentSession;

use auth::PendingLogins;
use oidc::OidcClient;
use rate_limit::RateLimiter;

/// Shared state behind every request. Cheap to clone.
#[derive(Clone)]
pub struct AppState {
    inner: Arc<Inner>,
}

struct Inner {
    store: Store,
    config: ServerConfig,
    clock: Clock,
    oidc: Option<OidcClient>,
    pending: PendingLogins,
    login_limiter: RateLimiter,
    /// Per-member limits on `/api/intake` and `/api/intake/audio`.
    intake_limiter: RateLimiter,
    audio_limiter: RateLimiter,
    /// The speech server, if configured.
    speech: Option<speech::Speech>,
    /// Held while a PIN attempt is checked and counted, so they run one at a time.
    pin_attempts: tokio::sync::Mutex<()>,
    /// `scheme://host[:port]` of the public URL, for the origin check.
    origin: String,
    /// Cookies get `Secure` and the `__Host-` prefix when served over HTTPS.
    secure_cookies: bool,
    /// The plugin host, once started (`AppState::set_plugins`).
    plugins: std::sync::OnceLock<plugins::Plugins>,
    /// The notifier, once started (`AppState::set_notifier`).
    notifier: std::sync::OnceLock<fa_notify::Notifier>,
    /// The tasks service (`AppState::set_tasks`); a plain one until then.
    tasks: std::sync::OnceLock<fa_bus::Tasks>,
    /// Google Calendar and Tasks sync, once built (`AppState::set_google`).
    google: std::sync::OnceLock<google::GoogleSupport>,
    /// Google consents waiting for their callback.
    connects: google::PendingConnects,
}

impl AppState {
    /// Builds the state. Fails if the configuration is inconsistent.
    pub fn new(store: Store, config: ServerConfig, clock: Clock) -> Result<Self, ConfigError> {
        config.validate()?;
        let origin = config.public_url.origin().ascii_serialization();
        let secure_cookies = config.public_url.scheme() == "https";
        let oidc = config
            .google
            .clone()
            .map(|google| OidcClient::new(google, config.callback_url()))
            .transpose()?;
        let login_limiter = RateLimiter::new(config.login_limits);
        let per_member = |n: u32| {
            RateLimiter::new(LoginLimits {
                per_client: n,
                global: u32::MAX,
                window: std::time::Duration::from_secs(60),
            })
        };
        let intake_limiter = per_member(config.intake_limits.text_per_minute);
        let audio_limiter = per_member(config.intake_limits.audio_per_minute);
        let speech = config.speech.clone().map(speech::Speech::new).transpose()?;
        Ok(Self {
            inner: Arc::new(Inner {
                store,
                config,
                clock,
                oidc,
                pending: PendingLogins::default(),
                login_limiter,
                intake_limiter,
                audio_limiter,
                speech,
                pin_attempts: tokio::sync::Mutex::new(()),
                origin,
                secure_cookies,
                plugins: std::sync::OnceLock::new(),
                notifier: std::sync::OnceLock::new(),
                tasks: std::sync::OnceLock::new(),
                google: std::sync::OnceLock::new(),
                connects: google::PendingConnects::default(),
            }),
        })
    }

    /// The store.
    #[must_use]
    pub fn store(&self) -> &Store {
        &self.inner.store
    }

    /// Attaches the plugin host. Without it the plugin routes answer `503`.
    /// Only the first call has an effect.
    pub fn set_plugins(&self, plugins: plugins::Plugins) {
        let _ = self.inner.plugins.set(plugins);
    }

    /// The plugin host, if attached.
    #[must_use]
    pub fn plugins(&self) -> Option<&plugins::Plugins> {
        self.inner.plugins.get()
    }

    /// Attaches the notifier. Without it `/api/notifications/*` answers `503`.
    /// Only the first call has an effect.
    pub fn set_notifier(&self, notifier: fa_notify::Notifier) {
        let _ = self.inner.notifier.set(notifier);
    }

    /// The notifier, if attached.
    #[must_use]
    pub fn notifier(&self) -> Option<&fa_notify::Notifier> {
        self.inner.notifier.get()
    }

    /// Attaches the tasks service that also has the bus and reminders wired
    /// (`main`). Only the first call, before the first use, has an effect.
    pub fn set_tasks(&self, tasks: fa_bus::Tasks) {
        let _ = self.inner.tasks.set(tasks);
    }

    /// Attaches Google Calendar and Tasks support. Without it `/api/google`
    /// says it is unavailable. Only the first call has an effect.
    pub fn set_google(&self, google: google::GoogleSupport) {
        let _ = self.inner.google.set(google);
    }

    /// Google Calendar and Tasks support, if attached.
    #[must_use]
    pub fn google(&self) -> Option<&google::GoogleSupport> {
        self.inner.google.get()
    }

    /// The tasks service. Without `set_tasks` it has no bus and no reminders.
    #[must_use]
    pub fn tasks(&self) -> fa_bus::Tasks {
        self.inner
            .tasks
            .get_or_init(|| {
                fa_bus::Tasks::new(self.inner.store.clone(), self.inner.config.timezone)
            })
            .clone()
    }

    fn now(&self) -> fa_core::Timestamp {
        (self.inner.clock)()
    }

    fn config(&self) -> &ServerConfig {
        &self.inner.config
    }
}

impl std::fmt::Debug for AppState {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("AppState").finish_non_exhaustive()
    }
}

/// The whole HTTP surface: `/auth/*`, `/api/*` and the web app.
pub fn router(state: AppState) -> Router {
    let no_store = SetResponseHeaderLayer::overriding(
        header::CACHE_CONTROL,
        HeaderValue::from_static("no-store"),
    );
    let dynamic = Router::new()
        .nest("/auth", auth::routes())
        .nest("/api", api::routes())
        .layer(no_store);

    Router::new()
        .merge(dynamic)
        .fallback_service(web::static_files(&state.inner.config.web_dir))
        .layer(middleware::from_fn_with_state(state.clone(), csrf::protect))
        .layer(SetResponseHeaderLayer::if_not_present(
            header::X_CONTENT_TYPE_OPTIONS,
            HeaderValue::from_static("nosniff"),
        ))
        .layer(SetResponseHeaderLayer::if_not_present(
            header::X_FRAME_OPTIONS,
            HeaderValue::from_static("DENY"),
        ))
        .layer(SetResponseHeaderLayer::if_not_present(
            header::REFERRER_POLICY,
            HeaderValue::from_static("same-origin"),
        ))
        .layer(SetResponseHeaderLayer::if_not_present(
            HeaderName::from_static("cross-origin-opener-policy"),
            HeaderValue::from_static("same-origin"),
        ))
        .with_state(state)
}
