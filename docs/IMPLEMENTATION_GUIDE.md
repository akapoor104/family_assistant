# Implementation Guide

How to build this with Claude Code, using smaller models and subagents where they fit, inside a modest plan.

## 1. Approach

- **Contract first.** `wit/` and `schemas/` are written and reviewed once (M1), then frozen. Everything else is built against them, which is what lets work proceed in parallel.
- **One package, one owner.** Each work package owns a crate, a plugin folder or a set of web routes. Two agents never edit the same package at once.
- **Small sessions.** Each package is sized to finish in one focused session with its own tests. Start a fresh session per package and point it at the listed documents only.
- **Verify cheaply.** Crates have unit tests; plugins have scenario tests that run without a server; the web app has component tests. A package is done when its checks pass, not when the code is written.

## 2. Which model for what

| Kind of work | Model tier | Examples |
|---|---|---|
| Contract and security design, cross-crate review | Highest (Fable or Opus) | WP-1.1, WP-2.3, WP-4.2, milestone reviews |
| Core crates with real logic | Middle (Sonnet) | host runtime, bus, gateway, server, renderer |
| Template-following work | Lowest (Haiku) | new plugins from the template, CRUD screens, schema fixtures, scenario tests, docs upkeep |

Rule of thumb: if a working example of the same shape already exists in the repository, use the lowest tier.

## 3. Using subagents

- Use a subagent per package when two or more packages in a milestone have no dependency on each other (marked ∥ below). Give each its own git worktree.
- A subagent's brief contains: the package id, the files it owns, the documents to read, the acceptance checks, and "do not edit `wit/`, `schemas/` or other packages; report needed contract changes instead".
- Keep to three or four subagents at once. Review and merge one at a time.
- Use a read-only exploration agent for "where is X" questions once the codebase grows, to keep the main session small.

## 4. Work packages

`Deps` lists packages that must be merged first. ∥ marks packages that can run in parallel with their neighbours.

### M0 — Skeleton

| Id | Package | Owns | Deps | Tier | Done when |
|---|---|---|---|---|---|
| WP-0.1 | Workspace and CI | `Cargo.toml`, crate stubs, lint and test scripts, git init | — | Low | `cargo build` and `cargo test` pass on empty crates |
| WP-0.2 | Core types | `crates/fa-core` | 0.1 | Mid | Types for ids, roles, modes, consent, data classes, event envelope, with serde tests |
| WP-0.3 ∥ | Store base | `crates/fa-store` | 0.2 | Mid | Migrations run; members, sessions, secrets tables; encrypted secret round-trip test |
| WP-0.4 ∥ | Web shell | `web/` | 0.1 | Mid | SvelteKit static build; Home, Settings placeholders; mode tokens (Standard, Kid, Senior, Hub); PWA manifest |
| WP-0.5 | Server and Google login | `crates/fa-server` | 0.3, 0.4 | Mid | Allow-listed Google sign-in; server sessions; serves `web/`; login rate limit; integration test with a fake identity provider |
| WP-0.6 ∥ | Deploy | `deploy/` | 0.5 | Low | Docker Compose with server and `cloudflared`; setup notes; health endpoint |
| WP-0.7 ∥ | Local backup and restore | `crates/fa-cli`, part of `fa-store` | 0.3 | Mid | Snapshot encrypted to the backup public key, with retention; master key file and recovery sheet; `restore` rebuilds a working server in a test |
| WP-0.8 ∥ | CI and repo hygiene | `.github/workflows`, `.gitignore` | 0.1 | Low | Format, lint and tests run on every pull request; secrets and data paths ignored |

### M1 — Plugin runtime

| Id | Package | Owns | Deps | Tier | Done when |
|---|---|---|---|---|---|
| WP-1.1 | Contract | `wit/`, `schemas/` (manifest, view, event, record, task, summary card, file reference, data pack header, feed and feedback, and `api.openapi.yaml` for the web-to-server API) | 0.2 | High | Reviewed against PLUGIN_SDK, DATA_FORMATS and ARCHITECTURE section 5; contract version 0.1 recorded; example documents validate |
| WP-1.2 | Record store | `fa-store` records | 1.1 | Mid | Scoped get/put/query/delete; private flag; sensitive bodies encrypted |
| WP-1.3 | Host runtime | `crates/fa-host` | 1.1, 1.2 | Mid | Loads a component; enforces manifest permissions, time and memory limits; `store` and `log` wired |
| WP-1.4 ∥ | Plugin SDK and template | `crates/fa-plugin-sdk`, `plugins/_template` | 1.1 | Mid | Template builds to a component and passes a scenario test |
| WP-1.5 ∥ | View renderer | `web/` renderer and components | 1.1 | Mid | Every component in the view schema renders in all four modes; sample views in a gallery page |
| WP-1.6 | Hot-swap | `fa-host` registry and watcher | 1.3, 1.4 | Mid | Install, approve, migrate, switch, rollback; test swaps versions under concurrent calls |
| WP-1.7 | Plugin API routes | `fa-server` | 1.3, 1.5 | Mid | View and action routes; template plugin usable in the browser |
| WP-1.8 ∥ | Plugin CLI | `fa-cli plugin validate/test/install` | 1.3, 1.4 | Low | Commands work on the template; scenario runner uses an in-memory host |
| WP-1.9 ∥ | Attachments | `fa-store` files, upload route, host `files` service, `upload` and `file` components | 1.2, 1.5 | Mid | Encrypted on disk, size and type limits, included in backup, deleted with their record |

### M2 — Core services

| Id | Package | Owns | Deps | Tier | Done when |
|---|---|---|---|---|---|
| WP-2.1 | Members, households, devices, PIN | `fa-server`, `fa-store`, Settings screens | M1 | Mid | Invite, roles, households and membership, guardian links, delegate grants, enrolled devices (personal or shared), PIN login with lockout, cross-site request protection, `fa-cli admin grant` |
| WP-2.2 ∥ | Enablement | server, Settings screens | M1 | Low | Family availability and per-member on/off; disabled plugins invisible and inert |
| WP-2.3 | Consent and audit | `fa-server`, `fa-store` | 2.1, 2.2 | High to design, Mid to build | Level lookup; viewer/subject routing to `summary` or `render`; fixed rules from the spec; audit log; a table-driven test of every role, household and delegate pairing |
| WP-2.4 ∥ | Bus and scheduler | `crates/fa-bus` | M1 | Mid | Persisted queue, at-least-once delivery, retries, schedules firing, consent filter hook |
| WP-2.5 ∥ | Tasks | `fa-bus` tasks, Tasks screen, host `tasks` service | 2.4 | Mid | Upsert by source ref, recurrence, complete, Home "Today" list; data class and public title; approver flow; requests for tasks outside the household |
| WP-2.6 ∥ | Notify | `crates/fa-notify`, Inbox screen, preferences | 2.4 | Mid | Inbox, email, web push, severity routing, quiet hours, digest; sensitive items leave the server only under a generic title (tested per channel) |
| WP-2.7 | Sharing screens | `web/` | 2.3 | Low | Per-plugin, per-audience level controls; Family view; audit viewer |
| WP-2.8 ∥ | System screen and failure handling | `fa-host`, `fa-bus`, System screen | 2.4 | Mid | Plugin suspension after repeated failures, dead-letter list with retry, health summary, live view refresh over server-sent events |

### M3 — First plugins

| Id | Package | Owns | Deps | Tier | Done when |
|---|---|---|---|---|---|
| WP-3.1 ∥ | `home-maintenance` | `plugins/home-maintenance` | M2 | Mid (it becomes the reference) | Views, actions, schedule, default interval pack, summary, report, scenarios |
| WP-3.2 ∥ | `car-care` | `plugins/car-care` | M2 | Low, following 3.1 | Same checklist |
| WP-3.3 ∥ | Google Calendar and Tasks sync | `fa-notify` | 2.5 | Mid | Per-member opt-in, incremental scope request, create/update/delete mirrored, tested against a fake API |
| WP-3.4 ∥ | Drive backup | `fa-cli`, `fa-store` | 0.7 | Mid | Upload with `drive.file`; restore from Drive; failure notification |

### M4 — Decision ladder and intake

| Id | Package | Owns | Deps | Tier | Done when |
|---|---|---|---|---|---|
| WP-4.1 | Gateway core and adapters | `crates/fa-gateway` | M2 | Mid | Provider trait; OpenAI-compatible (local and hosted), Anthropic, Gemini, Jev adapters; recorded-response tests; job queue delivering `decide.result` events |
| WP-4.2 | Privacy guard | `fa-gateway` | 4.1 | High to design, Mid to build | Class checks, redaction and restore, refusal of sensitive data at hosted steps; adversarial test set |
| WP-4.3 ∥ | Budget ledger | `fa-gateway`, Settings budget screen | 4.1 | Mid | Pricing table, cap, 80% warning, hard stop, cache |
| WP-4.4 ∥ | Rules | `fa-gateway`, host `decide.rules` | 4.1 | Mid | Decision tables from plugin assets evaluated by the host |
| WP-4.5 | Intake | `crates/fa-intake`, intake box, `confirm` flow | 4.1, 4.2 | Mid | Text routing by intents, local model, then Jev; confirmation card; fallback to plain task |
| WP-4.6 ∥ | Voice | `web/` recorder, audio intake route, speech adapter | 4.5, 4.7 | Mid | Audio recorded in the browser, transcribed by the local speech server, discarded after; button hidden when no speech server; browser recognition never used |
| WP-4.7 ∥ | Local model and speech setup | `deploy/` | 4.1 | Mid | Language and speech servers on the Ubuntu Framework Desktop, in containers if the GPU is usable there, otherwise on the host; health checks; setup notes |
| WP-4.8 ∥ | Research | `fa-gateway` | 4.1, 4.2, 4.3 | Mid | `research` through a cloud LLM with web search; public or redacted questions only; sources returned; research sub-cap, per-plugin daily limit, one-week cache |

### M5 — Planners and coaches

| Id | Package | Owns | Deps | Tier | Done when |
|---|---|---|---|---|---|
| WP-5.1 | Interviews and summary files | `interview` component, `summary_files` store, import screen, schemas | M4 | Mid | Financial and health interviews produce valid files; import previews before save; versions kept |
| WP-5.2 ∥ | `event-planner` | plugin | M4 | Low | Checklist as 3.1, plus `event.birthday.upcoming` |
| WP-5.3 ∥ | `shopper` | plugin | M4 | Mid | Gift and bargain modes; reacts to birthday event; no names in outbound requests (tested) |
| WP-5.4 ∥ | `health-coach` | plugin | 5.1 | Mid | Habits, check-ins, local-only wording, Kid and Senior presentation, works with AI off |
| WP-5.5 ∥ | `career-skill-coach` | plugin | 5.1 | Mid | Adult and child paths; weekly practice tasks; milestones |
| WP-5.6 | `retirement-tax-planner` | plugin, tax data pack | 5.1 | Mid, with a High review of the calculations | Projection scenarios, tax estimate, dated checklist; all arithmetic local and unit tested against worked examples; disclaimers; tax data pack with source and reviewer header, refused when unreviewed |

### M6 — Reviews and polish

| Id | Package | Owns | Deps | Tier | Done when |
|---|---|---|---|---|---|
| WP-6.1 | Reviewer | core service, Reviews screen | M5 | Mid | Monthly, quarterly, annual; per member and family; consent honoured |
| WP-6.2 ∥ | Hub dashboard | `web/` hub route, device token | M2 | Low | Read-only summary-level page for an enrolled display |
| WP-6.3 ∥ | Accessibility pass | `web/` | M5 | Mid | WCAG 2.1 AA checks pass in all modes |
| WP-6.4 ∥ | Export and delete | `fa-cli`, Settings | M2 | Low | Member data export and deletion with confirmation |
| WP-6.6 ∥ | Family feed | core service, Feed screen | M2 | Mid | Milestones, reactions, notes, ask-to-see requests, discoverable plugin use; sharing levels honoured; guardians can read a child's notes |
| WP-6.7 ∥ | Feedback | core service, feedback strip in the renderer | M2 | Low | Comments and cheers under Full-level shared screens; `feedback.received` delivered |
| WP-6.8 ∥ | Operations | `fa-cli`, `deploy/` | M3 | Low | `key rotate`, core upgrade and rollback procedure, pruning jobs; browser end-to-end suite for the acceptance scenarios |
| WP-6.5 | Acceptance run | — | all | High | All scenarios in DESIGN_SPEC section 13 pass |

### M7, M8 — Other hosts

| Id | Package | Deps | Tier | Done when |
|---|---|---|---|---|
| WP-7.1 | ARM64 images and Pi notes | M3 | Low | Restore from an H1 backup onto a Pi; ladder step 2 off or remote |
| WP-8.1 | Cloud deploy notes and Compose profile | M3 | Low | Restore onto a VM; HTTPS; backups continue |

### M9 — Operations and onboarding

| Id | Package | Owns | Deps | Tier | Done when |
|---|---|---|---|---|---|
| WP-9.1 | Operator tooling, plugin tooling, role docs | `deploy/fa`, `deploy/lib/`, `deploy/versions.env`, `scripts/` (plugin, pin, docs scripts), `fa-cli plugin list` and `ai check`, `fa-gateway` `list_models`, Dockerfile plugin stage, CI jobs, `docs/README.md`, `docs/roles/`, `docs/cheatsheets/`, `docs/operations/`, `docs/PLUGIN_DEVELOPMENT.md` | M8 | High (lead) | `init`, `doctor`, `update` work on each host kind as far as CI can run them; every plugin checked in CI; docs links checked in CI (DECISIONS 920–936) |

## 5. Checklist for every plugin package

0. Started with `scripts/new-plugin.sh`; `scripts/plugin-check.sh <id>` passes (docs/PLUGIN_DEVELOPMENT.md).
1. Row exists in PLUGIN_CATALOG; new topics added to the event catalogue.
2. Manifest validates; permissions are the minimum needed.
3. `render`, `action`, `summary` implemented; `report` where there is something to report.
4. Every `put`, `publish` and `decide` call labelled with a data class.
5. Works with `decide` returning `unavailable`.
6. Views read well in Kid and Senior modes, or are hidden there on purpose.
7. Scenario tests cover: first use, a normal action, a scheduled event, the summary, and an upgrade through `migrate` once a second version exists.
8. No sensitive values in events, logs or summaries.
9. `scope` is set correctly, and the scenarios include two households with separate data where the scope is household.
10. Sensitive tasks have a safe public title; slow work uses `pending` and `decide.result`; research answers show sources.
11. Any yearly figures are in a data pack with a source and reviewer header.

## 6. Milestone review

At the end of each milestone, one session on the highest tier reviews the merged work against DESIGN_SPEC, ARCHITECTURE section 9 (security) and this guide, and records any contract change requests in DECISIONS.md before the next milestone starts.
