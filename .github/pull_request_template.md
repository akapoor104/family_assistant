## Work package

WP-?.? and what it changes.

## Checklist

- [ ] Only my package's files changed
- [ ] `wit/`, `schemas/` and `docs/DATA_FORMATS.md` untouched (or this is a decision-recorded contract change)
- [ ] Every stored record, event and `decide` call is labelled public, personal or sensitive
- [ ] No sensitive data in logs, events, summaries or test fixtures
- [ ] Consent is checked only in `fa-server`; plugins use host services only
- [ ] Works when `decide` returns `unavailable`; opt-in respected
- [ ] `scripts/check.sh` passes
