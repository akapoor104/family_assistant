-- Family feed (WP-6.6; DESIGN_SPEC section 7, DATA_FORMATS section 9).
--
-- One row per feed item. Visibility is never stored: the server decides it
-- at read time from the owner's current sharing level (ARCHITECTURE 6).
-- `text` of a milestone from a plugin with sensitive data is left empty and
-- worded generically when shown, so a `sensitive` row holds no content
-- (CLAUDE.md rule 6). Notes are `personal`.
CREATE TABLE feed_items (
    seq          INTEGER PRIMARY KEY AUTOINCREMENT,
    id           TEXT NOT NULL UNIQUE CHECK (id LIKE 'fd\_%' ESCAPE '\'),
    kind         TEXT NOT NULL CHECK (kind IN ('milestone', 'note', 'ask_to_see')),
    from_member  TEXT NOT NULL REFERENCES members (id) ON DELETE CASCADE,
    -- A member id, a household id or `family`.
    to_target    TEXT NOT NULL CHECK (
        to_target = 'family' OR to_target LIKE 'm\_%' ESCAPE '\' OR to_target LIKE 'h\_%' ESCAPE '\'
    ),
    plugin       TEXT,
    text         TEXT NOT NULL DEFAULT '' CHECK (length(text) <= 1000),
    level        TEXT CHECK (level IS NULL OR level IN ('summary', 'full')),
    state        TEXT CHECK (state IS NULL OR state IN ('pending', 'approved', 'declined')),
    data_class   TEXT NOT NULL CHECK (data_class IN ('personal', 'sensitive')),
    -- The bus event a milestone came from; one item per event.
    source_event TEXT UNIQUE,
    decided_by   TEXT,
    decided_at   TEXT,
    created_at   TEXT NOT NULL,
    CHECK (kind <> 'ask_to_see' OR (plugin IS NOT NULL AND level IS NOT NULL AND state IS NOT NULL)),
    CHECK (kind = 'ask_to_see' OR (level IS NULL AND state IS NULL))
) STRICT;

CREATE INDEX feed_items_from ON feed_items (from_member);

-- Bus events already looked at (kept after the bus prunes the event).
CREATE TABLE feed_seen_events (
    event_id TEXT PRIMARY KEY
) STRICT;

-- One cheer per member per item; withdrawn by deleting the row.
CREATE TABLE feed_reactions (
    item_id TEXT NOT NULL REFERENCES feed_items (id) ON DELETE CASCADE,
    member  TEXT NOT NULL REFERENCES members (id) ON DELETE CASCADE,
    kind    TEXT NOT NULL CHECK (kind IN ('cheer')),
    at      TEXT NOT NULL,
    PRIMARY KEY (item_id, member)
) STRICT;

-- A member's choice to let the family see that they use a plugin, with no
-- data. Off by default; one row per member and plugin.
CREATE TABLE feed_discoverable (
    member TEXT NOT NULL REFERENCES members (id) ON DELETE CASCADE,
    plugin TEXT NOT NULL,
    at     TEXT NOT NULL,
    PRIMARY KEY (member, plugin)
) STRICT;
