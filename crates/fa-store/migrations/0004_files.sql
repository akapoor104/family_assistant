-- Attachments (WP-1.9). Metadata here; the sealed bytes are in
-- `<database folder>/files/<id>` (see fa_store::files).
--
-- A file belongs to one plugin and subject. It is linked to the records
-- whose bodies name its id; `linked` is set once the first link is made.
-- A linked file with no link to an existing record is dead and removed.
-- A file never linked is removed 24 hours after upload.

CREATE TABLE files (
    id          TEXT PRIMARY KEY CHECK (id LIKE 'fil\_%' ESCAPE '\'),
    plugin      TEXT NOT NULL,
    subject     TEXT NOT NULL CHECK (subject LIKE 'm\_%' ESCAPE '\' OR subject LIKE 'h\_%' ESCAPE '\'),
    name        TEXT NOT NULL,
    type        TEXT NOT NULL CHECK (type IN ('image/jpeg', 'image/png', 'image/gif', 'image/webp', 'image/heic', 'application/pdf', 'text/plain')),
    size        INTEGER NOT NULL CHECK (size >= 0 AND size <= 20971520),
    data_class  TEXT NOT NULL CHECK (data_class IN ('public', 'personal', 'sensitive')),
    uploaded_by TEXT NOT NULL,
    created_at  TEXT NOT NULL,
    linked      INTEGER NOT NULL DEFAULT 0 CHECK (linked IN (0, 1))
) STRICT;

CREATE INDEX files_scope ON files (plugin, subject);

-- No foreign key to `records`: a rollback deletes and re-inserts a plugin's
-- rows, and the links must survive that. A link counts only while its
-- record exists.
CREATE TABLE file_links (
    file_id    TEXT NOT NULL REFERENCES files (id) ON DELETE CASCADE,
    plugin     TEXT NOT NULL,
    subject    TEXT NOT NULL,
    collection TEXT NOT NULL,
    record_id  TEXT NOT NULL,
    PRIMARY KEY (file_id, plugin, subject, collection, record_id)
) STRICT;

CREATE INDEX file_links_record ON file_links (plugin, subject, collection, record_id);
