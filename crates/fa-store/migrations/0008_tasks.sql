-- Tasks (WP-2.5). One row per occurrence: completing a recurring task leaves
-- its row done and adds the next occurrence (same source and source_ref,
-- occurrence + 1). Times are RFC 3339 UTC strings, as elsewhere; `due` and
-- `anchor_due` keep what the plugin or member gave (a date or a timestamp with
-- offset), because "due on the 31st" is a local-calendar fact.
--
-- A sensitive task's title is sealed (`title_sealed`) and `title` is NULL;
-- only `public_title` (or the generic one) is ever shown outside the server's
-- own screens for the assignee. The CHECK keeps the two in step.
CREATE TABLE tasks (
    id                   TEXT PRIMARY KEY NOT NULL CHECK (id LIKE 'tsk\_%' ESCAPE '\'),
    owner                TEXT NOT NULL CHECK (owner LIKE 'm\_%' ESCAPE '\' OR owner LIKE 'h\_%' ESCAPE '\'),
    source               TEXT NOT NULL,
    source_ref           TEXT NOT NULL,
    occurrence           INTEGER NOT NULL DEFAULT 1 CHECK (occurrence >= 1),
    assignee             TEXT NOT NULL REFERENCES members (id) ON DELETE CASCADE,
    requester            TEXT REFERENCES members (id) ON DELETE SET NULL,
    approver             TEXT REFERENCES members (id) ON DELETE SET NULL,
    title                TEXT,
    title_sealed         BLOB,
    public_title         TEXT,
    data_class           TEXT NOT NULL CHECK (data_class IN ('public', 'personal', 'sensitive')),
    severity             TEXT NOT NULL DEFAULT 'info' CHECK (severity IN ('info', 'action_needed', 'urgent')),
    due                  TEXT,
    anchor_due           TEXT,
    recurrence           TEXT,
    link                 TEXT,
    state                TEXT NOT NULL CHECK (state IN ('requested', 'open', 'awaiting_approval', 'done', 'declined')),
    external_calendar_id TEXT,
    reminded_at          TEXT,
    completed_at         TEXT,
    created_at           TEXT NOT NULL,
    updated_at           TEXT NOT NULL,
    UNIQUE (source, owner, source_ref, occurrence),
    CHECK ((data_class = 'sensitive' AND title IS NULL AND title_sealed IS NOT NULL)
        OR (data_class <> 'sensitive' AND title IS NOT NULL AND title_sealed IS NULL))
) STRICT;

CREATE INDEX tasks_assignee ON tasks (assignee, state);
CREATE INDEX tasks_approver ON tasks (approver, state) WHERE approver IS NOT NULL;
CREATE INDEX tasks_reminders ON tasks (state, reminded_at);
