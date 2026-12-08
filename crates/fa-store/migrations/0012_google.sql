-- Google grants and sync state (WP-3.3).
--
-- One grant per member: Google issues one refresh token per member and
-- client, and incremental authorisation (`include_granted_scopes`) adds
-- scopes to it. `scopes` is a sorted, space-separated list of short names
-- (`calendar`, `tasks`, `drive`); the refresh token itself is in `secrets`
-- under `google.refresh:<member>`, encrypted like every other secret.
-- Drive backup (WP-3.4) reuses this table with the `drive` scope.
CREATE TABLE google_grants (
    member     TEXT PRIMARY KEY NOT NULL REFERENCES members (id) ON DELETE CASCADE,
    scopes     TEXT NOT NULL CHECK (scopes <> ''),
    status     TEXT NOT NULL CHECK (status IN ('ok', 'broken')),
    broken_at  TEXT,
    created_at TEXT NOT NULL,
    updated_at TEXT NOT NULL
) STRICT;

-- The token goes with the grant, including when a member is deleted.
CREATE TRIGGER google_grants_secret AFTER DELETE ON google_grants
BEGIN
    DELETE FROM secrets WHERE name = 'google.refresh:' || lower(old.member);
END;

-- When the next calendar/tasks sync for a member may run, and how it went.
CREATE TABLE google_sync_state (
    member          TEXT PRIMARY KEY NOT NULL REFERENCES members (id) ON DELETE CASCADE,
    failures        INTEGER NOT NULL DEFAULT 0,
    next_attempt_at TEXT,
    last_synced_at  TEXT,
    notified_broken INTEGER NOT NULL DEFAULT 0
) STRICT;

-- What was mirrored: one row per task and Google service. `fingerprint` is a
-- hash of what was sent, so an unchanged task costs no request. No task text
-- is kept here, and no foreign key to `tasks`: a deleted task's row must
-- survive until its remote copy is deleted.
CREATE TABLE google_sync_items (
    member      TEXT NOT NULL REFERENCES members (id) ON DELETE CASCADE,
    task_id     TEXT NOT NULL,
    service     TEXT NOT NULL CHECK (service IN ('calendar', 'tasks')),
    external_id TEXT NOT NULL,
    fingerprint TEXT NOT NULL,
    synced_at   TEXT NOT NULL,
    PRIMARY KEY (member, task_id, service)
) STRICT;
