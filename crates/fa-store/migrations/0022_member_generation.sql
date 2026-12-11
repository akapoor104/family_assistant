-- A member's generation, set by an admin, so the `parents` and
-- `grandparents` sharing audiences stop being guessed from guardian links
-- (DECISIONS 197). NULL means not set: the guess still applies.
ALTER TABLE members ADD COLUMN generation TEXT
    CHECK (generation IN ('parent', 'grandparent', 'child', 'other'));
