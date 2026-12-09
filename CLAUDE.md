# Family Assistant — rules for implementers

Design-stage repository. Read `README.md` first, then only the documents your work package lists in `docs/IMPLEMENTATION_GUIDE.md`.

## Hard rules

1. **Contract files are frozen.** Do not edit `wit/`, `schemas/` or `docs/DATA_FORMATS.md` as part of other work. If a change is needed, stop and report it; it is recorded in `docs/DECISIONS.md` and made as its own change.
2. **Stay in your package.** Edit only the crate, plugin folder or web routes your work package owns.
3. **Plugins use host services only.** No direct file, network, clock or database access from a plugin. No plugin-to-plugin calls except `peer.summary`.
4. **Consent is decided in `fa-server` only.** Never add consent checks inside plugins, and never add a path that reaches plugin data around the server's check.
5. **Label data.** Every stored record, published event and `decide` call carries `public`, `personal` or `sensitive`. Financial and health data are `sensitive`.
6. **Sensitive data stays local.** It never goes to Jev or a cloud LLM, into an event payload, a log line, a summary card or a test fixture copied from real life. Sensitive tasks and notifications leave the server only under a generic title. Speech is transcribed locally, never by the browser's recognition service.
7. **All AI calls go through `fa-gateway`.** No provider SDK or HTTP call to a model anywhere else. Every plugin must work when `decide` returns `unavailable`.
8. **Everything is opt-in.** A disabled plugin shows nothing, runs nothing and receives nothing.
9. **No new infrastructure.** One process, one SQLite file. Do not add services, brokers or caches without a decision entry.
10. **Figures come from data packs, not from memory.** Tax limits, brackets and similar yearly figures live in a data pack that names its official source and its human reviewer. Never write such a figure from model knowledge.

## Conventions

- Rust: stable toolchain, `cargo fmt`, `cargo clippy -- -D warnings`, errors with `thiserror` in libraries and `anyhow` only in binaries.
- Ids are prefixed strings (`m_` member, `h_` household, `evt_`, `tsk_`, `fil_`). Times are ISO 8601 with offset; plugins get time from `ctx.now`.
- Web: SvelteKit with TypeScript; plugin screens only through the shared renderer; mode differences only through design tokens.
- Tests: unit tests beside the code; plugin scenario tests in `plugins/<id>/tests/`; fake external services, never live ones.
- A new plugin starts as a copy of `plugins/_template` and follows the checklist in `docs/IMPLEMENTATION_GUIDE.md` section 5.

## Commands

Rust toolchain is pinned in `rust-toolchain.toml` (rustup installs it automatically).

- Build: `cargo build --workspace`
- Test: `cargo test --workspace`
- Format: `cargo fmt --all` (check with `-- --check`)
- Lint: `cargo clippy --workspace --all-targets -- -D warnings`
- All of the above as CI runs them: `scripts/check.sh`

Web (run in `web/`, Node 24; SvelteKit 3, so config lives in `vite.config.ts` and the library alias is `#lib/…` with explicit `.ts` extensions):

- Install: `npm ci`
- Type check: `npm run check`
- Component tests: `npm test`
- Static build into `web/build/` (SPA fallback `200.html`): `npm run build`

Server (settings are `FA_*` environment variables, listed in `crates/fa-server/src/config.rs`; the key file is 32 random bytes with mode 600):

- Run locally: `FA_PUBLIC_URL=http://localhost:8080 FA_MASTER_KEY_FILE=<key> FA_ADMIN_EMAIL=<email> cargo run -p fa-server`
- Google sign-in also needs `FA_GOOGLE_CLIENT_ID` and `FA_GOOGLE_CLIENT_SECRET`, with `<FA_PUBLIC_URL>/auth/google/callback` registered as a redirect URI

Deploy (Docker Compose; settings in `deploy/.env`, copied from `deploy/.env.example`; setup notes in `deploy/README.md`):

- Start or upgrade: `docker compose -f deploy/compose.yaml up -d --build`
- Image smoke test (needs a Docker daemon; CI runs it): `deploy/smoke-test.sh`
- Raspberry Pi (ARM64, H2): cross-build with `docker buildx build --platform linux/arm64 -f deploy/Dockerfile …`, see `deploy/README.md` section 12; cross-architecture restore test (CI runs it on an arm64 runner): `IMAGE=… deploy/restore-test.sh export|import DIR`
- Cloud VM (H3) without a tunnel: `docker compose -f deploy/compose.cloud.yaml up -d` (Caddy serves HTTPS; set `FA_COMPOSE_FILE=compose.cloud.yaml` for `upgrade.sh`), see `deploy/README.md` section 13; move test (CI runs it in the `image` job): `deploy/restore-test.sh export DIR` then `deploy/cloud-test.sh DIR`
- Free this project's Docker space (untagged images, leftover smoke containers, build cache over 10 GB; `--all` also drops unused fa-server images): `scripts/docker-tidy.sh`
- Setup keys, back up, restore (runs `fa-cli` from the image): `sudo deploy/fa-cli.sh setup|backup|restore|key restore`; see `deploy/README.md` sections 2, 9 and 10. Locally: `cargo run -p fa-cli -- --help`

Operating a host (one front door over the scripts above; guides in `docs/operations/`, cheat sheets in `docs/cheatsheets/`):

- Prepare a host: `sudo deploy/fa init desktop|pi|cloud` (`--local` for a trial on localhost)
- Check it, read-only: `sudo deploy/fa doctor` (`--online` tests AI keys for free, mail and the public URL; `--verbose`, `--report`)
- Find and apply updates (app, plugins, OS, Docker, images, AI models): `sudo deploy/fa update [apply] [--only AREA]`
- Plugins on a host: `deploy/fa plugins list`, `sudo deploy/fa plugins install [ID|--from DIR]`
- Everything else: `deploy/fa help`

Plugins:

- New plugin from the template: `scripts/new-plugin.sh ID "Name"`
- Build, clippy, validate and scenario-test plugins (as CI): `scripts/plugin-check.sh [ID ...]`
- Installable bundle with `index.json` (the Dockerfile uses it): `scripts/plugin-bundle.sh OUT [ID ...]`

Other checks: `scripts/check-docs.sh` (Markdown links and anchors), `scripts/pin-images.sh --check` (third-party image digests).

## When unsure

Prefer the simpler design, the stricter data class and the smaller change. Record anything that deviates from the documents in `docs/DECISIONS.md`.
