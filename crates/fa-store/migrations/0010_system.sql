-- Failure handling (WP-2.8, DECISIONS 185-188).
--
-- Every failed plugin call that counts (traps, time-outs, results that break
-- the contract, the plugin's own `failed` error; DECISIONS 185) is one row.
-- Five rows for a plugin within ten minutes suspend it. The text is what the
-- runtime reported, control characters stripped and cut short; admins only.
CREATE TABLE plugin_failures (
    id     INTEGER PRIMARY KEY,
    plugin TEXT NOT NULL,
    at     TEXT NOT NULL,
    kind   TEXT NOT NULL,
    error  TEXT NOT NULL
) STRICT;

CREATE INDEX plugin_failures_by_plugin ON plugin_failures (plugin, at);

-- A row here means the plugin is paused for the whole family. Resuming (or a
-- version switch) deletes it, and the plugin's failure rows with it.
CREATE TABLE plugin_suspensions (
    plugin       TEXT PRIMARY KEY,
    suspended_at TEXT NOT NULL,
    failures     INTEGER NOT NULL,
    last_error   TEXT NOT NULL
) STRICT;
