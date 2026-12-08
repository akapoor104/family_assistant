-- How the last copy of a backup to Google Drive went (WP-3.4).
--
-- `fa-cli backup --drive` writes this row, also while the server is stopped;
-- the server's hourly sweep reads it to tell admins, and the System screen
-- shows it. It holds a short failure code only: no file names, no Google
-- error text, no token. At most one row.
CREATE TABLE drive_backup_state (
    id              INTEGER PRIMARY KEY NOT NULL CHECK (id = 1),
    last_ok_at      TEXT,
    last_failure_at TEXT,
    failure         TEXT CHECK (failure IN
        ('not_connected', 'grant_broken', 'unreachable', 'upload_failed')),
    notified_at     TEXT
) STRICT;
