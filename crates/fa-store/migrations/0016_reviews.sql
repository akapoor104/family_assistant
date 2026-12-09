-- Review-ready notices (WP-6.1): one row per member and period, claimed
-- before the inbox notice is sent so a restart never sends it twice. Reviews
-- themselves are assembled on demand and never stored (DECISIONS 700).
-- `period` is `YYYY-MM`, `YYYY-Qn` or `YYYY`. No review content is kept here.
CREATE TABLE review_notices (
    member_id  TEXT NOT NULL REFERENCES members (id) ON DELETE CASCADE,
    period     TEXT NOT NULL,
    at         TEXT NOT NULL,
    PRIMARY KEY (member_id, period)
) STRICT, WITHOUT ROWID;
