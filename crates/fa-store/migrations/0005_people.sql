-- People: households, guardian links, delegate grants, enrolled devices and
-- PIN state (WP-2.1). Times are RFC 3339 UTC strings, as in 0001.

CREATE TABLE households (
    id         TEXT PRIMARY KEY NOT NULL CHECK (id LIKE 'h\_%' ESCAPE '\'),
    name       TEXT NOT NULL,
    created_at TEXT NOT NULL,
    updated_at TEXT NOT NULL
) STRICT;

CREATE TABLE household_members (
    household_id TEXT NOT NULL REFERENCES households (id) ON DELETE CASCADE,
    member_id    TEXT NOT NULL REFERENCES members (id) ON DELETE CASCADE,
    created_at   TEXT NOT NULL,
    PRIMARY KEY (household_id, member_id)
) STRICT;

CREATE INDEX household_members_member ON household_members (member_id);

-- A guardian may act for the child. Child profiles are role 'child'; the
-- server checks the roles, the table only keeps the link.
CREATE TABLE guardianships (
    guardian_id TEXT NOT NULL REFERENCES members (id) ON DELETE CASCADE,
    child_id    TEXT NOT NULL REFERENCES members (id) ON DELETE CASCADE,
    created_at  TEXT NOT NULL,
    PRIMARY KEY (guardian_id, child_id),
    CHECK (guardian_id <> child_id)
) STRICT;

CREATE INDEX guardianships_child ON guardianships (child_id);

-- One adult lets another act as them for one plugin. A withdrawn grant keeps
-- its row (`revoked_at`) so the audit log can still name it.
CREATE TABLE delegations (
    id          TEXT PRIMARY KEY NOT NULL CHECK (id LIKE 'dlg\_%' ESCAPE '\'),
    owner_id    TEXT NOT NULL REFERENCES members (id) ON DELETE CASCADE,
    delegate_id TEXT NOT NULL REFERENCES members (id) ON DELETE CASCADE,
    plugin      TEXT NOT NULL,
    created_at  TEXT NOT NULL,
    revoked_at  TEXT,
    CHECK (owner_id <> delegate_id)
) STRICT;

CREATE UNIQUE INDEX delegations_active
    ON delegations (owner_id, delegate_id, plugin) WHERE revoked_at IS NULL;
CREATE INDEX delegations_delegate ON delegations (delegate_id);

-- Enrolled devices. Only the SHA-256 of the device cookie's token is kept.
CREATE TABLE devices (
    id           TEXT PRIMARY KEY NOT NULL CHECK (id LIKE 'dev\_%' ESCAPE '\'),
    name         TEXT NOT NULL,
    kind         TEXT NOT NULL CHECK (kind IN ('personal', 'shared')),
    -- A personal device belongs to one member and offers only their profile.
    member_id    TEXT REFERENCES members (id) ON DELETE CASCADE,
    token_hash   TEXT NOT NULL UNIQUE,
    enrolled_by  TEXT REFERENCES members (id) ON DELETE SET NULL,
    created_at   TEXT NOT NULL,
    last_seen_at TEXT NOT NULL,
    revoked_at   TEXT,
    CHECK ((kind = 'personal') = (member_id IS NOT NULL))
) STRICT;

-- PIN sessions remember the device they came from; ending the device ends them.
ALTER TABLE sessions ADD COLUMN device_id TEXT REFERENCES devices (id) ON DELETE CASCADE;
CREATE INDEX sessions_device ON sessions (device_id);

-- PIN lockout state and the per-member "PIN allowed" flag for adults
-- (off by default; children always may use a PIN).
CREATE TABLE pin_state (
    member_id    TEXT PRIMARY KEY NOT NULL REFERENCES members (id) ON DELETE CASCADE,
    allowed      INTEGER NOT NULL DEFAULT 0 CHECK (allowed IN (0, 1)),
    failed_count INTEGER NOT NULL DEFAULT 0,
    locked       INTEGER NOT NULL DEFAULT 0 CHECK (locked IN (0, 1))
) STRICT;
