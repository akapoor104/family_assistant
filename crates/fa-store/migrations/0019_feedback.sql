-- Feedback: comments and cheers left under a shared plugin screen
-- (WP-6.7; DESIGN_SPEC section 7, DATA_FORMATS section 9).
--
-- Storage only: who may leave or read feedback is decided in `fa-server`
-- at request time from the viewer's current level (CLAUDE.md rule 4).
-- `data_class` is `sensitive` for a money or health plugin, so its comment
-- text never leaves the server in an event, a log line or a card (rule 6),
-- and is sealed at rest in `text_sealed` (with the records key), leaving
-- `text` empty (DESIGN_SPEC section 10; DECISIONS 883).
CREATE TABLE feedback (
    seq         INTEGER PRIMARY KEY,
    id          TEXT NOT NULL UNIQUE CHECK (id LIKE 'fb\_%' ESCAPE '\'),
    plugin      TEXT NOT NULL,
    view        TEXT NOT NULL,
    -- A member or household id.
    subject     TEXT NOT NULL CHECK (subject LIKE 'm\_%' ESCAPE '\' OR subject LIKE 'h\_%' ESCAPE '\'),
    from_member TEXT NOT NULL REFERENCES members (id) ON DELETE CASCADE,
    kind        TEXT NOT NULL CHECK (kind IN ('comment', 'cheer')),
    text        TEXT NOT NULL DEFAULT '' CHECK (length(text) <= 1000),
    text_sealed BLOB,
    data_class  TEXT NOT NULL CHECK (data_class IN ('personal', 'sensitive')),
    created_at  TEXT NOT NULL,
    CHECK (kind <> 'comment' OR length(text) > 0 OR text_sealed IS NOT NULL),
    CHECK (data_class = 'sensitive' OR text_sealed IS NULL),
    CHECK (data_class = 'personal' OR text = '')
) STRICT;

CREATE INDEX feedback_screen ON feedback (plugin, subject, view, seq);
