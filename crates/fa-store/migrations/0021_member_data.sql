-- WP-6.4: deleting a member keeps the audit log (two-year rule, DECISIONS 820).
-- Migration 0011 removed the audit entries about a member or household with
-- it; the consent rows still go.
DROP TRIGGER consent_member_gone;
CREATE TRIGGER consent_member_gone AFTER DELETE ON members
BEGIN
    DELETE FROM consent WHERE owner = OLD.id OR audience = OLD.id;
END;
