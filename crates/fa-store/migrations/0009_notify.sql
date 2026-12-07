-- Notifications (WP-2.6).
--
-- `content` is a sealed JSON object {title, body, link, public_title}: the
-- in-app inbox is the only place the full text of a sensitive item lives.
-- Only `id`, severity, class, source and category are readable in the clear;
-- the category is the plugin's family, used to pick a generic title.
CREATE TABLE notifications (
    id          TEXT PRIMARY KEY CHECK (id LIKE 'ntf\_%' ESCAPE '\'),
    member      TEXT NOT NULL REFERENCES members (id) ON DELETE CASCADE,
    severity    TEXT NOT NULL CHECK (severity IN ('info', 'action_needed', 'urgent')),
    data_class  TEXT NOT NULL CHECK (data_class IN ('public', 'personal', 'sensitive')),
    source      TEXT NOT NULL,
    category    TEXT,
    content     BLOB NOT NULL,
    read_at     TEXT,
    archived_at TEXT,
    created_at  TEXT NOT NULL
) STRICT;

CREATE INDEX notifications_member ON notifications (member, created_at, id);

-- One row per outside channel and target: email has the target 'email',
-- web push has one row per subscription. `pending` rows are due at
-- `next_attempt_at` (also used to hold a row until quiet hours end);
-- `digest` rows wait for the member's daily digest, due at its next send time.
CREATE TABLE notification_deliveries (
    notification_id TEXT NOT NULL REFERENCES notifications (id) ON DELETE CASCADE,
    channel         TEXT NOT NULL CHECK (channel IN ('email', 'push')),
    target          TEXT NOT NULL,
    state           TEXT NOT NULL CHECK (state IN ('pending', 'digest', 'sent', 'failed', 'skipped')),
    attempts        INTEGER NOT NULL DEFAULT 0,
    next_attempt_at TEXT NOT NULL,
    detail          TEXT,
    updated_at      TEXT NOT NULL,
    PRIMARY KEY (notification_id, channel, target)
) STRICT;

CREATE INDEX notification_deliveries_due ON notification_deliveries (state, next_attempt_at);

-- Per-member preferences as JSON (validated by fa-notify).
CREATE TABLE notification_prefs (
    member     TEXT PRIMARY KEY REFERENCES members (id) ON DELETE CASCADE,
    body       TEXT NOT NULL,
    updated_at TEXT NOT NULL
) STRICT;

-- One row per browser or phone that opted in to web push. The endpoint and
-- keys are sealed; `endpoint_hash` (SHA-256, hex) keeps one row per endpoint.
CREATE TABLE push_subscriptions (
    id            TEXT PRIMARY KEY CHECK (id LIKE 'psub\_%' ESCAPE '\'),
    member        TEXT NOT NULL REFERENCES members (id) ON DELETE CASCADE,
    endpoint_hash TEXT NOT NULL UNIQUE,
    sealed        BLOB NOT NULL,
    label         TEXT NOT NULL,
    created_at    TEXT NOT NULL
) STRICT;

CREATE INDEX push_subscriptions_member ON push_subscriptions (member);
