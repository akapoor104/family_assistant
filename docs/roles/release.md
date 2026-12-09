# Release and QA guide

You decide whether a change is ready for the family's host, and you keep the
test layers honest. Cheat sheet: [cheatsheets/release.md](../cheatsheets/release.md).

## Reading path

1. [DESIGN_SPEC §12 (targets) and §13 (acceptance scenarios)](../DESIGN_SPEC.md#13-acceptance-scenarios)
2. This page: the test layers and what each proves
3. [DECISIONS 886](../DECISIONS.md): the last acceptance run, scenario by scenario
4. [operations/MAINTENANCE.md](../operations/MAINTENANCE.md#how-updates-work): how a release reaches a host

## Test layers

| Layer | Runs | Proves | Where |
|---|---|---|---|
| Unit and integration | `cargo test --workspace` | Each crate's logic, the consent table, the privacy guard's adversarial set, store encryption, fakes for Google and AI | CI `rust` job |
| Plugin scenarios | `scripts/plugin-check.sh` | Every plugin builds, validates in all four modes, passes its scenarios | CI `plugins` job |
| Web components | `npm test`, `npm run check` | Renderer, screens, accessibility checks | CI `web` job |
| Browser end-to-end | `npm run e2e` in `web/` | The DESIGN_SPEC §13 scenarios against a real server and plugins | `e2e.yml` |
| Image | `deploy/smoke-test.sh` | The image builds, starts, serves, health-checks; Compose files valid | CI `image` job |
| Host scripts | shellcheck; `deploy/fa doctor` against the smoke stack | Scripts are sound and doctor reads a real stack | CI `image` and `scripts` jobs |
| Cross-architecture | `deploy/restore-test.sh export/import` | An amd64 backup restores and serves on arm64 | CI `image-arm64`, `pi` jobs |
| Cloud | `deploy/cloud-test.sh` | The Caddy stack serves HTTPS from a restored backup | CI `image` job |
| Docs | `scripts/check-docs.sh` | Every relative link and anchor resolves | CI `scripts` job |

**Not covered by automation** (check by hand on the real thing, and say so
in the release note): a physical Raspberry Pi, the desktop GPU in
containers, firewall rules on the AI host, real Google, real email, real AI
providers, `deploy/fa init` installing packages on a fresh OS.

## Release checklist

- [ ] CI green on the merge commit (all jobs, including e2e)
- [ ] DECISIONS has the change's rows; Open items updated
- [ ] Anything not run (hardware, live services) listed in the pull request
- [ ] Image pins current: `scripts/pin-images.sh --check`
- [ ] Plugin versions raised for every changed plugin (same version + new code is refused on hosts)
- [ ] Contract version unchanged, or a contract change recorded and reviewed
- [ ] On a staging host or local trial: `deploy/fa update apply --only app`, `deploy/fa plugins install`, `deploy/fa doctor --online`
- [ ] Rollback path still works: `deploy/fa rollback` after a deliberate bad upgrade on the trial host (each milestone)

## After a release reaches the family

Ask the operator for `deploy/fa doctor --report` from the host; check
Settings, System for suspended plugins and dead letters a day later.
