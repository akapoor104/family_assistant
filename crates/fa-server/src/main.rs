//! The `fa-server` binary. Settings come from `FA_*` environment variables;
//! see `fa_server::config` for the list.

use std::net::SocketAddr;
use std::time::Duration;

use anyhow::Context;
use fa_server::plugins::Plugins;
use fa_server::{AppState, Settings, bootstrap, keyfile, router, system_clock};
use fa_store::Store;
use tracing_subscriber::EnvFilter;

/// Expired sessions, unused attachments and old audit entries are swept this often.
const SWEEP_EVERY: Duration = Duration::from_secs(3600);

/// Old finished work is pruned this often (`fa-cli prune` does it by hand).
const PRUNE_EVERY: Duration = Duration::from_secs(24 * 3600);

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    tracing_subscriber::fmt()
        .with_env_filter(
            EnvFilter::try_from_default_env().unwrap_or_else(|_| EnvFilter::new("info")),
        )
        .init();

    let settings = Settings::from_lookup(|name| std::env::var(name).ok())?;
    let key = keyfile::read_master_key(&settings.master_key_file)
        .with_context(|| format!("master key {}", settings.master_key_file.display()))?;
    std::fs::create_dir_all(&settings.data_dir)
        .with_context(|| format!("data folder {}", settings.data_dir.display()))?;
    let store = Store::open(&settings.data_dir.join("fa.db"), &key)
        .await
        .context("opening the database")?;
    drop(key);

    let clock = system_clock();
    match &settings.first_admin {
        Some((email, name)) => {
            if let Some(admin) = bootstrap::ensure_first_admin(&store, email, name, clock()).await?
            {
                tracing::info!(member = %admin.id, "first admin created");
            }
        }
        None => {
            if store.members().list().await?.is_empty() {
                tracing::warn!("no members yet and FA_ADMIN_EMAIL is not set: nobody can sign in");
            }
        }
    }
    if settings.server.google.is_none() {
        tracing::warn!("FA_GOOGLE_CLIENT_ID is not set: Google sign-in is off");
    }

    let sweeper = {
        let store = store.clone();
        let clock = clock.clone();
        tokio::spawn(async move {
            let mut tick = tokio::time::interval(SWEEP_EVERY);
            let mut last_prune: Option<std::time::Instant> = None;
            loop {
                tick.tick().await;
                // Finished events, jobs and the like older than 90 days: once
                // a day, and once at start-up (WP-6.8).
                if last_prune.is_none_or(|t| t.elapsed() >= PRUNE_EVERY) {
                    last_prune = Some(std::time::Instant::now());
                    match fa_store::housekeeping::prune_all(&store, clock(), false).await {
                        Ok(r) if r.total() > 0 => tracing::info!(?r, "old finished work removed"),
                        Ok(_) => {}
                        Err(e) => tracing::error!(error = %e, "daily pruning failed"),
                    }
                }
                match store.sessions().delete_expired(clock()).await {
                    Ok(n) if n > 0 => tracing::info!(count = n, "expired sessions removed"),
                    Ok(_) => {}
                    Err(e) => tracing::error!(error = %e, "session sweep failed"),
                }
                match store.files().sweep(clock()).await {
                    Ok(n) if n > 0 => tracing::info!(count = n, "unused attachments removed"),
                    Ok(_) => {}
                    Err(e) => tracing::error!(error = %e, "attachment sweep failed"),
                }
                // The audit log is kept for two years (ARCHITECTURE section 14).
                match store.audit().prune(clock()).await {
                    Ok(n) if n > 0 => tracing::info!(count = n, "old audit entries removed"),
                    Ok(_) => {}
                    Err(e) => tracing::error!(error = %e, "audit sweep failed"),
                }
            }
        })
    };

    let plugins = Plugins::open(
        store.clone(),
        &settings.data_dir,
        settings.server.timezone.name(),
    )
    .await
    .context("starting the plugin host")?;
    plugins.scan(&clock).await;
    let watcher = plugins.spawn_watcher(clock.clone());

    // Events and schedules. Started after the first scan so the live
    // manifests are known; the worker also resumes deliveries that were
    // pending when the server last stopped.
    // The decision gateway: the local model, Jev and a cloud model, each
    // off unless configured. It is built before the bus because the bus adds
    // its results to `decide.result` events; its worker publishes them.
    let gateway = fa_server::decide::build(store.clone(), &settings.gateway, clock.clone())
        .context("starting the decision gateway")?;
    if settings.gateway.local.is_none() {
        tracing::info!("FA_LOCAL_MODEL_URL is not set: the local model is off");
    }
    plugins.attach_gateway(gateway.clone());

    let bus = fa_server::bus::build_with_gateway(
        store.clone(),
        plugins.registry().clone(),
        settings.server.timezone,
        clock.clone(),
        Some(gateway.clone()),
    );
    plugins.attach_bus(bus.clone());
    let bus_worker = bus.spawn();
    let gateway_worker =
        gateway.spawn_worker(fa_server::decide::BusSink::sink(bus.clone(), clock.clone()));

    // Notifications: the inbox, email and web push. The worker sends what
    // preferences ask for; sensitive items go out under a generic title.
    let notifier = fa_server::notify::build(store.clone(), &settings, clock.clone(), clock())
        .await
        .context("starting notifications")?;
    if settings.smtp.is_none() {
        tracing::info!("FA_SMTP_HOST is not set: the email channel is off");
    }
    plugins.attach_notifier(notifier.clone());
    plugins.set_admin_alerts(std::sync::Arc::new(fa_server::health::NotifyAlerts(
        notifier.clone(),
    )));
    // The 80% and 100% budget notices go to the admins through it.
    gateway
        .budget()
        .set_notices(std::sync::Arc::new(fa_server::budget_api::BudgetAlerts(
            notifier.clone(),
        )));
    let notify_worker = notifier.spawn();

    // An overdue backup is an "action needed" alert, at most once a day. The
    // time of the last alert is kept in memory: after a restart it may alert
    // again (DECISIONS 232).
    let backup_watch = {
        let notifier = notifier.clone();
        let clock = clock.clone();
        let dir = settings.server.backup_dir.clone();
        let store = store.clone();
        tokio::spawn(async move {
            let mut tick = tokio::time::interval(SWEEP_EVERY);
            let mut last_alert = None;
            loop {
                tick.tick().await;
                // A failed copy to Google Drive is recorded in the database by
                // `fa-cli backup --drive` (DECISIONS 295); its alert time
                // is stored with it.
                fa_server::health::alert_if_drive_backup_failed(&store, clock(), &notifier).await;
                fa_server::health::alert_if_backup_overdue(
                    dir.as_deref(),
                    clock(),
                    &mut last_alert,
                    &notifier,
                )
                .await;
            }
        })
    };

    // "Your review is ready" notices on the first day of a month, quarter and
    // year. Frequent sweep; each member is told once per period (DECISIONS 710).
    let review_notices = {
        let store = store.clone();
        let notifier = notifier.clone();
        let clock = clock.clone();
        let tz = settings.server.timezone;
        tokio::spawn(async move {
            let mut tick = tokio::time::interval(Duration::from_secs(600));
            loop {
                tick.tick().await;
                fa_server::reviews::announce_due(&store, &notifier, clock(), tz).await;
            }
        })
    };

    // Tasks: plugins and the routes share one service, which publishes
    // `task.*` events on the bus and sends reminders through the notifier
    // (set before the ticker starts: only the first `set_reminders` counts).
    let tasks = fa_bus::Tasks::new(store.clone(), settings.server.timezone);
    tasks.attach_bus(bus.clone());
    tasks.set_reminders(std::sync::Arc::new(fa_server::notify::TaskNotices(
        notifier.clone(),
    )));
    plugins.attach_tasks(tasks.clone());
    let reminder_ticker = {
        let tasks = tasks.clone();
        let clock = clock.clone();
        tokio::spawn(async move {
            let mut tick = tokio::time::interval(Duration::from_secs(60));
            loop {
                tick.tick().await;
                if let Err(e) = tasks.remind_due(clock()).await {
                    tracing::error!(error = %e, "task reminders failed");
                }
            }
        })
    };

    // Google Calendar and Tasks sync: off unless the Google client is set.
    // Members opt in from Settings; the worker only touches members who did.
    let google = fa_server::google::build(
        store.clone(),
        &settings.server,
        notifier.clone(),
        clock.clone(),
    )
    .map_err(|e| anyhow::anyhow!("Google sync: {e}"))?;
    let google_worker = google.as_ref().map(|g| g.sync().spawn());

    let state = AppState::new(store.clone(), settings.server.clone(), clock)?;
    if let Some(google) = google {
        state.set_google(google);
    }
    state.set_notifier(notifier);
    state.set_tasks(tasks);
    state.set_plugins(plugins);

    // Family feed: turn new `goal.milestone.reached` events into feed items
    // within minutes, not only when someone opens the feed (DECISIONS 730);
    // and tell people about missed check-ins.
    let milestone_ticker = {
        let state = state.clone();
        tokio::spawn(async move {
            let mut tick = tokio::time::interval(Duration::from_secs(120));
            loop {
                tick.tick().await;
                if let Err(e) = fa_server::feed::ingest_milestones(&state).await {
                    tracing::warn!(error = %e, "feed milestones were not read");
                }
                // Missed health check-ins, to the people the member shares
                // with (DECISIONS 556).
                if let Err(e) = fa_server::checkins::announce_missed(&state).await {
                    tracing::warn!(error = %e, "missed check-ins were not read");
                }
            }
        })
    };
    let listener = tokio::net::TcpListener::bind(settings.listen)
        .await
        .with_context(|| format!("binding {}", settings.listen))?;
    tracing::info!(
        listen = %settings.listen,
        public_url = %settings.server.public_url,
        "fa-server {} ready",
        env!("CARGO_PKG_VERSION")
    );
    axum::serve(
        listener,
        router(state).into_make_service_with_connect_info::<SocketAddr>(),
    )
    .with_graceful_shutdown(shutdown_signal())
    .await?;

    sweeper.abort();
    backup_watch.abort();
    review_notices.abort();
    milestone_ticker.abort();
    watcher.abort();
    bus_worker.abort();
    gateway_worker.abort();
    notify_worker.abort();
    reminder_ticker.abort();
    if let Some(worker) = google_worker {
        worker.abort();
    }
    store.close().await;
    tracing::info!("stopped");
    Ok(())
}

async fn shutdown_signal() {
    let ctrl_c = async {
        let _ = tokio::signal::ctrl_c().await;
    };
    #[cfg(unix)]
    let term = async {
        match tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate()) {
            Ok(mut s) => {
                s.recv().await;
            }
            Err(_) => std::future::pending().await,
        }
    };
    #[cfg(not(unix))]
    let term = std::future::pending::<()>();
    tokio::select! {
        () = ctrl_c => {},
        () = term => {},
    }
}
