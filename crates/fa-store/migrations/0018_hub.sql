-- Hub displays (WP-6.2): wall screens that show one household's summary-level
-- page. A display is created by an admin with a one-time enrol code; opening
-- the code on the screen turns it into a long-lived device token. Only
-- SHA-256 hashes of the code and the token are kept. A display is never a
-- member and never holds a session.
CREATE TABLE hub_displays (
    id              TEXT PRIMARY KEY NOT NULL CHECK (id LIKE 'hub\_%' ESCAPE '\'),
    name            TEXT NOT NULL,
    household_id    TEXT NOT NULL REFERENCES households (id) ON DELETE CASCADE,
    enrolled_by     TEXT REFERENCES members (id) ON DELETE SET NULL,
    code_hash       TEXT UNIQUE,
    code_expires_at TEXT,
    token_hash      TEXT UNIQUE,
    created_at      TEXT NOT NULL,
    last_seen_at    TEXT,
    revoked_at      TEXT
) STRICT;
