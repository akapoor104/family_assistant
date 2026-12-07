-- Event bus and scheduler (WP-2.4).
--
-- An event is stored as published. Sensitive events are refused before they
-- get here (DECISIONS 81); the CHECK keeps it that way. `created_at` is when
-- the bus accepted it and drives the 90-day pruning.
CREATE TABLE events (
    id         TEXT PRIMARY KEY CHECK (id LIKE 'evt\_%' ESCAPE '\'),
    topic      TEXT NOT NULL,
    owner      TEXT NOT NULL CHECK (owner LIKE 'm\_%' ESCAPE '\' OR owner LIKE 'h\_%' ESCAPE '\'),
    source     TEXT NOT NULL,
    data_class TEXT NOT NULL CHECK (data_class IN ('public', 'personal')),
    at         TEXT NOT NULL,
    payload    TEXT NOT NULL,
    created_at TEXT NOT NULL
) STRICT;

CREATE INDEX events_created ON events (created_at);

-- One row per (event, subscribing plugin). `pending` rows are retried at
-- `next_attempt_at`; the others are final until an admin retries a dead one.
CREATE TABLE event_deliveries (
    event_id        TEXT NOT NULL REFERENCES events (id) ON DELETE CASCADE,
    subscriber      TEXT NOT NULL,
    state           TEXT NOT NULL CHECK (state IN ('pending', 'delivered', 'skipped', 'dead', 'discarded')),
    attempts        INTEGER NOT NULL DEFAULT 0,
    next_attempt_at TEXT NOT NULL,
    last_error      TEXT,
    finished_at     TEXT,
    PRIMARY KEY (event_id, subscriber)
) STRICT;

CREATE INDEX event_deliveries_due ON event_deliveries (state, next_attempt_at);

-- Deliveries that failed every retry, for the System screen.
CREATE TABLE dead_letters (
    event_id   TEXT NOT NULL,
    subscriber TEXT NOT NULL,
    attempts   INTEGER NOT NULL,
    error      TEXT NOT NULL,
    died_at    TEXT NOT NULL,
    PRIMARY KEY (event_id, subscriber),
    FOREIGN KEY (event_id, subscriber) REFERENCES event_deliveries (event_id, subscriber) ON DELETE CASCADE
) STRICT;

-- Every failed delivery attempt, so the number of failures per plugin in a
-- window can be counted (WP-2.8 suspends after 5 in 10 minutes).
CREATE TABLE delivery_failures (
    id         INTEGER PRIMARY KEY,
    subscriber TEXT NOT NULL,
    event_id   TEXT NOT NULL,
    at         TEXT NOT NULL,
    error      TEXT NOT NULL
) STRICT;

CREATE INDEX delivery_failures_by_plugin ON delivery_failures (subscriber, at);

-- Registered recurring triggers, kept in step with the live manifests.
-- `every` and `at` are as in the manifest; a change to either restarts the
-- schedule. `next_fire_at` is UTC.
CREATE TABLE schedules (
    plugin       TEXT NOT NULL,
    name         TEXT NOT NULL,
    every        TEXT NOT NULL,
    at           TEXT,
    next_fire_at TEXT NOT NULL,
    last_fired_at TEXT,
    PRIMARY KEY (plugin, name)
) STRICT;
