-- Enablement (WP-2.2; DESIGN_SPEC section 4). Nothing is on at install.
--
-- Step one: an admin makes a plugin available to the family. A row here
-- means available. Making a plugin unavailable deletes its row and every
-- `plugin_enablement` row for it (stored data is kept).
CREATE TABLE plugin_availability (
    plugin  TEXT PRIMARY KEY,
    made_by TEXT REFERENCES members (id) ON DELETE SET NULL,
    made_at TEXT NOT NULL
) STRICT;

-- Step two: the plugin is on for one subject: a member for member-scoped
-- plugins, a household for household-scoped ones. A row means on. `enabled_by`
-- is the member who turned it on (the subject, a guardian, or a household adult).
CREATE TABLE plugin_enablement (
    plugin     TEXT NOT NULL REFERENCES plugin_availability (plugin) ON DELETE CASCADE,
    subject    TEXT NOT NULL CHECK (subject LIKE 'm\_%' ESCAPE '\' OR subject LIKE 'h\_%' ESCAPE '\'),
    enabled_by TEXT REFERENCES members (id) ON DELETE SET NULL,
    enabled_at TEXT NOT NULL,
    PRIMARY KEY (plugin, subject)
) STRICT;

CREATE INDEX plugin_enablement_subject ON plugin_enablement (subject);

-- The subject column mixes two id kinds, so it cannot be a foreign key.
CREATE TRIGGER plugin_enablement_member_gone AFTER DELETE ON members
BEGIN
    DELETE FROM plugin_enablement WHERE subject = OLD.id;
END;

CREATE TRIGGER plugin_enablement_household_gone AFTER DELETE ON households
BEGIN
    DELETE FROM plugin_enablement WHERE subject = OLD.id;
END;
