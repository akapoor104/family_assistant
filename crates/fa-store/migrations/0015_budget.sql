-- The AI budget (WP-4.3): a ledger of every hosted call, the caps the
-- admin sets, which monthly notices were already sent, and the cache of
-- identical hosted requests.
--
-- Money is whole micro-dollars (1 USD = 1,000,000). `month` is `YYYY-MM` and
-- `day` is `YYYY-MM-DD`, both in the family's time zone, so a month rolls
-- over at local midnight. The ledger holds no prompt or answer text.
CREATE TABLE ai_ledger (
    id            INTEGER PRIMARY KEY AUTOINCREMENT,
    at            TEXT NOT NULL,
    month         TEXT NOT NULL,
    day           TEXT NOT NULL,
    plugin        TEXT NOT NULL,
    step          TEXT NOT NULL CHECK (step IN ('jev', 'cloud')),
    kind          TEXT NOT NULL CHECK (kind IN ('classify', 'generate', 'research')),
    provider      TEXT NOT NULL,
    model         TEXT NOT NULL,
    input_tokens  INTEGER NOT NULL,
    output_tokens INTEGER NOT NULL,
    searches      INTEGER NOT NULL,
    cost_micro    INTEGER NOT NULL CHECK (cost_micro >= 0)
) STRICT;
CREATE INDEX ai_ledger_month ON ai_ledger (month, plugin);
CREATE INDEX ai_ledger_day ON ai_ledger (day, plugin, kind);

-- One row (id 1). A NULL column means "use the default from the settings".
CREATE TABLE ai_budget_settings (
    id                     INTEGER PRIMARY KEY CHECK (id = 1),
    family_cap_micro       INTEGER CHECK (family_cap_micro >= 0),
    research_cap_micro     INTEGER CHECK (research_cap_micro >= 0),
    research_daily_limit   INTEGER CHECK (research_daily_limit >= 0)
) STRICT;

CREATE TABLE ai_plugin_caps (
    plugin     TEXT PRIMARY KEY NOT NULL,
    cap_micro  INTEGER NOT NULL CHECK (cap_micro >= 0)
) STRICT;

-- A notice is sent once per month and kind (`warning` at 80%, `stopped` at 100%).
CREATE TABLE ai_budget_notices (
    month  TEXT NOT NULL,
    kind   TEXT NOT NULL CHECK (kind IN ('warning', 'stopped')),
    at     TEXT NOT NULL,
    PRIMARY KEY (month, kind)
) STRICT, WITHOUT ROWID;

-- Identical hosted requests. `key` is a hash; `value` is sealed JSON of the
-- answer as the provider gave it (placeholders not yet restored).
CREATE TABLE ai_cache (
    key         TEXT PRIMARY KEY NOT NULL,
    kind        TEXT NOT NULL CHECK (kind IN ('classify', 'generate', 'research')),
    value       BLOB NOT NULL,
    created_at  TEXT NOT NULL,
    expires_at  TEXT NOT NULL
) STRICT;
CREATE INDEX ai_cache_expiry ON ai_cache (expires_at);
