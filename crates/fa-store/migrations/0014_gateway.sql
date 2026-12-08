-- The decision gateway's job queue (WP-4.1): `decide.generate` and
-- `decide.research` requests, and their results until delivered and pruned.
--
-- Events never hold sensitive text (DECISIONS 81), so a job's result lives
-- here and is added to the `decide.result` payload only at the moment the
-- plugin is called. The prompt and the result are sealed (`*_sealed`) when
-- the job is personal or sensitive, plain otherwise; exactly one of each pair
-- is set. `result` is JSON `{"text": ..., "sources": [{"title", "url"}]}`.
CREATE TABLE decide_jobs (
    id            TEXT PRIMARY KEY NOT NULL,
    plugin        TEXT NOT NULL,
    subject       TEXT NOT NULL,
    viewer        TEXT,
    kind          TEXT NOT NULL CHECK (kind IN ('generate', 'research')),
    data_class    TEXT NOT NULL CHECK (data_class IN ('public', 'personal', 'sensitive')),
    tag           TEXT,
    opts          TEXT NOT NULL,
    prompt        TEXT,
    prompt_sealed BLOB,
    state         TEXT NOT NULL CHECK (state IN ('queued', 'running', 'done')),
    ok            INTEGER,
    reason        TEXT CHECK (reason IN ('unavailable', 'failed')),
    result        TEXT,
    result_sealed BLOB,
    created_at    TEXT NOT NULL,
    started_at    TEXT,
    finished_at   TEXT,
    delivered_at  TEXT,
    CHECK ((prompt IS NULL) <> (prompt_sealed IS NULL))
) STRICT;

CREATE INDEX decide_jobs_open ON decide_jobs (state, created_at);
CREATE INDEX decide_jobs_owner ON decide_jobs (plugin, subject);
