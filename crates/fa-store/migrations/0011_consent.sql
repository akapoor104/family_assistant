-- Consent and audit (WP-2.3; DESIGN_SPEC section 5, ARCHITECTURE section 6).
--
-- `consent` holds the levels an owner set explicitly, one row per owner,
-- plugin and audience. No row means the default from DESIGN_SPEC section 5
-- applies; the rules that combine rows, defaults and the fixed rules live
-- in `fa-server` (`consent.rs`), never here.
CREATE TABLE consent (
    -- The owner: a member, or a household (owned jointly by its adults).
    owner    TEXT NOT NULL CHECK (owner LIKE 'm\_%' ESCAPE '\' OR owner LIKE 'h\_%' ESCAPE '\'),
    plugin   TEXT NOT NULL,
    -- DECISIONS 42: a member id, a household id, a group or `everyone`.
    audience TEXT NOT NULL CHECK (
        audience IN ('parents', 'grandparents', 'adults', 'everyone')
        OR audience LIKE 'm\_%' ESCAPE '\'
        OR audience LIKE 'h\_%' ESCAPE '\'
    ),
    level    TEXT NOT NULL CHECK (level IN ('private', 'summary', 'full')),
    set_by   TEXT REFERENCES members (id) ON DELETE SET NULL,
    set_at   TEXT NOT NULL,
    PRIMARY KEY (owner, plugin, audience),
    CHECK (owner <> audience)
) STRICT;

-- Who viewed or changed what. `detail` names a view, an action, a delegate
-- or an audience and level; never record content (CLAUDE.md rule 6).
-- `actor` is kept as plain text so the entry outlives the actor's profile.
CREATE TABLE audit (
    id      INTEGER PRIMARY KEY,
    at      TEXT NOT NULL,
    actor   TEXT CHECK (actor IS NULL OR actor LIKE 'm\_%' ESCAPE '\'),
    action  TEXT NOT NULL CHECK (action IN (
        'view', 'act', 'file_open', 'file_upload', 'file_delete',
        'delegate_granted', 'delegate_withdrawn', 'sharing_changed'
    )),
    -- Why the actor was let in: `guardian`, `delegate`, `grant`, `default`,
    -- or `owner` for changes the owner made.
    via     TEXT CHECK (via IS NULL OR via IN ('owner', 'guardian', 'delegate', 'grant', 'default')),
    subject TEXT NOT NULL CHECK (subject LIKE 'm\_%' ESCAPE '\' OR subject LIKE 'h\_%' ESCAPE '\'),
    plugin  TEXT,
    detail  TEXT NOT NULL DEFAULT '' CHECK (length(detail) <= 200)
) STRICT;

CREATE INDEX audit_subject ON audit (subject, id);
CREATE INDEX audit_at ON audit (at);

-- `owner`, `audience` and `subject` mix two id kinds, so they cannot be
-- foreign keys. A member's or household's grants and log go with them.
CREATE TRIGGER consent_member_gone AFTER DELETE ON members
BEGIN
    DELETE FROM consent WHERE owner = OLD.id OR audience = OLD.id;
    DELETE FROM audit WHERE subject = OLD.id;
END;

CREATE TRIGGER consent_household_gone AFTER DELETE ON households
BEGIN
    DELETE FROM consent WHERE owner = OLD.id OR audience = OLD.id;
    DELETE FROM audit WHERE subject = OLD.id;
END;
