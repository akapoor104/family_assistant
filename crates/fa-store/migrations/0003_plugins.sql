-- Installed plugins and hot-swap state (WP-1.6).

-- Every version folder the host has seen. `manifest` is the TOML text as
-- validated at install: the host loads it from here, not from disk, so an
-- edited manifest cannot widen what an admin approved. `hash` is the SHA-256
-- of plugin.wasm.
CREATE TABLE plugin_versions (
    plugin       TEXT NOT NULL,
    version      TEXT NOT NULL,
    hash         TEXT NOT NULL,
    manifest     TEXT NOT NULL,
    state        TEXT NOT NULL CHECK (state IN ('pending', 'active', 'previous', 'failed', 'retired', 'rolled_back')),
    error        TEXT,
    installed_at TEXT NOT NULL,
    approved_by  TEXT CHECK (approved_by IS NULL OR approved_by LIKE 'm\_%' ESCAPE '\'),
    approved_at  TEXT,
    PRIMARY KEY (plugin, version)
) STRICT;

-- One row per plugin with a live version. `approved_permissions` is a JSON
-- array of permission items (fa_contract::Permissions::items) an admin has
-- approved; it only grows.
CREATE TABLE plugins (
    plugin               TEXT PRIMARY KEY,
    active_version       TEXT NOT NULL,
    previous_version     TEXT,
    approved_permissions TEXT NOT NULL,
    switched_at          TEXT NOT NULL,
    FOREIGN KEY (plugin, active_version) REFERENCES plugin_versions (plugin, version)
) STRICT;

-- Pre-migration copies of a plugin's records, keyed by the version they
-- belong to, kept for rollback. Bodies stay as stored (sealed when sensitive).
CREATE TABLE plugin_snapshots (
    plugin   TEXT NOT NULL,
    version  TEXT NOT NULL,
    taken_at TEXT NOT NULL,
    PRIMARY KEY (plugin, version)
) STRICT;

CREATE TABLE plugin_snapshot_records (
    plugin           TEXT NOT NULL,
    snapshot_version TEXT NOT NULL,
    subject          TEXT NOT NULL,
    collection       TEXT NOT NULL,
    id               TEXT NOT NULL,
    data_class       TEXT NOT NULL,
    private          INTEGER NOT NULL,
    schema           INTEGER NOT NULL,
    body             BLOB NOT NULL,
    created_at       TEXT NOT NULL,
    updated_at       TEXT NOT NULL,
    PRIMARY KEY (plugin, snapshot_version, subject, collection, id),
    FOREIGN KEY (plugin, snapshot_version) REFERENCES plugin_snapshots (plugin, version) ON DELETE CASCADE
) STRICT;
