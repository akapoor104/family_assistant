//! Test-only server for the browser end-to-end suite (WP-6.8, DECISIONS 860).
//!
//! It is `main.rs` with one difference: the clock is fake. It starts at
//! `FA_E2E_START` (an RFC 3339 time), then runs at real speed (so rate-limit
//! windows and token lifetimes behave) and jumps forward when the suite says
//! so through a small control port (`FA_E2E_CONTROL`, default `127.0.0.1:18082`):
//!
//! | Request | Does |
//! |---|---|
//! | `GET /now` | The fake time, RFC 3339 |
//! | `POST /advance?minutes=N` | Moves the clock on in steps of at most an hour, running the bus, reminders and feed after each step |
//! | `POST /tick` | One pass of the bus, reminders, feed and Google sync at the current time |
//!
//! Everything else (router, store, plugins, gateway, notifications, Google
//! sync) is the production code, configured by the same `FA_*` variables.
//! The production binary does not contain this file: examples are not part of
//! `cargo build --release -p fa-server` or of the Docker image.

use std::net::SocketAddr;
use std::sync::{Arc, Mutex};

use anyhow::Context;
use axum::extract::{Query, State};
use axum::routing::{get, post};
use axum::{Json, Router};
use fa_server::plugins::Plugins;
use fa_server::{AppState, Clock, Settings, bootstrap, keyfile, router};
use fa_store::Store;
use serde::Deserialize;
use serde_json::{Value, json};
use tracing_subscriber::EnvFilter;

#[derive(Clone)]
struct Control {
    /// Time added by `advance`, on top of the real time elapsed since start.
    jump: Arc<Mutex<chrono::Duration>>,
    clock: Clock,
    bus: fa_bus::Bus,
    tasks: fa_bus::Tasks,
    sync: Option<fa_notify::google_sync::GoogleSync>,
    /// Held by whoever is running a bus pass: the worker below and `pass`
    /// never run one at the same time (two at once lock the database).
    bus_lock: Arc<tokio::sync::Mutex<()>>,
    state: AppState,
}

impl Control {
    async fn pass(&self) {
        // Twice: what the first pass delivers may publish more events.
        for _ in 0..2 {
            let _held = self.bus_lock.lock().await;
            if let Err(e) = self.bus.tick().await {
                tracing::error!(error = %e, "bus pass failed");
            }
        }
        if let Err(e) = self.tasks.remind_due((self.clock)()).await {
            tracing::error!(error = %e, "task reminders failed");
        }
        if let Err(e) = fa_server::feed::ingest_milestones(&self.state).await {
            tracing::warn!(error = %e, "feed milestones were not read");
        }
        if let Some(sync) = &self.sync {
            sync.pass_all().await;
        }
    }
}

#[derive(Deserialize)]
struct Advance {
    minutes: i64,
}

async fn now(State(c): State<Control>) -> Json<Value> {
    Json(json!({ "now": (c.clock)().to_rfc3339() }))
}

async fn advance(State(c): State<Control>, Query(q): Query<Advance>) -> Json<Value> {
    let mut left = q.minutes.max(0);
    while left > 0 {
        let step = left.min(60);
        *c.jump.lock().unwrap() += chrono::Duration::minutes(step);
        left -= step;
        c.pass().await;
    }
    Json(json!({ "now": (c.clock)().to_rfc3339() }))
}

async fn tick(State(c): State<Control>) -> Json<Value> {
    c.pass().await;
    Json(json!({ "now": (c.clock)().to_rfc3339() }))
}

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    tracing_subscriber::fmt()
        .with_env_filter(
            EnvFilter::try_from_default_env().unwrap_or_else(|_| EnvFilter::new("info")),
        )
        .init();

    let settings = Settings::from_lookup(|name| std::env::var(name).ok())?;
    let start = std::env::var("FA_E2E_START").context("FA_E2E_START is required")?;
    let start = chrono::DateTime::parse_from_rfc3339(&start).context("FA_E2E_START")?;
    let control_addr: SocketAddr = std::env::var("FA_E2E_CONTROL")
        .unwrap_or_else(|_| "127.0.0.1:18082".into())
        .parse()
        .context("FA_E2E_CONTROL")?;
    let key = keyfile::read_master_key(&settings.master_key_file)
        .with_context(|| format!("master key {}", settings.master_key_file.display()))?;
    std::fs::create_dir_all(&settings.data_dir)?;
    let store = Store::open(&settings.data_dir.join("fa.db"), &key)
        .await
        .context("opening the database")?;
    drop(key);

    let jump = Arc::new(Mutex::new(chrono::Duration::zero()));
    let clock: Clock = {
        let jump = jump.clone();
        let began = std::time::Instant::now();
        Arc::new(move || {
            let elapsed = chrono::Duration::from_std(began.elapsed()).unwrap_or_default();
            start + elapsed + *jump.lock().unwrap()
        })
    };
    if let Some((email, name)) = &settings.first_admin {
        bootstrap::ensure_first_admin(&store, email, name, clock()).await?;
    }

    let plugins = Plugins::open_with_clock(
        store.clone(),
        &settings.data_dir,
        settings.server.timezone.name(),
        clock.clone(),
    )
    .await
    .context("starting the plugin host")?;
    plugins.scan(&clock).await;
    let watcher = plugins.spawn_watcher(clock.clone());

    let gateway = fa_server::decide::build(store.clone(), &settings.gateway, clock.clone())
        .context("starting the decision gateway")?;
    plugins.attach_gateway(gateway.clone());
    let bus = fa_server::bus::build_with_gateway(
        store.clone(),
        plugins.registry().clone(),
        settings.server.timezone,
        clock.clone(),
        Some(gateway.clone()),
    );
    plugins.attach_bus(bus.clone());
    // The bus worker, as `Bus::spawn` runs it but sharing a lock with the
    // control port's passes.
    let bus_lock = Arc::new(tokio::sync::Mutex::new(()));
    let bus_worker = {
        let bus = bus.clone();
        let lock = bus_lock.clone();
        tokio::spawn(async move {
            loop {
                {
                    let _held = lock.lock().await;
                    if let Err(e) = bus.tick().await {
                        tracing::error!(error = %e, "bus pass failed");
                    }
                }
                tokio::time::sleep(std::time::Duration::from_millis(250)).await;
            }
        })
    };
    let gateway_worker =
        gateway.spawn_worker(fa_server::decide::BusSink::sink(bus.clone(), clock.clone()));

    let notifier = fa_server::notify::build(store.clone(), &settings, clock.clone(), clock())
        .await
        .context("starting notifications")?;
    plugins.attach_notifier(notifier.clone());
    plugins.set_admin_alerts(Arc::new(fa_server::health::NotifyAlerts(notifier.clone())));
    gateway
        .budget()
        .set_notices(Arc::new(fa_server::budget_api::BudgetAlerts(
            notifier.clone(),
        )));
    let notify_worker = notifier.spawn();

    let tasks = fa_bus::Tasks::new(store.clone(), settings.server.timezone);
    tasks.attach_bus(bus.clone());
    tasks.set_reminders(Arc::new(fa_server::notify::TaskNotices(notifier.clone())));
    plugins.attach_tasks(tasks.clone());

    let google = fa_server::google::build(
        store.clone(),
        &settings.server,
        notifier.clone(),
        clock.clone(),
    )
    .map_err(|e| anyhow::anyhow!("Google sync: {e}"))?;
    let google_sync = google.as_ref().map(|g| g.sync().clone());
    let google_worker = google.as_ref().map(|g| g.sync().spawn());

    let state = AppState::new(store.clone(), settings.server.clone(), clock.clone())?;
    if let Some(google) = google {
        state.set_google(google);
    }
    state.set_notifier(notifier);
    state.set_tasks(tasks.clone());
    state.set_plugins(plugins);

    let control = Control {
        jump,
        clock,
        bus,
        tasks,
        sync: google_sync,
        bus_lock,
        state: state.clone(),
    };
    let control_app = Router::new()
        .route("/now", get(now))
        .route("/advance", post(advance))
        .route("/tick", post(tick))
        .with_state(control);
    let control_listener = tokio::net::TcpListener::bind(control_addr).await?;
    let control_worker = tokio::spawn(async move {
        let _ = axum::serve(control_listener, control_app).await;
    });

    let listener = tokio::net::TcpListener::bind(settings.listen)
        .await
        .with_context(|| format!("binding {}", settings.listen))?;
    tracing::info!(listen = %settings.listen, control = %control_addr, "e2e server ready");
    axum::serve(
        listener,
        router(state).into_make_service_with_connect_info::<SocketAddr>(),
    )
    .with_graceful_shutdown(async {
        let _ = tokio::signal::ctrl_c().await;
    })
    .await?;

    watcher.abort();
    bus_worker.abort();
    gateway_worker.abort();
    notify_worker.abort();
    control_worker.abort();
    if let Some(w) = google_worker {
        w.abort();
    }
    store.close().await;
    Ok(())
}
