# Core developer guide

You change the Rust crates, the web app, the deploy scripts or CI.
Cheat sheet: [cheatsheets/developer.md](../cheatsheets/developer.md).

## Reading path

1. [CLAUDE.md](../../CLAUDE.md): the hard rules, conventions and commands.
2. [IMPLEMENTATION_GUIDE](../IMPLEMENTATION_GUIDE.md): how work is cut into
   packages, who owns what, model tiers, milestone reviews.
3. [ARCHITECTURE](../ARCHITECTURE.md) and the crate map in
   [roles/architecture.md](architecture.md#map-crates-and-what-they-own).
4. The DECISIONS section for the package you touch (search its WP id).

## How work is done here

- **One package, one owner.** Each change belongs to a crate, a plugin
  folder, a set of web routes or `deploy/`; touch others only when the
  package says so, and record it (IMPLEMENTATION_GUIDE §1).
- **Decisions are written down.** Anything the documents leave open, or any
  deviation, gets a numbered row in [DECISIONS](../DECISIONS.md) in the
  package's section, with its reason.
- **Contract changes are their own change.** Need something in `wit/` or
  `schemas/`? Add an Open item; do not edit them inside other work.
- **Tests beside the code**, fakes for every outside service, never live ones.
- **Done means checks pass**, not that code exists.

## Layout

| Path | What |
|---|---|
| `crates/` | The Rust workspace ([map](architecture.md#map-crates-and-what-they-own)) |
| `plugins/` | Plugins; `_template` is the starting point |
| `web/` | SvelteKit app; `web/e2e/` the browser suite (Playwright, real server, fake outside services) |
| `wit/`, `schemas/` | The frozen contract |
| `deploy/` | Dockerfile, Compose files, `fa` and its `lib/`, `upgrade.sh`, `fa-cli.sh`, tests run by CI |
| `scripts/` | `check.sh` (CI's Rust checks), plugin scripts, `pin-images.sh`, `check-docs.sh`, `docker-tidy.sh` |
| `docs/` | Design, decisions, role guides, cheat sheets, operations |

## Conventions (from CLAUDE.md)

Stable toolchain from `rust-toolchain.toml`; `cargo fmt`; clippy with
`-D warnings`; `thiserror` in libraries, `anyhow` in binaries; prefixed
string ids (`m_`, `h_`, `evt_`, `tsk_`, `fil_`); ISO 8601 times with offset;
plugins get time from `ctx.now`. Web: TypeScript, plugin screens only
through the shared renderer, modes only through design tokens. Shell: `set
-euo pipefail`, `umask 077` in anything handling secrets, settings read not
sourced, shellcheck clean (CI).

## Before you open a pull request

- [ ] `scripts/check.sh` (fmt, clippy, tests) passes; web: `npm run check && npm test`
- [ ] Plugins touched: `scripts/plugin-check.sh <id>`
- [ ] Scripts touched: `bash -n` and shellcheck (CI runs it); `deploy/fa doctor` still runs
- [ ] Image or Compose touched: `deploy/smoke-test.sh` (needs Docker; CI runs it)
- [ ] Docs touched: `scripts/check-docs.sh` (CI runs it)
- [ ] DECISIONS rows for every choice; no edits to frozen files
- [ ] The security checklist in [roles/security.md](security.md#reviewing-a-change)

## Machine notes

Parallel Rust builds are heavy (Wasmtime): keep two or three at once and
build with `CARGO_INCREMENTAL=0`. The Docker-based tests need a running
daemon; without one, `docker compose config` still validates Compose files.
