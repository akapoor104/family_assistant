//! Pruning with a fake clock: finished work older than 90 days goes,
//! everything pending or recent stays, the audit log keeps two years.

use fa_core::Timestamp;
use fa_store::housekeeping::prune_all;
use fa_store::{MasterKey, Store};

fn at(text: &str) -> Timestamp {
    chrono::DateTime::parse_from_rfc3339(text).unwrap()
}

async fn count(store: &Store, table: &str) -> i64 {
    let (n,): (i64,) = sqlx::query_as(sqlx::AssertSqlSafe(format!("SELECT COUNT(*) FROM {table}")))
        .fetch_one(store.pool())
        .await
        .unwrap();
    n
}

async fn event(store: &Store, id: &str, created: &str, delivery: Option<&str>) {
    sqlx::query(
        "INSERT INTO events (id, topic, owner, source, data_class, at, payload, created_at) \
         VALUES (?, 't.x', 'h_home1', 'core', 'public', ?, '{}', ?)",
    )
    .bind(id)
    .bind(created)
    .bind(created)
    .execute(store.pool())
    .await
    .unwrap();
    if let Some(state) = delivery {
        sqlx::query(
            "INSERT INTO event_deliveries (event_id, subscriber, state, next_attempt_at) \
             VALUES (?, 'plug', ?, ?)",
        )
        .bind(id)
        .bind(state)
        .bind(created)
        .execute(store.pool())
        .await
        .unwrap();
    }
}

async fn audit(store: &Store, at: &str) {
    sqlx::query("INSERT INTO audit (at, action, subject) VALUES (?, 'view', 'm_a')")
        .bind(at)
        .execute(store.pool())
        .await
        .unwrap();
}

async fn setup() -> Store {
    Store::open_in_memory(&MasterKey::from_bytes([3; 32]))
        .await
        .unwrap()
}

// "Now" is 2026-12-08. Ninety days earlier is 2026-09-09; two years earlier
// is 2024-12-08.
const NOW: &str = "2026-12-08T00:00:00Z";

#[tokio::test]
async fn old_delivered_events_go_and_pending_or_recent_ones_stay() {
    let store = setup().await;
    event(
        &store,
        "evt_old_done",
        "2026-09-08T23:00:00.000Z",
        Some("delivered"),
    )
    .await;
    event(
        &store,
        "evt_old_skip",
        "2026-06-01T00:00:00.000Z",
        Some("skipped"),
    )
    .await;
    event(
        &store,
        "evt_old_disc",
        "2026-06-01T00:00:00.000Z",
        Some("discarded"),
    )
    .await;
    event(
        &store,
        "evt_old_pend",
        "2026-06-01T00:00:00.000Z",
        Some("pending"),
    )
    .await;
    event(
        &store,
        "evt_old_dead",
        "2026-06-01T00:00:00.000Z",
        Some("dead"),
    )
    .await;
    event(
        &store,
        "evt_recent",
        "2026-09-10T00:00:00.000Z",
        Some("delivered"),
    )
    .await;
    sqlx::query(
        "INSERT INTO dead_letters (event_id, subscriber, attempts, error, died_at) \
         VALUES ('evt_old_dead', 'plug', 5, 'x', '2026-06-01T00:00:00.000Z')",
    )
    .execute(store.pool())
    .await
    .unwrap();

    let dry = prune_all(&store, at(NOW), true).await.unwrap();
    assert_eq!(dry.events, 3);
    assert_eq!(
        count(&store, "events").await,
        6,
        "a dry run deletes nothing"
    );

    let report = prune_all(&store, at(NOW), false).await.unwrap();
    assert_eq!(report, dry);
    assert_eq!(count(&store, "events").await, 3);
    // Deliveries went with their events; the dead one and its letter stayed.
    assert_eq!(count(&store, "event_deliveries").await, 3);
    assert_eq!(count(&store, "dead_letters").await, 1);
    // Nothing more to do.
    assert_eq!(prune_all(&store, at(NOW), false).await.unwrap().total(), 0);
}

#[tokio::test]
async fn a_later_clock_prunes_what_the_earlier_one_kept() {
    let store = setup().await;
    event(
        &store,
        "evt_recent",
        "2026-09-10T00:00:00.000Z",
        Some("delivered"),
    )
    .await;
    assert_eq!(prune_all(&store, at(NOW), false).await.unwrap().events, 0);
    let later = prune_all(&store, at("2026-12-10T00:00:00Z"), false)
        .await
        .unwrap();
    assert_eq!(later.events, 1);
}

#[tokio::test]
async fn audit_is_kept_for_two_years() {
    let store = setup().await;
    audit(&store, "2024-12-07T23:59:59.000Z").await;
    audit(&store, "2024-12-08T00:00:01.000Z").await;
    audit(&store, "2026-12-01T00:00:00.000Z").await;
    let report = prune_all(&store, at(NOW), false).await.unwrap();
    assert_eq!(report.audit, 1);
    assert_eq!(count(&store, "audit").await, 2);
}

#[tokio::test]
async fn expired_sessions_and_cache_go_live_ones_stay() {
    let store = setup().await;
    sqlx::query(
        "INSERT INTO members (id, name, role, mode, created_at, updated_at) \
         VALUES ('m_a', 'A', 'adult', 'standard', ?, ?)",
    )
    .bind(NOW)
    .bind(NOW)
    .execute(store.pool())
    .await
    .unwrap();
    for (hash, expires) in [
        ("h1", "2026-12-07T00:00:00.000Z"),
        ("h2", "2026-12-09T00:00:00.000Z"),
    ] {
        sqlx::query(
            "INSERT INTO sessions (token_hash, member_id, created_at, last_seen_at, expires_at) \
             VALUES (?, 'm_a', ?, ?, ?)",
        )
        .bind(hash)
        .bind(NOW)
        .bind(NOW)
        .bind(expires)
        .execute(store.pool())
        .await
        .unwrap();
    }
    for (key, expires) in [
        ("c1", "2026-12-07T00:00:00.000Z"),
        ("c2", "2026-12-09T00:00:00.000Z"),
    ] {
        sqlx::query(
            "INSERT INTO ai_cache (key, kind, value, created_at, expires_at) \
             VALUES (?, 'classify', x'00', ?, ?)",
        )
        .bind(key)
        .bind(NOW)
        .bind(expires)
        .execute(store.pool())
        .await
        .unwrap();
    }
    let report = prune_all(&store, at(NOW), false).await.unwrap();
    assert_eq!((report.sessions, report.ai_cache), (1, 1));
    assert_eq!(count(&store, "sessions").await, 1);
    assert_eq!(count(&store, "ai_cache").await, 1);
}
