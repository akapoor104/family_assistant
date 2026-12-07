# Decisions

Agreed during design on 2026-12-06. Add new entries at the bottom with a date; do not rewrite old ones.

## Agreed

| # | Decision | Reason |
|---|---|---|
| 1 | Single family per installation | Simplest secure model for now |
| 2 | Rust backend, SvelteKit frontend (installable web app), Google sign-in | Requested |
| 3 | Plugins are hot-swappable from day one, as sandboxed WebAssembly components with a manifest | Hot-swap was required; this is the safe way to do it in Rust and gives a security boundary |
| 4 | Plugin screens are descriptions rendered by one shared renderer | Lets plugins swap without a frontend rebuild; gives every plugin the age-adaptive modes |
| 5 | Every plugin is opt-in, per family then per member | No family is forced to use features it does not need |
| 6 | Consent is per plugin with three levels (Private, Summary, Full) per audience, plus a per-item private flag | Limits disclosure without burying kids and grandparents in switches |
| 7 | Child under 13 uses a guardian-created profile with PIN on enrolled devices | No Google account needed; the child is 10 and turns 13 in January 2029 |
| 8 | Decision ladder: rules → local model → Jev → cloud LLM (Claude, OpenAI, Gemini) | Keeps cost and reliance on hosted AI low |
| 9 | Financial and health data never go to hosted AI; general research may | Privacy requirement |
| 10 | One runtime budget for all hosted AI: $20 per month or less, hard cap. The Claude Code build budget is separate. | Cost requirement |
| 11 | No bank connections. Financial input is an aggregates-only summary file built by interview or imported | The app does meta-analysis; first-hand analysis happens elsewhere |
| 12 | Health input is by interview and manual or voice check-in; no single wearable is assumed | Family has no common device |
| 13 | Event bus for plugin interplay; shared intake box with voice | Agreed |
| 14 | Notifications: inbox, email, web push, Google Calendar and Tasks; hub dashboard later; SMS optional later | A mix was requested; Calendar sync is how items reach Nest Hub |
| 15 | No Nest Hub voice app | Google ended third-party voice apps in 2023 |
| 16 | Hosting order: Framework Desktop at home (with local models), optional Raspberry Pi variant, then cloud | Easiest first |
| 17 | SQLite; encrypted nightly backup to local disk, then Google Drive | Simple, portable; Drive was chosen over Cloudflare R2 |
| 18 | Remote access through Cloudflare Tunnel; the web app is served by the home server (Vercel not used in the first phase) | No open ports; one deployable |
| 19 | English only | Family need |
| 20 | Wave 1 plugins: retirement-tax-planner, home-maintenance, car-care, health-coach, career-skill-coach, event-planner, shopper, plus the built-in reviewer | One per family; Money, Health and Growth picks were swapped at the family's request |
| 21 | Career coaching is for the parents; skill coaching is for the parents and the child | Agreed |
| 22 | Design by the highest model tier; implementation by lower tiers with subagents | Requested |

## Added 2026-12-06, after the design gap review

| # | Decision | Reason |
|---|---|---|
| 23 | The family has two households (parents and child; grandparents). Data can belong to a member or to a household; each plugin declares its scope | Homes, vehicles and joint finances are not one person's, and the two homes are separate |
| 24 | Guardians act for their child; an adult can grant another adult a per-plugin delegate permission | Lets a parent help a grandparent without sharing everything |
| 25 | Tasks and notifications carry a data class; sensitive ones leave the server only under a generic title | Calendar, email and push would otherwise expose health or money detail |
| 26 | Voice is transcribed by a speech model on the home server; the browser's recognition service is never used | Speech can contain health detail |
| 27 | Text generation and research are asynchronous; results arrive as an event. Rules and classification stay in-call | A local model can take longer than a plugin call may run |
| 28 | Attachments are a host service, stored encrypted on the home server | Needed for warranties, receipts and documents |
| 29 | Live research uses a cloud LLM with web search, public questions only, with sources shown and its own share of the budget (default $8 of $20) | Shopping, events and similar need current information |
| 30 | Manifests state a contract version; the web-to-server API is specified and frozen with the rest of the contract | Parallel work depends on both |
| 31 | The host attaches stored credentials to allow-listed web requests; plugins never see keys | Some data sources need a key |
| 32 | A family feed in the core: milestones, cheers, notes, ask-to-see requests, opt-in discovery of plugin use | "Inter-communication and discovery" from the original brief |
| 33 | Feedback on shared screens and approvers on tasks, both in the core | "Cross assessment" from the original brief |
| 34 | Master key outside the database and backups; backups encrypted to a public key whose private half is only on the recovery sheet; two admins recommended, console recovery | Key and lockout safety |
| 35 | Repeatedly failing plugins are suspended automatically; failed events go to a dead-letter list; admins get a System screen | One bad plugin must not take the rest down |
| 36 | Yearly figures (tax and similar) live in data packs with a named official source and a human reviewer; never from model memory | Correctness of money advice |
| 37 | Intake may ask one follow-up question and always acts as the signed-in member | Keeps intake simple and attributable |
| 38 | Shared devices keep no offline cache | Privacy on the family tablet |
| 39 | GitHub Actions for CI; a browser end-to-end suite for the acceptance scenarios; the repository is private | Verification; the documents contain family details |
| 40 | Home server runs Ubuntu; model servers run in containers if the GPU is usable there, otherwise directly on the host | Avoids blocking on container GPU support |

## Added 2026-12-06, during WP-0.2 (core types)

| # | Decision | Reason |
|---|---|---|
| 41 | An event `owner` may be a household id (`h_`) as well as a member id (`m_`). DATA_FORMATS section 2 says "the member"; WP-1.1 should confirm this in `schemas/` | Household-scoped plugins (car-care, home-maintenance) publish events about household data, and enablement for them is per household |
| 42 | An audience is written as one string: a member id, a household id, `parents`, `grandparents`, `adults` or `everyone`. WP-1.1 fixes the wire form in the API schema | Not specified in the documents; needed for the `consent` table |
| 43 | `fa-core` does no I/O: it validates ids and times but does not generate ids or read the clock. Callers create them | Keeps the shared types pure and usable from any crate |

## Added 2026-12-06, during WP-0.3 (store base)

| # | Decision | Reason |
|---|---|---|
| 44 | `members` has an `email` column (lower-cased, unique) used for the Google sign-in allow-list, beside the Google subject | ARCHITECTURE section 8 lists only the subject; the allow-list is by email (DESIGN_SPEC section 3) |
| 45 | Field encryption is XChaCha20-Poly1305 with a random nonce; each use derives its own key from the master key with HKDF-SHA256; values carry a format version byte and are bound to their row through associated data | "Authenticated encryption for sensitive fields" (ARCHITECTURE section 2) needed a concrete scheme; the version byte leaves room for `key rotate` |
| 46 | Sessions store only the SHA-256 hash of the cookie token | A copy of the database must not be usable to sign in |
| 47 | `fa-store` takes the master key as bytes; reading and writing the key file is left to WP-0.7 | Key file handling belongs with setup, backup and recovery |

## Added 2026-12-07, during WP-0.5 (server and Google login)

| # | Decision | Reason |
|---|---|---|
| 48 | Routes so far: `GET /auth/google/start`, `GET /auth/google/callback`, `POST /auth/logout`, `GET /api/health`, `GET /api/me` (member id, name, role, mode and the cross-site request token). Errors are `{"error": "<code>"}`; a failed sign-in lands on `/?login_error=cancelled\|expired\|not_allowed\|failed`. WP-1.1 should take these into `api.openapi.yaml` | The API spec does not exist yet and the web app needs something to sign in against |
| 49 | Allow-list rule: the verified Google email must equal a member's email. The Google subject is recorded at first sign-in; afterwards a different Google account with that email is refused | Email is how admins invite; the subject pins the account so a recycled address cannot take over a member |
| 50 | Cross-site request token = SHA-256 of a label and the session token, returned by `/api/me` and sent back in `X-CSRF-Token` on every non-GET request carrying a session. Such requests also need `Origin` equal to the public URL's origin, or `Sec-Fetch-Site: same-origin` when there is no `Origin` | ARCHITECTURE section 9 asks for a token header and an origin check; deriving the token needs no new column |
| 51 | Sessions: idle expiry 30 days on the server, extended on use (written back at most every 5 minutes); the cookie itself lives 400 days, the browser maximum, so the server decides. Every sign-in issues a new token and ends the browser's old session. Sign-out sends `Clear-Site-Data: "cache", "storage"` | Family devices stay signed in while used; a fresh token on sign-in prevents session fixation; sign-out must clear caches (DESIGN_SPEC section 10) |
| 52 | The master key file holds exactly the 32 raw key bytes, must not be readable by group or others, and is named by `FA_MASTER_KEY_FILE`. The server only reads it; WP-0.7 creates it | Fixes the format WP-0.7 must write |
| 53 | Server settings are `FA_*` environment variables for now (listed in `fa_server::config`). ARCHITECTURE section 10 says "one file plus environment secrets"; a settings file can come with WP-0.6 if Compose needs one | Smallest thing that works; nothing else needs a file yet |
| 54 | Sign-ins in flight (state, nonce, PKCE verifier) are kept in memory for 10 minutes, at most 256 at once; a restart means signing in again | One process; no table needed for something this short-lived |
| 55 | Login routes are rate limited per fixed one-minute window: 20 requests per client address, 120 in total. Behind the tunnel the address is read from the header named in `FA_CLIENT_IP_HEADER` (`CF-Connecting-IP`), otherwise the TCP peer is used | Login rate limit (DESIGN_SPEC section 10); the tunnel hides the real peer |

## Added 2026-12-07, during WP-0.6 (deploy)

| # | Decision | Reason |
|---|---|---|
| 56 | The "one file" of configuration (ARCHITECTURE section 10) is `deploy/.env`: settings and secrets for Compose, mode 600, ignored by git, with `deploy/.env.example` as the template. Compose passes each service only the variables it needs. The server still reads only `FA_*` variables, so no separate settings file (closes the question in 53) | Compose reads this file already; one file to back up and move between hosts |
| 57 | The tunnel is remotely managed: `cloudflared` runs with `TUNNEL_TOKEN`, and the hostname-to-`http://fa-server:8080` route is set in the Cloudflare dashboard. No tunnel config or credentials file in the repository | Fewest files and secrets to handle; the route is a one-time setting |
| 58 | `fa-server` runs as a non-root user (`FA_UID`, default 10001) with a read-only root filesystem and no capabilities. Data is a bind mount of `FA_HOME/data`; the master key is a Compose secret from `FA_HOME/secrets/master.key`, outside the data folder. The server port is published on 127.0.0.1 only | Members come in only through the tunnel; a bind mount keeps data in a plain folder that backup and restore can reach |
| 59 | The runtime image is Debian slim with `curl`, used by the container health check on `/api/health` | A distroless image would need a health subcommand in `fa-server`; not worth it yet |
| 60 | CI builds the image and runs `deploy/smoke-test.sh` on every pull request (a job added to `.github/workflows/ci.yml`, outside WP-0.6's folder) | The Dockerfile is otherwise untested; the development machine has no Docker daemon |

## Added 2026-12-06, during WP-0.7 (local backup and restore)

| # | Decision | Reason |
|---|---|---|
| 61 | The backup key pair is an age hybrid post-quantum key (`age1pq1...` / `AGE-SECRET-KEY-PQ-1...`, ML-KEM-768 with X25519). Only the public half is on the server, as `FA_BACKUP_RECIPIENT` in `deploy/.env`; the secret half is only on the recovery sheet | ARCHITECTURE section 2 names the age format; the hybrid type is age's recommended one now, and backups kept 12 months should resist later decryption. Its secret key is 77 characters, short enough to type from paper |
| 62 | A backup is one file, `fa-backup-<UTC yyyymmddThhmmssZ>.tar.gz.age`: a tar of `manifest.json` (format 1), the data folder except the live database files, a `VACUUM INTO` snapshot of the database as `data/fa.db`, and configuration files as `config/<name>`; gzip, then age. Restore accepts only regular files and folders under those names | One self-describing file is easy to copy to Drive (WP-3.4) and between hosts; age authenticates the whole file. `VACUUM INTO` is consistent while the server runs, so no downtime |
| 63 | Retention follows the usual "newest per period" rule: for each of 7 days, 4 ISO weeks and 12 months (UTC) that have a backup, the newest is kept; anything kept by any rule stays. Only files named like backups are pruned | ARCHITECTURE section 11 gives the counts but not the rule |
| 64 | The recovery sheet prints the master key as 16 groups of four hex digits with a check code (start of SHA-256 over a label and the key), and the backup secret key in groups of eight. `fa-cli key restore` refuses a key whose check code does not match. `setup` writes nothing until the admin types `stored`, and never replaces an existing key file | Typing a key from paper must catch mistakes; "setup makes the admin confirm the sheet is stored" (ARCHITECTURE section 14) |
| 65 | Restore needs an empty (or missing) data folder and removes everything it wrote on any failure. With the master key it opens the database and decrypts every secret, so a wrong key is found at restore time rather than at first use. An existing configuration file (such as `deploy/.env`) is kept and reported, never replaced | A restore must be safe to retry and must not clobber the admin's current settings during a rollback |
| 66 | `fa-cli` ships in the `fa-server` image (`deploy/Dockerfile`), and `deploy/fa-cli.sh` runs it as root with no network, capabilities limited to `CHOWN`, `DAC_OVERRIDE` and `FOWNER`, host folders mounted at the same paths and settings from `deploy/.env` passed as `FA_*` variables. Restored data and new key files are given to `FA_UID:FA_GID`; restored configuration to the owner of its folder. Nightly backup is a root cron line calling the wrapper. Edits to `deploy/` are outside WP-0.7's folders but needed for M0's "nightly local backup" | The server's files are owned by `FA_UID` and `deploy/.env` by the admin, so a non-root container cannot read both; the host has no Rust toolchain; cron avoids a scheduler before `fa-bus` exists (WP-2.4) |
| 67 | A failed backup only exits non-zero and logs, until `fa-notify` exists (WP-2.6) to raise the "action needed" notification (ARCHITECTURE section 11 item 6) | No notification path exists yet |
| 68 | `fa-cli` has its own small reader for the master key file instead of sharing `fa_server::keyfile`; both apply DECISIONS 52. The end-to-end test reads files written by `fa-cli` with the server's reader | `fa-cli` should not depend on the server crate at run time; the test keeps the two in step |

## Added 2026-12-06, during WP-1.1 (contract)

| # | Decision | Reason |
|---|---|---|
| 69 | Contract 0.1 is `wit/family-assistant.wit` (package `family:assistant@0.1.0`), the JSON Schemas in `schemas/` and `schemas/api.openapi.yaml`. It differs from the PLUGIN_SDK section 3 sketch in these ways: `migrate` takes a `ctx` and is called once per subject that has records, with viewer `system`; `notify.send` and `decide.research` take a data class; notifications have a `severity` enum (`info`, `action-needed`, `urgent`; `action_needed` in JSON); the `event` record carries `source`; data class is a WIT enum; `store.delete` and `files.delete` return whether something was deleted; `bus.publish` returns the event id; `web.fetch` takes and returns records; `tasks.list` is spelled `%list` in WIT because `list` is a keyword | Store calls are scoped to `ctx.subject`, so a migration needs one; rule 5 in CLAUDE.md asks for a class on every `decide` call, and DECISIONS 25 on every notification |
| 70 | The schemas and WIT are embedded in a new library crate, `fa-contract`, with the validators, the typed manifest and version ordering. `fa-host`, `fa-cli` and `fa-server` use it rather than reading `schemas/` at run time. Schema `$id`s are under `https://family-assistant.invalid/schemas/`; references are served from the embedded copies and never fetched | One copy of the contract in the binary; no file or network access to validate |
| 71 | Schemas beyond the WP-1.1 list: `common` (shared definitions), `task-input` (what `tasks.upsert` takes), `decide-options`, `decide-result`, `store-filter`, `action-result`, `intake-result` and `scenario` (the plugin test file format, so `fa-cli plugin test` and the template agree before either exists). Summary files stay with WP-5.1 | Every JSON string crossing the WIT boundary needs a schema |
| 72 | WebAssembly tools pinned: Wasmtime 51.0.1 and `wit-bindgen` 0.64.0 (latest stable releases on 2026-12-06), with `wit-parser` 0.263 for contract tests. Closes the open item | Asked for at M1 |
| 73 | Manifest rules beyond the schema (`Manifest::from_toml`): a service needs its list and the list its service (`decide`, `web_hosts`, `peers`); `publishes` needs `bus`; topics starting `schedule.`, `decide.`, `feedback.`, `member.`, `task.` or `core.` are the core's; each schedule fires `schedule.<id>.<name>`, which must be under `subscribes`, and no plugin subscribes to another's schedules; schedules run at most every 15 minutes, and `at` only applies to daily or longer; `log` is always allowed. Approval compares permission items (`service:web`, `web_host:...`, `decide:generate`, `peer:...`, `data_class:sensitive`, ...); a stricter `data_class_max` counts as new | ARCHITECTURE section 3 step 3 needs a precise "new permission" test |
| 74 | Store filters (`store-filter.schema.json`) are evaluated by the host after reading the subject's records, not in SQL, so sensitive (encrypted) bodies filter the same way. Fields are body paths up to four levels deep or `$id`, `$created_at`, `$updated_at`; default limit 100, at most 1000 | One family's records per plugin and subject are few; SQL over encrypted bodies is impossible |
| 75 | Web API 0.1 covers the M0 routes plus plugin list, view, action, summary, the `/api/stream` server-sent events, attachments and the admin plugin routes (list, approve, rollback preview and rollback). Anything a viewer may not see answers 404, like something that does not exist. `subject` defaults to the viewer. Routes for M2 onward are added to the same file as additions without a version change. Confirms DECISIONS 41 (event owner may be a household) and 42 (audience string form) | Parallel work in M1 needs the routes now; later packages own their own routes |
| 76 | Attachments: at most 20 MiB (20,971,520 bytes); JPEG, PNG, GIF, WebP, HEIC, PDF and plain text | DATA_FORMATS section 8 says "20 MB; images, PDF and plain text"; this names the exact types |
| 77 | Screen descriptions are strict: unknown component types and unknown properties are refused (so typos fail validation), the root is a `page`, and a button has exactly one of `action` or `view`. A checklist tick sends its `payload` plus `item` and `checked`; an `interview` may name a `save_action` that receives each step's answers | The renderer must never guess; strict validation catches plugin bugs in scenario tests |

## Added 2026-12-06, during WP-1.2 (record store)

| # | Decision | Reason |
|---|---|---|
| 78 | `records` is keyed by (plugin, subject, collection, id). Bodies are JSON text, or for `sensitive` records sealed with a key derived for records only and bound to plugin, subject, collection and id (DECISIONS 45). Every call takes a `RecordScope` (plugin, subject, visibility): with `OthersView` private records are invisible, cannot be deleted and cannot be overwritten (answered "not found"). Who counts as the owner (the subject, a guardian, the system) is the server's decision. Limits: 256 KiB per body, 10,000 records per collection per subject | The store enforces scoping and the private flag itself, so no caller can forget; the limits keep host-side filtering (DECISIONS 74) cheap |

## Added 2026-12-06, during WP-1.3 (host runtime)

| # | Decision | Reason |
|---|---|---|
| 79 | Each call gets a new Wasmtime store and instance from a pre-linked `InstancePre`. Time limits use epoch interruption (10 ms tick, a background thread) plus an outer timer one second longer that also covers time in host functions. The limit is chosen per plugin: 10 s when the manifest allows `classify` or `web`, otherwise 2 s. Memory is capped by store limits (64 MiB, trap on failed growth) | Fresh instances keep plugins stateless (hot-swap) and isolate calls; epoch checks are cheap and stop loops in guest code |
| 80 | Rust plugins link against WASI 0.2, so the host provides it empty: no preopened folders, environment or arguments, every socket refused, standard output discarded, the wall clock frozen at `ctx.now` and the monotonic clock constant. Random numbers stay available (the standard library's hash maps need them) | CLAUDE.md rule 3 (no files, network or clock) while still allowing ordinary `std` code |
| 81 | In M1, `store`, `log` and `bus` work; `tasks`, `notify`, `decide`, `peer`, `web` and `files` check the manifest and then answer `unavailable` until their packages land. `bus.publish` checks the topic is declared and refuses `sensitive`, then hands the event to an `Observer`; nothing delivers it until the bus (WP-2.4). Log lines are tagged with the plugin id, control characters replaced, cut at 500 bytes, 50 lines per call | Rule 7 already requires plugins to cope with `unavailable`; the observer is the seam for the bus and for live screen refresh |
| 82 | Every result is checked against its schema before it leaves the host; `render` is refused for views the manifest does not declare or hides in the viewer's mode. Results are capped at 1 MiB and `plugin.wasm` at 32 MiB. Event ids are `evt_` with a ULID body | A faulty plugin produces an error card, never a malformed screen |
| 83 | `fa-host` tests run against `crates/fa-host/tests/fixture`, a plugin written on the raw bindings that also misbehaves on purpose (loops, memory, files, clock, network). It is its own Cargo workspace with a committed lock file, built by the tests for `wasm32-wasip2` | The host is tested without depending on the SDK (WP-1.4) |

## Added 2026-12-06, during WP-1.4 (plugin SDK and template)

| # | Decision | Reason |
|---|---|---|
| 84 | The SDK generates the guest bindings itself (wit-bindgen 0.64, `wit/` read at build time) and exposes a `Plugin` trait with JSON values plus a `plugin!` macro; the raw bindings stay public as `fa_plugin_sdk::bindings`. `handle_event`, `intake`, `report` and `migrate` have do-nothing defaults. Service wrappers take an explicit `DataClass` or `Put` on every write | Plugin code never touches WIT strings or `unsafe`; rule 5 stays visible at each call site |
| 85 | Plugins are workspace members (`plugins/_template` now), so they share the lock file and CI's fmt, clippy and native unit tests; they are built for `wasm32-wasip2` separately. The Docker image therefore also copies `plugins/`, `wit/` and `schemas/` | One lock file and one lint setup; the server build needs the full workspace |
| 86 | Scenario tests run in `fa_host::scenario`: a fresh in-memory store per scenario seeded with its `records`, a forked runtime (same engine, no recompile), default ctx `m_test` at 2027-01-01T09:00Z merged with the scenario's and each step's `ctx`. Expectations match by subset (objects may have more keys, arrays must have the same length); `contains` searches the whole result tree. Task expectations fail until the tasks service exists. `fa-cli plugin test` (WP-1.8) will call the same function | One runner for tests and the CLI, as PLUGIN_SDK section 8 plans |
| 87 | The plugin id `core` is refused in manifests | Core events carry `core` as their source |
| 88 | The template plugin makes record ids from a counter record (`meta/counter`), since plugins have no clock beyond `ctx.now` and should be deterministic under test. Its decision table in `assets/` is an example only; the template does not call `decide` until rules land (WP-4.4) | Keeps the template's permissions to `store` and `log` |

## Added 2026-12-06, during WP-1.6 (hot-swap)

| # | Decision | Reason |
|---|---|---|
| 89 | Install state lives in four fa-store tables: `plugin_versions` (hash, manifest text, state), `plugins` (live and previous version, approved permission items, switch time), `plugin_snapshots` and `plugin_snapshot_records`. The host loads a version's manifest from the database, not from disk, and refuses a live version whose `plugin.wasm` hash changed | An edited manifest or swapped binary cannot widen what an admin approved |
| 90 | A version needs approval when any of its permission items (services, data class, web hosts, decide kinds, peers) is not yet approved for that plugin; a first install always does. Approved items only grow, including across a rollback. A version not newer than the live one is refused (rollback is the way back), and a known version with different code is refused (give it a new version) | Matches ARCHITECTURE section 3 step 3; versions stay meaningful |
| 91 | Each plugin has a read/write gate: calls hold it for reading, a switch or rollback for writing. A switch waits for running calls, snapshots the records under the old version's name, calls `migrate` for every subject with records, and switches in one transaction; if any `migrate` fails the snapshot is restored and the old version stays live. One rollback level is kept (the previous version and its snapshot); `records_lost` in the preview counts records created or changed since the switch | Calls never see a half-migrated plugin; rollback has an honest count |
| 92 | The watcher polls the plugins folder (`Registry::watch`, interval chosen by the server) instead of using file-system notifications. Folders that fail to load are retried on each scan | No new dependency; dropping a folder is rare and a few seconds' delay is fine |
| 93 | The fake Google provider in `fa-server/tests/google_login.rs` generates its RSA keys during setup instead of inside its request handlers | Under load (the wasm tests running in parallel) key generation inside a request exceeded the server's 10 s HTTP timeout and failed every sign-in test |

## Added 2026-12-06, during WP-1.8 (plugin CLI)

| # | Decision | Reason |
|---|---|---|
| 94 | Installed versions live in `<FA_DATA_DIR>/plugins/<id>/<version>/` rather than a `plugins/installed/` folder beside the code. `fa-cli plugin install` copies `manifest.toml`, `plugin.wasm` and `assets/` (not sources or tests) into a `.staging-*` folder there and renames it into place; the registry ignores names starting with a dot | Backups already archive the whole data folder, so installed code is backed up and restored with the records whose hashes refer to it; the rename means the watcher never sees a half-copied folder |
| 95 | `fa-cli plugin validate` loads the component in an in-memory host and renders every declared view (with empty params, in each mode it is offered in) and the summary; schema failures are errors, while a view refusing empty params is a note. It also checks scenario files against the scenario schema and that asset `.json` files parse. `plugin test` runs `fa_host::scenario` for each file in `tests/` | One host implementation for the server, the tests and the CLI |
| 96 | The CLI does not build plugins; it finds the component as `plugin.wasm`, the workspace's `target/wasm32-wasip2/release/<crate>.wasm`, or `--wasm` | Building stays a plain `cargo` step |

## Added 2026-12-06, during WP-1.5 (view renderer)

| # | Decision | Reason |
|---|---|---|
| 97 | The renderer (`web/src/lib/view/`) is one `View` component taking a screen, a mode and handlers (`action`, `navigate`, optional `upload` and `fileUrl`); the page hosting it talks to the server. It sets the mode's CSS variables on its own wrapper, so several modes can be shown side by side. Status colours (`ok`, `attention`, `urgent`) are new palette tokens, held to 4.5:1 in every mode, and status is always also written as text | One renderer for every plugin; no mode names in components |
| 98 | Mode rules in the renderer: `hide_in` hides components and fields; `simple_text` replaces a component's main text (page subtitle, section and card title, callout, empty and pending text, stat and progress note, field help, button label, interview step text) where the mode wants simple wording; money fields are not shown where the mode hides money; read-only modes (Hub) draw no forms, interviews or buttons, show checklists as ticks, confirm cards without buttons and files without links; lists, tables, checklists and timelines show the mode's items per screen, then "Show N more" (or "and N more" when read-only) | DESIGN_SPEC section 2 through tokens only |
| 99 | Buttons with `confirm` ask inline rather than with a browser dialog; checklists tick at once and undo on failure; forms check required fields before sending and send only the fields shown, trimmed; interviews send `{step, values}` to `save_action` on each Next and every answer to `action` on Finish. Only https links are drawn for sources. The renderer never inserts HTML | Predictable, accessible behaviour; plugin text stays text |
| 100 | The gallery (`/gallery`, linked from Settings) shows the contract's example screens in all four modes. The web app keeps copies of those examples, and a test fails if they drift from `schemas/examples/view/` | The Docker web build sees only `web/` |

## Added 2026-12-06, during WP-1.7 (plugin API routes)

| # | Decision | Why |
|---|---|---|
| 101 | Until enablement (WP-2.2) and consent (WP-2.3) exist, a live plugin is available to every member its manifest's `audience` admits, for the viewer's own data only. Any other `subject` and any household-scoped plugin answer `404`, as if absent. The check is in `fa-server` (`plugin_api.rs`) | The strictest rule that lets M1 be used; WP-2.2 and WP-2.3 replace it in the same place |
| 102 | The server keeps `/api/plugins/*` routes `503 plugins_unavailable` until the plugin host is attached, and `main` scans `<FA_DATA_DIR>/plugins/` once at start and every 30 seconds after | Tests can build the router without a runtime; new versions go live without a restart |
| 103 | `FA_TIMEZONE` (IANA name, default `UTC`) is the family's time zone. Plugins receive `ctx.now` in it, so "today" is the family's day | Plugins have no clock of their own (rule 3) |
| 104 | `/api/stream` sends `record` only for the viewer's own subject, with the plugin id and subject and no record content; `plugin` messages announce version switches to everyone | Live reload without leaking whose data changed |
| 105 | Admin version states map onto the API's: `pending` is `pending_approval`; `rolled_back` is `retired` with the error "rolled back" | The store keeps the finer state for the audit trail; the API enum is frozen |
| 106 | Plugin screens open at `/p/<plugin>/<view>?params=<json>` in the web app, served by the `200.html` fallback | Plugin ids are not known when the web app is built |

## Added 2026-12-06, during WP-1.9 (attachments)

| # | Decision | Why |
|---|---|---|
| 107 | Attachment bytes are sealed with the master key's `files` purpose (associated data: id, plugin, subject) in `<FA_DATA_DIR>/files/<id>` (folder mode 700); metadata is in the `files` table. Backups carry them as part of the data folder | ARCHITECTURE section 9: encrypted on disk beside the database; nothing new to back up |
| 108 | A record links every string in its body that is the id of a file of the same plugin and subject. A file is deleted when the last record linking it is deleted or stops naming it. An upload never linked is removed after 24 hours; the sweep runs hourly with the session sweep | "Deleted with their record" without plugins having to remember, and works for sealed sensitive bodies |
| 109 | Links have no foreign key to `records`, and a link counts only while its record exists. Rollback deletes and re-inserts rows, so links survive it; a file deleted after an upgrade is not brought back by rolling back | Rollback must not orphan files that are still named |
| 110 | Types are judged by content: JPEG, PNG, GIF, WebP, HEIC (by `ftyp` brand), PDF, and UTF-8 text without NUL. A declared type must match, or be empty or `application/octet-stream`. Anything that is UTF-8 text, HTML included, is stored and served as `text/plain`, with `Content-Security-Policy: sandbox`, `nosniff`, and `attachment` (inline only for images and PDF) | The contract's type list; a served file can never run as a page |
| 111 | Uploading, opening and deleting a file need its plugin to be live, visible to the member, and to declare the `files` service; until consent (WP-2.3) only the file's own subject sees it (DECISIONS 101). `data_class` may not exceed the plugin's `data_class_max` | One rule in `fa-server`; disabled plugins show nothing |
| 112 | `files.text` returns the text of `text/plain` files up to 1 MiB and nothing for other types. Local PDF and image text extraction is left for a later package | No local extraction engine exists yet; never sent to a hosted service |
| 113 | The template plugin shows attachments: a note may carry one file, checked with `files.info`, and deleting the note deletes it. Its manifest adds the `files` service | M1 is shown working with the template; new plugins copy a working example |
| 114 | A backup snapshots the database and then copies the folder. A file deleted in between is missing from that backup and opens as not found after a restore | Acceptable for nightly backups; no lock across the two |

## Added 2026-12-07, during WP-2.1 (members, households, devices, PIN)

| # | Decision | Why |
|---|---|---|
| 115 | Migration `0005_people.sql` adds `households`, `household_members`, `guardianships`, `delegations` (withdrawn grants keep their row), `devices`, `pin_state` (the "PIN allowed" flag, failed count and locked flag) and a nullable `sessions.device_id`. `members` is unchanged. Device and delegation ids are `dev_` and `dlg_` plus 16 hex digits, kept as plain strings in the store | Keeps `Member`, `NewSession` and `Session` as other packages construct them; no new id types in `fa-core` |
| 116 | Admin changes (invite, role, households, guardian links, devices, allowing PINs, unlocking an adult) need an admin whose session began with Google sign-in; an admin's PIN session may read but not change (`403 google_sign_in_required`). Setting an adult's own PIN and granting a delegate need a Google sign-in within the last 15 minutes (`403 recent_sign_in_required`) | DESIGN_SPEC section 3: a PIN session is not a Google sign-in, and a stolen tablet must not grant admin power. Fifteen minutes is a placeholder WP-2.3 may replace for the sharing changes it owns |
| 117 | A device is `personal` (one owner, offers only their profile) or `shared` (offers every profile that may use a PIN). "May use a PIN" means a PIN is set and the member is a child or an adult an admin allowed. Enrolling is done in the browser being enrolled and sets its device cookie | The documents name both kinds but not what differs; this is the smallest meaning that matters for the profile picker, and shared devices carry the "no offline copy" rule |
| 118 | The device cookie is `fa_device` (`__Host-fa_device` over HTTPS): opaque 256-bit token, only its SHA-256 stored, `HttpOnly`, `SameSite=Strict`, `Secure` over HTTPS, 400 days. Revoking a device ends its PIN sessions | The session cookie is `Lax` for the Google redirect; the device cookie is only ever needed by the app's own pages, so it can be stricter |
| 119 | A PIN is 4 to 8 digits, stored as an Argon2id hash (the `argon2` crate's default parameters, PHC string, random salt). Attempts run one at a time under a lock, so a burst of parallel guesses cannot pass the lock; the fifth wrong PIN locks (`423 locked`) and a correct one does not unlock; only a guardian (an admin for adults) does. A profile that is unknown, has no PIN, is not allowed or is not offered on the device answers like a wrong PIN, after the same hashing work | DESIGN_SPEC sections 3 and 10; no way to tell profiles apart or to race the counter |
| 120 | PIN profiles and login share the Google sign-in rate limiter (DECISIONS 55). `POST /api/pin/login` needs the origin check but not the `X-CSRF-Token` header, because it starts the session and the browser may still hold an expired cookie | Login cannot carry a token for a session that does not exist yet; the origin check and `SameSite` still protect it |
| 121 | PIN sessions have no Google sign-in time and idle out after 4 hours (`ServerConfig.pin_session_ttl`), not 30 days | The device may be shared; the next person must not find it still signed in |
| 122 | Roles move only between admin and adult; a child profile keeps its role (converting at 13 to Google sign-in is left for later), and the last admin cannot step down. Admins create members, child profiles and guardian links; a child keeps at least one guardian. A child's mode, PIN and unlock belong to guardians only, so an admin who is no guardian gets `403 guardian_only` | "Children cannot be admins" and "a child's mode is set by a guardian only" made structural; DESIGN_SPEC says a guardian creates the profile, but guardian links must exist first and only admins manage members |
| 123 | A viewer sees themselves, their children and (admins) everyone. Anyone else is answered `404`, as if absent (DECISIONS 75). Emails are shown to admins only | Same rule as plugin data |
| 124 | Delegate grants are between adults, for one plugin id (its form is checked, it need not be installed), and are listed while active. Only the owner withdraws. Writing the audit entries, and acting as the owner at all, belong to WP-2.3; `delegates_api::audit_delegation` is the named seam, marked `TODO(WP-2.3)` | The guide gives WP-2.3 the audit log |
| 125 | The relationship API is `fa_store::Store::relations()`: `is_guardian_of`, `guardians_of`, `children_of`, `households_of`, `is_adult_of_household`, `adults_of_household`, `share_household`, `has_delegate_grant`. "Adult" is role adult or admin | WP-2.3 and WP-2.5 need yes/no answers in one place |
| 126 | `GET /api/me` also returns `households`, `children`, `pin_session` and `shared_device`; the new routes are added to `api.openapi.yaml` (including those optional `Me` properties), with the contract version unchanged | Additive (DECISIONS 75); the web app needs them for the Settings screens and the offline rule |
| 127 | `fa-cli admin grant <email>` works on the database directly (`--data-dir`, `--key-file`, like `restore`): it promotes an adult, adds an unknown email as an admin named after its local part, and refuses a child. It does not create a database | DESIGN_SPEC section 10: console recovery when every admin is locked out |
| 128 | Web: the PIN page is `/pin`; Home links to it and to Google when signed out. The member's mode comes from the server on load and the display-mode picker also saves it there; screens pick wording from the `wording` token and never look at a mode's name (a test checks the source) | ARCHITECTURE section 12: mode differences through design tokens only |
| 129 | `fa-server` gains one dependency, `argon2` (RustCrypto), and no other crate hashes PINs | One place for password hashing |

## Added 2026-12-07, during WP-2.4 (bus and scheduler)

| # | Decision | Why |
|---|---|---|
| 130 | The queue is four tables from migration 0006: `events` (the envelope, `public` or `personal` only by CHECK), `event_deliveries` (one row per event and subscribing plugin; states `pending`, `delivered`, `skipped`, `dead`, `discarded`; attempts, next attempt, last error), `dead_letters`, and `delivery_failures` (one row per failed attempt, for failure counts). `schedules` holds registered triggers. SQL lives in `fa-store` (`Store::bus()`); the logic lives in `fa-bus` | Follows the existing split (store owns rows) and ARCHITECTURE section 8; no new infrastructure |
| 131 | `Bus::publish` stores the event with a delivery row for each live plugin whose manifest `subscribes` lists the topic (exact match, no wildcards), then wakes the worker. Publishing an id already stored is ignored, and `(event, subscriber)` is the primary key, so there are no duplicate rows. Core events use source `core` (`Bus::publish_core`); `Bus::publish_to` names the subscribers directly, which is the seam for `decide.result` (M4) | At-least-once without duplicate rows; one door for plugin and core events |
| 132 | Delivery is checked when it is made, not when queued: the subscriber must still be live and still subscribe to the topic, its `data_class_max` must not be below the event's class, and the consent filter (`DeliveryFilter`) must admit it. Otherwise the delivery is `skipped` with the reason. Success marks `delivered` only after `handle_event` returned, so a crash repeats the call. A failure retries after 30 s, 2 min, 10 min, 1 h; the 5th failure makes it a dead letter. An error of kind `invalid` or `denied` from the plugin is dead at once. Dead letters can be retried (attempts reset) or discarded | Consent or enablement changes take effect for events still queued; retrying a deterministic refusal cannot help |
| 133 | Schedules with `at` fire at that local time in `FA_TIMEZONE`, every N days; the time is recomputed per day, so it does not drift across daylight-saving changes. A local time in the skipped spring hour fires an hour later; in the repeated autumn hour, the first time. Schedules without `at` fire every `every` of real time from registration | DECISIONS 103 makes the family's day the plugin's day; the manifest allows `at` only with day-or-longer intervals, so the rest need no wall clock |
| 134 | A schedule that is overdue (server down, or a long pause) fires once, with `payload.late = true` and `scheduled_for` naming the slot, and then continues from the next slot ahead. It does not fire once per missed slot | A daily reminder should not arrive five times after a weekend outage |
| 135 | A schedule fires `schedule.<plugin>.<name>` as one event per subject from `ScheduleSubjects` (owner = subject, source `core`, class `public`, payload `schedule`, `scheduled_for`, `late`). Moving the schedule on and storing the events is one transaction, so a crash cannot fire twice or skip. Until enablement (WP-2.2) the subjects are every member the plugin's audience admits, none for household-scoped plugins | Plugins run per subject (they hold no state and have one `ctx.subject`); WP-2.2 swaps the subject list |
| 136 | The `schedules` table is reconciled with the live manifests on every worker pass. A schedule whose `every` and `at` are unchanged keeps its next time through a version switch or rollback; a changed one restarts; one the live version no longer declares, or of a plugin with no live version, is removed. Worker start must come after the first plugin scan | Switching or rolling back needs no call into the bus |
| 137 | `fa-bus` does not depend on `fa-host`. It defines `PluginDirectory`, `Deliver`, `DeliveryFilter` and `ScheduleSubjects`; `fa-server` (`bus.rs`) implements them over the registry. `Deliver` calls `handle_event` with viewer `system` and the event's owner as subject | ARCHITECTURE section 2 dependency order; consent stays in `fa-server` (rule 4) |
| 138 | Until WP-2.2 and WP-2.3, the filter is the strictest rule (DECISIONS 101): an event reaches a plugin only if its owner is a member the manifest's `audience` admits and the plugin is not household-scoped; household-owned events are not delivered. The plugin always runs for the event's owner, never for another member | Matches the plugin routes; nothing crosses members |
| 139 | `Observer` in `fa-host` gains `publish`, an async method whose default calls `published` and accepts. The server's observer overrides it to store the event in the bus before the plugin's `bus.publish` returns; if the bus refuses, `bus.publish` fails with `failed`. Existing observers keep working unchanged | An event the plugin was given an id for must not be lost to a crash a moment later |
| 140 | One worker task does a pass (reconcile, fire due schedules, deliver due deliveries, in batches of 100, one at a time) and then sleeps until the next retry or schedule, at most 30 s, or until woken by a publish. It prunes hourly. It is started in `fa-server` `main` after the first plugin scan and aborted at shutdown | One process, no broker; deliveries are sequential because each plugin call is already bounded to 2 or 10 s |
| 141 | Housekeeping: events accepted more than 90 days ago are deleted when none of their deliveries is `pending` or `dead`; failure records older than that go too. Undelivered and dead events are kept | ARCHITECTURE section 14 prunes delivered events; losing a dead letter silently would hide a fault |
| 142 | Failure hooks for WP-2.8: `Bus::failure_counts(window)` (failed delivery attempts per plugin), `dead_letters`, `retry_dead`, `discard_dead`, `counts`. Suspension itself (5 failures in 10 minutes, counting calls too) is WP-2.8's; the bus never suspends | Lets the System screen build on the bus without changing it |
| 143 | Error text kept on a delivery is control-characters-stripped and cut at 300 characters. It is what the plugin or runtime reported and is shown to admins only | Rule 6: nothing sensitive in logs; plugins are told not to put figures in errors |
| 144 | Event times are stored as UTC with milliseconds (like other columns), and ids for core events are `evt_` plus a ULID like the host's. Plugin event ids come from the host (DECISIONS 82) | One time format in the database; sortable ids |

## Added 2026-12-07, during WP-2.2 (enablement)

| # | Decision | Why |
|---|---|---|
| 145 | Migration `0007_enablement.sql` adds `plugin_availability` (a row means an admin made the plugin available to the family) and `plugin_enablement` (a row means on for one subject: a member, or a household for household-scoped plugins). Withdrawing a plugin deletes its availability and every switch in one transaction and keeps the plugin's records and files; turning on again later does not restore switches, only the data. The store refuses to turn on a plugin that is not available. Deleting a member or household deletes their switches (triggers, since `subject` mixes two id kinds). Typed API: `Store::enablement()` | Two steps (DESIGN_SPEC section 4) with the invariant "on implies available" held in one transaction, not in callers |
| 146 | The manifest has no explicit marker for money plugins (`family` is a free-form string, `audience` has no money value, there is no `category`). Interim rule, the strictest safe reading: a plugin is a money plugin if its `family` is `money` (PLUGIN_CATALOG's Money family) or its `data_class_max` is `sensitive`. Health plugins are sensitive too, so a child cannot have them on either. **Contract change requested:** an explicit field (for example `money = true` or a closed list of families) so health plugins are not caught and the rule does not depend on a naming convention | CLAUDE.md rule 5 puts financial and health data in `sensitive`, so this never lets a money plugin through; it may block more than needed until the contract gains a field |
| 147 | `fa-server` `enablement::is_on(store, manifest, subject)` is the single answer to "is plugin P on for subject S": the switch is stored (which implies available) **and** the subject is still eligible (`enablement::eligible`). It is asked on every plugin route and by the bus, so a changed role, audience or manifest takes effect at once; database errors count as off. WP-2.3 adds who may look at S's data on top and keeps this unchanged | One place, as CLAUDE.md rule 4 requires |
| 148 | Eligibility: member-scoped plugins fit member subjects, household-scoped ones household subjects, `both` either; audience applies to the member (`adults` for adults and admins, `everyone` for anyone, `guardian-managed` for children only). A child never has a money plugin. A household subject must exist and may not have a guardian-managed plugin. This replaces the audience-only rule of DECISIONS 101. Money plugins on a household are allowed (joint finances); what children of the household may see is WP-2.3 | DESIGN_SPEC sections 2 and 4. `guardian-managed` reads as "for children", so an adult does not turn on a child-only plugin for themselves; a guardian sees a child's data through consent |
| 149 | Who may switch a subject: an adult for themselves; a guardian (adult, linked) for their child; an adult for a household they belong to. A child for themselves gets `403 guardian_only`; a child of a household for it gets `403 adults_only`; anyone unrelated gets `404` (DECISIONS 75). Admin status gives no power over another member's or household's switches. Setting availability is an admin change needing a Google-origin session (DECISIONS 116); listing it may be done from a PIN session | Matches the two-step rule and DECISIONS 116, 123 |
| 150 | Off is immediate: every route asks `is_on` per call, so a plugin that is off for a subject answers `404` on view, action, summary and files (DECISIONS 75, 111), is left out of `GET /api/plugins`, receives no events (`bus::EnabledFilter` replaces `StrictFilter`: the subscriber must be on for the event's owner, checked at delivery time so queued events are skipped too) and fires no schedules (`bus::EnabledSubjects` replaces `MemberSubjects`: the subjects it is on for). Household-owned events now reach household-scoped plugins that are on for that household | CLAUDE.md rule 8: a disabled plugin shows nothing, runs nothing and receives nothing |
| 151 | Turning off requires `data`: `keep` leaves records and files stored (turning on again shows them), `delete` removes that plugin's records and files for that subject only, through `Enablement::erase` (rows first, then sealed bytes; a crash leaves bytes the files sweep removes). Event deliveries already queued are skipped by the filter, not deleted | The member decides; one explicit choice rather than a default that loses or keeps data silently |
| 152 | Visibility for plugin routes: a viewer may use a plugin for their own member subject, or for a household they are an *adult* of, and only where `is_on` holds. Without `subject`, household-scoped plugins use the viewer's only household where they are on, otherwise `404`. Children of a household see nothing from household plugins until WP-2.3. `GET /api/plugins` gains `subjects` (where it is on for the viewer). Files follow the same check on the file's own subject. Consent levels and cross-member viewing are not started | As strict as DECISIONS 101 with households added; WP-2.3 widens it in `plugin_api::check_access` |
| 153 | Routes: `GET /api/admin/availability`, `PUT /api/admin/availability/{plugin}` (live plugins only, when making available), `GET /api/enablement` (the viewer, their children, their households, with only the plugins each may have on), `PUT /api/enablement/{plugin}` with `{subject, on, data?}`; `409 not_eligible` when scope, audience or the money rule refuses. Added to `api.openapi.yaml` as additions, contract version unchanged | Additive (DECISIONS 75) |
| 154 | Web: Settings has a "Turn plugins on" section (`Enablement.svelte`): checkboxes per subject (me, each child, each household) and, for admins, "Available to the family"; turning off shows keep or delete, withdrawing a plugin that is on shows a confirmation. Home lists what `GET /api/plugins` returns, which is only what is on. Wording through the `wording` token only; `putJson` joins the API helpers. Plugin screens for a household subject need a `subject` parameter in the shared renderer, left for the package that adds household screens | ARCHITECTURE section 12 |

## Open items

| Item | Needed by |
|---|---|
| Google Cloud project user type: "Personal" if offered at creation, otherwise External published to production | M0 |
| Domain name, email sending method, backup disk | M0 |
| TypeSafe (Jev) API key from console.typesafe.ai; the homepage still says "early access" | M4 |
| Default cloud LLM, its API key, and its web search pricing against the $8 research share | M4 |
| Local language model and speech model; whether the GPU is usable from containers on Ubuntu | M4 |
| Confirm the GoRules ZEN engine fits the decision-table need | M4 |
| Whether Google Calendar and Tasks scopes are classed as sensitive (not stated on the pages read; assumed yes) | M3 |
| The original idea list has no items 9 and 10; nothing was added for them | — |

## What has and has not been checked

Checked against the vendors' own pages on 2026-12-06:

- **Jev:** endpoint `POST https://api.typesafe.ai/v1/systemone`, bearer key; $0.042 per million input tokens, output free; self-serve pay as you go; no training on customer inputs; zero data retention only on a custom plan; hosted in the United States. Rate limits are per account and were not read.
- **Google sign-in:** External apps in Testing status lose non-sign-in authorisations after seven days; `drive.file` is non-sensitive.
- **GoRules ZEN engine:** MIT licence, Rust crate `zen-engine` (version 2), decisions stored as JSON.
- **WebAssembly from Rust:** `cargo build --target wasm32-wasip2` with `wit-bindgen`; `cargo-component` is being deprecated.

Not checked: no tool or library named in these documents has been installed or run. Local model and speech performance on the Framework Desktop is unmeasured.
