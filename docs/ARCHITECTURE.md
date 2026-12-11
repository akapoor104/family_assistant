# Architecture

How the Family Assistant is built. What it must do is in [DESIGN_SPEC.md](DESIGN_SPEC.md); the plugin contract is in [PLUGIN_SDK.md](PLUGIN_SDK.md).

## 1. Shape of the system

One Rust process, one SQLite file, one folder of plugins, one web app.

```mermaid
flowchart LR
  subgraph Devices
    A[Phone / tablet / laptop<br/>SvelteKit PWA]
    H[Nest Hub<br/>Calendar, later cast page]
  end
  T[Cloudflare Tunnel<br/>HTTPS]
  subgraph Home server
    S[fa-server<br/>API, login, static files]
    HO[fa-host<br/>WebAssembly runtime]
    P[(plugins/*.wasm)]
    B[fa-bus<br/>events, scheduler, tasks]
    G[fa-gateway<br/>decision ladder]
    N[fa-notify]
    I[fa-intake]
    DB[(SQLite)]
    L[Local model server]
    SP[Local speech server]
  end
  X[Hosted services<br/>Google, Jev, cloud LLMs]
  A --> T --> S
  S --> HO --> P
  S --> I --> G
  HO --> B
  HO --> G --> L
  I --> SP
  G -.non-sensitive only.-> X
  B --> N -.-> X
  N -.-> H
  HO --> DB
  B --> DB
```

Everything inside "Home server" is a single binary (`fa-server`) plus the local model and speech servers, run with Docker Compose. The web app is built to static files and served by the same binary, so there is one thing to deploy.

## 2. Components

| Crate | Responsibility | Depends on |
|---|---|---|
| `fa-core` | Types shared by everything: ids, roles, modes, consent levels, data classes, event envelope, errors | none |
| `fa-store` | SQLite access, migrations, the record store plugins use, field encryption, audit log | core |
| `fa-bus` | Event bus with a persisted queue, scheduler, the Tasks entity | core, store |
| `fa-gateway` | Decision ladder, privacy guard, budget ledger, provider adapters | core, store |
| `fa-notify` | Inbox, email, web push, Google Calendar and Tasks sync, per-member preferences | core, store |
| `fa-host` | Loads plugins, enforces manifests, hot-swap, implements the host side of the contract by calling store, bus, gateway and notify | all above |
| `fa-intake` | Routes typed or spoken input to a plugin | core, gateway, host |
| `fa-server` | HTTP API, Google login, PIN login, sessions, consent decisions, serves `web/` | all above |
| `fa-plugin-sdk` | Plugin-side helpers over the generated contract bindings | contract only |
| `fa-cli` | Backup, restore, plugin validate and install, member export | store, host |

**Technology choices**

| Area | Choice | Why |
|---|---|---|
| HTTP | axum on tokio | Mainstream, well documented |
| Database | SQLite in WAL mode via sqlx | One file, runs on a Pi, trivial backup |
| Plugin runtime | Wasmtime, component model, contract in WIT | The safe way to load and unload code in a running Rust process; sandboxed by default |
| Plugin target | `wasm32-wasip2` with `wit-bindgen` | Plain `cargo build`. This is the currently recommended path; `cargo-component` is being deprecated (checked December 2026). Pin tool versions at M1. |
| Rules | Plugin's own Rust code, plus optional decision tables run by the host (GoRules ZEN engine: `zen-engine` crate, MIT licence, JSON decision model; confirm fit at M4) | Deterministic and free |
| Local model | Any server with an OpenAI-compatible endpoint (Ollama or llama.cpp) | Swappable; model choice is configuration |
| Speech | A Whisper-class model served on the home server (whisper.cpp or faster-whisper; choose at M4) | Keeps speech, which may contain health detail, off outside services |
| Frontend | SvelteKit, static adapter, PWA | Agreed; one deployable |
| Login | Google OpenID Connect | Agreed |
| Encryption | `age` format for backups; authenticated encryption for sensitive fields | Simple, well reviewed |

## 3. The plugin runtime

A plugin is a folder:

```
plugins/installed/<plugin-id>/<version>/
├── plugin.wasm      the code
├── manifest.toml    identity, permissions, events, intents, schedules
└── assets/          optional: decision tables, data packs (tax tables, maintenance intervals)
```

**Plugins hold no state in memory.** Each call gets a fresh instance; everything durable goes through the host's store. This is what makes hot-swap simple.

**Hot-swap sequence**

1. A new version folder appears (dropped in by hand, or via `fa-cli plugin install`).
2. The host validates the manifest against its schema, checks that the plugin's contract version is one the host supports (the current and the previous minor version), and records the file hash.
3. If the manifest asks for permissions the installed version does not have, the plugin waits in "pending approval" until an admin approves it in Settings.
4. The host calls the new version's `migrate(from_version)`. If it fails, the old version stays live.
5. The registry pointer switches to the new version. Calls already running finish on the old one.
6. The previous version is kept for rollback, which is the same sequence in reverse using a stored pre-migration snapshot of that plugin's records. Anything the plugin saved after the upgrade is lost on rollback; the admin is shown how many records that is before confirming.

**Limits per call:** a time limit (2 s by default, 10 s for calls that use `classify` or `web`), a memory cap (default 64 MB), and no file, network or clock access except through host services. Slow work (text generation, research) never runs inside a call; see 5.5.

**When a plugin fails.** A failed call returns an error card to the member and is logged. Five failures in ten minutes suspend the plugin for the whole family and notify the admins; an admin resumes it or rolls it back. Events that still fail after their retries go to a dead-letter list on the System screen, where an admin can retry or discard them. A suspended plugin never blocks other plugins or the core.

## 4. Host services

The complete list of what a plugin can ask the host to do. Each must be requested in the manifest.

| Service | What it does |
|---|---|
| `store` | Read and write the plugin's own records for the current subject |
| `bus` | Publish an event |
| `tasks` | Create, update, complete tasks and reminders, each with a data class and an optional approver |
| `notify` | Send a notification with a severity |
| `decide` | Ask the decision ladder: evaluate a decision table or classify (answered at once), or generate text or research the web (answered later as an event) |
| `peer` | Read another plugin's **summary** for a subject, if consent and the manifest allow |
| `web` | Fetch from hosts on the manifest's allow-list (public data only). If the manifest names a stored credential for a host, the host attaches it; the plugin never sees the key. Private network addresses are always refused. |
| `files` | Look up, read the text of, or delete attachments a member uploaded to this plugin |
| `log` | Write a diagnostic line (never sensitive data) |

There is no service for reading another plugin's records. Plugins interact only through events and summaries. That is a deliberate limit: it keeps plugins independent and consent enforceable.

## 5. Data flows

There are four, and every feature is a combination of them.

### 5.1 A member opens a screen

```
browser → fa-server: GET /api/plugins/{id}/view/{view}?subject={member}
fa-server: is plugin enabled for subject? what may the viewer see? (private / summary / full)
  private → 404
  summary → fa-host calls plugin.summary(ctx, subject)   → summary card
  full    → fa-host calls plugin.render(ctx, view, params) → screen description (JSON)
browser renders the description with the shared components, in the viewer's mode
```

### 5.2 A member does something

```
browser → fa-server: POST /api/plugins/{id}/action/{name}  (form data)
fa-server: viewer must be the subject, an adult of the subject household, a guardian, or a delegate for this plugin
fa-host calls plugin.action(ctx, name, payload)
  plugin: store.put(...), tasks.upsert(...), bus.publish(...)
  returns: a screen description or a short result
```

### 5.3 Something happens (events and schedules)

```
plugin A: bus.publish("event.birthday.upcoming", payload)
fa-bus: saves the event, finds subscribers from manifests
  for each subscriber B: enabled for the event's owner? consent allows? data class allowed?
  fa-host calls B.handle_event(ctx, event)       (retried on failure, at least once)
scheduler: fires "schedule.<plugin>.<name>" events at the times plugins registered
```

Example chain: Event Planner publishes `event.birthday.upcoming` → Shopper proposes gift ideas and publishes `purchase.planned` → Retirement & Tax Planner (or a later budget plugin) notes the planned spend.

### 5.4 A member types or speaks into the intake box

```
browser → fa-server: POST /api/intake  { text }   or   { audio } → local speech server → text
fa-intake:
  1. privacy guard labels the text: public / personal / sensitive
  2. route to a plugin: manifest intent patterns → local model → Jev (only if not sensitive)
  3. fa-host calls plugin.intake(ctx, text) → a confirmation card ("Add tire rotation, 3 March?")
     or one follow-up question; the answer comes back with the original text (two rounds at most)
browser shows the card; on confirm it is an ordinary action (5.2)
```

Nothing is saved until the member confirms. If no plugin claims the input, intake offers to save it as a plain task.

Intake always acts as the signed-in member. Audio is discarded after transcription.

### 5.5 Slow work: generation and research

```
plugin (inside an action or event): decide.generate(...) or decide.research(...) → request id, returns at once
  plugin saves a "pending" record and returns a screen with a pending component
fa-gateway: queues the job, checks privacy and budget, runs it on the allowed step
  when done: fa-bus delivers "decide.result" { request id, tag, ok, text, sources } to the same plugin
plugin.handle_event: saves the result (or its fallback if unavailable), may notify the member
```

`rules` and `classify` are answered inside the call because they are fast. Everything else is asynchronous, so no plugin call waits on a model.

### 5.6 Keeping screens current

When a plugin writes a record, the server tells open browsers showing that plugin for that subject (server-sent events), and the renderer reloads the view. This is how a pending card turns into a result without the member refreshing.

## 6. Consent enforcement

Consent is decided in one place, `fa-server`, before a plugin is called.

- Each request has a **viewer** (who is asking) and a **subject** (whose data).
- The server looks up the level the subject granted the viewer for that plugin and chooses which plugin export to call (section 5.1). The plugin cannot return more than it was asked for.
- Per-item private records are filtered out by `store` when viewer and subject differ.
- Events carry an owner and a data class. The bus delivers an event to a plugin only if that plugin is enabled for the owner; cross-member delivery additionally needs Full consent.
- `peer` summary calls go through the same lookup.
- Full views of another member's data are written to the audit log.
- **Households.** A subject is a member or a household. Household data is owned by that household's adults: they need no grant to see it, and any of them can set its sharing. Children of the household and members of other households get what the sharing levels allow.
- **Delegates.** A delegate grant (owner, delegate, plugin) lets one adult act as another for one plugin. Every delegate action is in the audit log.
- **Tasks for other people.** A plugin may assign a task to the subject, or to a member of the subject household. A task for anyone else arrives as a request the assignee accepts or declines, unless the person acting is the assignee's guardian.
- **Outbound channels.** `fa-notify` checks the data class of every task and notification before it leaves the server. Sensitive items go to Google Calendar and Tasks, email, web push and SMS with a generic title and a link, unless the member opted in to full titles on their own calendar.
- **Feed and feedback.** Feed items inherit the sharing level of the plugin they came from. Feedback can only be left by someone who was shown the Full view.

## 7. The decision ladder (`fa-gateway`)

Plugins never call an AI provider directly. They call `decide`, state the data class, and the gateway picks the cheapest step allowed.

| Step | What | Cost | Allowed data classes |
|---|---|---|---|
| 1 | Rules: plugin code, or a decision table the host evaluates | Free | All |
| 2 | Local model on the home server | Electricity | All |
| 3 | Jev (hosted decision model: yes/no, choose one, score) over HTTPS | $0.042 per million input tokens, output free (vendor documentation, December 2026) | Public; personal after redaction |
| 4 | Cloud LLM: Claude, OpenAI or Gemini, chosen by configuration; with web search for research | Per token, plus search charges | Public; personal after redaction |

**Four request kinds**

- `rules(table, input)` → step 1 only.
- `classify(question, options, state, data_class)` → step 1 if the plugin supplied a rule, else 2, else 3.
- `generate(prompt, data_class, opts)` → step 2; step 4 only for public or redacted text when the plugin asks for higher quality and budget remains. Asynchronous.
- `research(question, opts)` → step 4 with web search. Public or redacted questions only. Returns text with its sources. Asynchronous. Results are cached for a week.

Jev is hosted in the United States and offers zero data retention only on a custom plan, so it is treated like any other hosted service: no sensitive data.

**Privacy guard.** The plugin labels the data class; the gateway also checks independently with pattern rules (amounts next to account words, medical terms, member names, dates of birth, addresses). If the two disagree the stricter label wins. Personal data is redacted by swapping names and identifiers for placeholders, which are swapped back in the response. Sensitive data is refused at steps 3 and 4 regardless of what the plugin asked.

**Budget.** Every hosted call is priced and written to a ledger. One monthly cap for the family, with optional sub-caps per plugin. Research has its own sub-cap (default $8 of the $20) and a daily request limit per plugin, because searches cost more per call. At 80% the admin is notified; at 100% steps 3 and 4 return "unavailable" and plugins fall back. Identical requests are cached.

**Provider adapters.** One small trait with four implementations (OpenAI-compatible, Anthropic, Gemini, Jev). The OpenAI-compatible adapter also serves the local model. Keys are held by the gateway and never reach plugins.

## 8. Data model

One SQLite database. Plugins never see SQL.

| Table | Holds |
|---|---|
| `members` | id, name, role, mode, birth year, Google subject or PIN hash |
| `households`, `household_members` | the homes in the family and who belongs to each |
| `delegations` | owner, delegate, plugin |
| `devices` | enrolled devices for PIN login and hub display |
| `sessions` | server-side sessions |
| `plugins` | installed versions, state (pending, active, disabled), approved permissions |
| `enablement` | which plugin is on for which member |
| `consent` | owner, plugin, audience, level |
| `records` | plugin id, collection, record id, subject, data class, private flag, JSON body (encrypted when sensitive), timestamps |
| `events` | persisted event queue with delivery state per subscriber |
| `schedules` | plugin-registered recurring triggers |
| `tasks` | title, public title, data class, assignee, approver, due, recurrence, source plugin, state, external calendar id |
| `notifications` | inbox items and delivery state per channel |
| `summary_files` | imported or interview-built summary files (see DATA_FORMATS) |
| `ledger` | hosted AI spend |
| `audit` | who viewed or changed what |
| `files` | attachment metadata; the encrypted file itself is on disk beside the database |
| `feed`, `feedback` | feed items, reactions, notes, ask-to-see requests; comments and cheers on shared screens |
| `jobs` | queued generation and research requests |
| `dead_letters` | events that failed all retries |
| `secrets` | encrypted API keys and Google tokens |

## 9. Security

| Threat | Control |
|---|---|
| Outsider reaches the server | HTTPS only: through the Cloudflare Tunnel (no open port), or on a cloud VM without a tunnel through Caddy on ports 80 and 443 (DECISIONS 902, 905); Google sign-in with an email allow-list, rate limits |
| Stolen family tablet | PIN works only on enrolled devices; admin can revoke a device; lockout after five wrong PINs; sensitive actions need a recent Google sign-in |
| A faulty or hostile plugin | Sandbox; only approved host services; no direct file, network or database access; time and memory limits; allow-listed web hosts |
| Sensitive data leaking to AI providers | Data classes; independent privacy guard; steps 3 and 4 refuse sensitive data |
| Member sees more than intended | Single consent decision point; plugins cannot bypass it; audit log visible to the owner |
| Disk loss or theft | Encrypted sensitive fields; encrypted backups; volume encryption recommended on the host |
| Runaway AI spend | Ledger and hard cap |
| Lost Google token or key | Stored encrypted; minimal scopes requested only when a feature is turned on |
| Cross-site request forgery | Same-site cookies, a token header on every state-changing request, and an origin check |
| Sensitive detail on outside channels | Data class on tasks and notifications; generic titles off the server; speech transcribed locally |
| Key theft with the database | Master key in a file outside the database and outside backups; backups encrypted to a public key whose private half is only on the recovery sheet |
| All admins locked out | Two admins recommended; `fa-cli admin grant` from the server console |
| Data left on a shared device | Shared devices keep no offline cache; sign-out clears caches |

**Google scopes:** `openid email profile` for login; Calendar and Tasks scopes per member when they enable sync; `drive.file` (only files the app created) for the admin's backup.

**Google project setup (checked against Google's documentation, December 2026).** An External app left in "Testing" status has its authorisations expire after seven days whenever it asks for more than sign-in scopes, which would break Calendar sync and Drive backup weekly. Either choose the "Personal" user type when the project is created (no seven-day expiry, no warning screen; it cannot be chosen later), or publish the External app to "In production" and accept the unverified-app warning, which allows up to 100 users in the project's lifetime. `drive.file` is a non-sensitive scope. Whether the Calendar and Tasks scopes count as sensitive was not stated on the pages read; assume they do.

## 10. Hosting phases

| Phase | Host | Notes |
|---|---|---|
| H1 | Framework Desktop at home, Ubuntu | Docker Compose: `fa-server`, local model server, local speech server, `cloudflared`. If the model servers cannot use the GPU from a container, they run directly on the host and the gateway points at them. |
| H2 | Raspberry Pi (optional) | Same images built for ARM64. Step 2 of the ladder is off, or points at the Framework Desktop over the home network. The same goes for voice. |
| H3 | Cloud server | A small VM with the same server. Without a tunnel, `compose.cloud.yaml` puts Caddy in front, which serves HTTPS on ports 80 and 443 with a Let's Encrypt certificate (DECISIONS 902, 905); with a tunnel, `compose.yaml` as at home. Step 2 is off unless a home machine is reachable. Voice likewise. |

Moving between phases is: backup on the old host, restore on the new one, repoint the tunnel. Configuration is one file plus environment secrets, the same in every phase.

## 11. Backup

1. Nightly: a consistent snapshot of the SQLite file plus attachments, the `plugins/` folder and configuration.
2. Compressed, then encrypted to a backup public key. The private half is not kept on the server; it is on the recovery sheet printed at setup, together with the master key.
3. Written to a local backup disk. Retention: 7 daily, 4 weekly, 12 monthly.
4. Uploaded to a Google Drive folder the app created.
5. `fa-cli restore` rebuilds a server from any backup. A restore drill is part of setup and of each hosting move.
6. A failed backup raises an "action needed" notification to admins.

## 12. Frontend

- SvelteKit single-page app, installable, with a service worker for offline viewing of the last-loaded Home and Tasks. Devices enrolled as shared keep no offline copy, and signing out clears the cache.
- **One renderer for all plugin screens.** Plugins return a screen description from a fixed component set ([PLUGIN_SDK.md](PLUGIN_SDK.md) section 5); the renderer draws it. Plugin swaps need no frontend rebuild.
- **Modes are design tokens.** Text scale, spacing, contrast, items per screen and wording level are set per mode, so every plugin gets Kid, Senior and Hub presentation without plugin-specific work. A plugin can mark a component "hide in Kid mode" or supply simpler wording.
- Core screens written directly in Svelte: Home, Family, Feed, Tasks, Inbox, Reviews, Settings (members, households, plugins, sharing, delegates, devices, budget, backup) and System (admins only).
- Under any plugin screen shown at Full level to someone other than its owner, the core adds a feedback strip (comments and cheers). Plugins do not build this.
- Voice records audio in the browser and sends it to the server for local transcription. The button is hidden when the server reports no speech model.

## 13. What is deliberately left out

- No microservices, message broker or separate cache. One process and one file are enough for one family.
- No plugin-supplied frontend code. It would break hot-swap and the security boundary.
- No direct plugin-to-plugin calls beyond summaries.
- No bank connections. Financial data arrives as a summary file ([DATA_FORMATS.md](DATA_FORMATS.md)).

## 14. Operations

- **System screen (admins).** Plugin states (active, pending approval, suspended), last backup and its size, AI spend against the cap, local model and speech server status, queued jobs, dead-lettered events, disk space.
- **Key management.** A master key is generated at setup and kept in a file readable only by the server, outside the database and outside backups. Field encryption keys are derived from it. `fa-cli key rotate` re-encrypts under a new key. Losing both the server and the recovery sheet means backups cannot be opened; setup makes the admin confirm the sheet is stored.
- **Upgrading the core.** `fa-cli backup` → start the new image → migrations run at start → health check. Rolling back is the previous image plus that backup. Because the plugin contract is versioned, a core upgrade must keep supporting the previous minor contract version, so installed plugins keep working.
- **Housekeeping.** Delivered events and finished jobs are pruned after 90 days; the audit log is kept for two years.
- **Continuous integration.** GitHub Actions on every pull request: format, lint, unit tests, plugin scenario tests, web component tests. A browser end-to-end suite runs the acceptance scenarios against a fake identity provider before each milestone is closed.
