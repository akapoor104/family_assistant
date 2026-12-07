-- Plugin records (WP-1.2). One row per (plugin, subject, collection, id).
-- `body` is the JSON text for public and personal records, and a sealed
-- value (see fa_store::crypto) for sensitive ones.

CREATE TABLE records (
    plugin     TEXT NOT NULL,
    subject    TEXT NOT NULL CHECK (subject LIKE 'm\_%' ESCAPE '\' OR subject LIKE 'h\_%' ESCAPE '\'),
    collection TEXT NOT NULL,
    id         TEXT NOT NULL,
    data_class TEXT NOT NULL CHECK (data_class IN ('public', 'personal', 'sensitive')),
    private    INTEGER NOT NULL CHECK (private IN (0, 1)),
    schema     INTEGER NOT NULL CHECK (schema >= 1),
    body       BLOB NOT NULL,
    created_at TEXT NOT NULL,
    updated_at TEXT NOT NULL,
    PRIMARY KEY (plugin, subject, collection, id)
) STRICT;

CREATE INDEX records_plugin_updated ON records (plugin, updated_at);
