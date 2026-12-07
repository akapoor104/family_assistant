-- Base tables: members, sessions, secrets (WP-0.3).
-- Times are RFC 3339 strings in UTC with millisecond precision, so text
-- order is time order.

CREATE TABLE members (
    id             TEXT PRIMARY KEY NOT NULL CHECK (id LIKE 'm\_%' ESCAPE '\'),
    name           TEXT NOT NULL,
    role           TEXT NOT NULL CHECK (role IN ('admin', 'adult', 'child')),
    mode           TEXT NOT NULL CHECK (mode IN ('standard', 'kid', 'senior', 'hub')),
    birth_year     INTEGER,
    -- Lower-cased; the Google sign-in allow-list matches on it.
    email          TEXT UNIQUE,
    -- Google OpenID Connect `sub`, set on first sign-in.
    google_subject TEXT UNIQUE,
    -- PIN hash produced by the server; the store never sees a PIN.
    pin_hash       TEXT,
    created_at     TEXT NOT NULL,
    updated_at     TEXT NOT NULL
) STRICT;

CREATE TABLE sessions (
    -- SHA-256 of the opaque cookie token, hex. The token itself is never stored.
    token_hash     TEXT PRIMARY KEY NOT NULL,
    member_id      TEXT NOT NULL REFERENCES members (id) ON DELETE CASCADE,
    created_at     TEXT NOT NULL,
    last_seen_at   TEXT NOT NULL,
    expires_at     TEXT NOT NULL,
    -- Last Google sign-in on this session; sensitive actions need a recent one.
    google_auth_at TEXT
) STRICT;

CREATE INDEX sessions_member ON sessions (member_id);
CREATE INDEX sessions_expiry ON sessions (expires_at);

CREATE TABLE secrets (
    name       TEXT PRIMARY KEY NOT NULL,
    -- Format version, nonce and authenticated ciphertext; see fa_store::crypto.
    ciphertext BLOB NOT NULL,
    created_at TEXT NOT NULL,
    updated_at TEXT NOT NULL
) STRICT;
