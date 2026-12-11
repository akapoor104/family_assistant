# Plugin SDK

The contract between the core and a plugin. This is the document a plugin author (person or model) works from. The machine-readable versions live in `wit/` and `schemas/` and are authoritative once written.

## 1. What a plugin is

- One WebAssembly component (`plugin.wasm`), built from a Rust crate in `plugins/<plugin-id>/`.
- One `manifest.toml`.
- Optional `assets/`: decision tables and data packs.

A plugin keeps no state between calls, has no direct access to files, network, clock or database, and never checks consent. It receives a context, does its work through host services, and returns JSON.

## 2. Manifest

```toml
id          = "car-care"
contract    = "0.1"               # contract version this plugin was built against
name        = "Car Care"
version     = "0.1.0"
family      = "vehicles"
category    = "general"           # optional: "money" | "health" | "general"; read from family when absent
archetypes  = ["scheduler", "tracker"]
audience    = "adults"            # "everyone" | "adults" | "guardian-managed"
scope       = "household"         # "member" | "household" | "both": who owns this plugin's data
description = "Keeps each vehicle's maintenance on schedule."

[permissions]
services  = ["store", "tasks", "notify", "bus", "decide"]
web_hosts = []                    # allow-list for the web service
# web_credentials = [{ host = "api.example.com", secret = "example_key" }]   # the host attaches the stored key
data_class_max = "personal"       # highest class this plugin stores: public | personal | sensitive
decide    = ["rules", "classify"] # any of: rules, classify, generate, research
peers     = []                    # plugins whose summary this one may read

[events]
publishes  = ["vehicle.service.due", "vehicle.service.done", "purchase.planned"]
subscribes = ["schedule.car-care.daily"]

[[schedules]]
name = "daily"
every = "1d"
at    = "07:00"

[[intents]]                       # used by intake routing
examples = ["rotate the tires", "oil change at 45000 miles", "car battery replaced"]
keywords = ["tire", "oil change", "battery", "mileage", "car", "vehicle"]

[[views]]
id    = "home"
title = "Vehicles"

[[views]]
id    = "vehicle"
title = "Vehicle detail"

[summary]
safe_fields = ["status", "next_due_label"]   # what Summary-level sharing may show
```

The manifest is validated against `schemas/manifest.schema.json`. Anything in `[permissions]` that is new compared with the installed version needs admin approval.

`category` tells the core how to treat the plugin's data: `money` is never on for a child, is Private by default and shows children status words only; `health` is Private by default and a guardian may turn it on for a child; `general` is neither. Without it the core reads `family` (`money`, `health`), and treats any other plugin that may store `sensitive` data as money, the stricter reading. `audience` decides who the plugin may be turned on for: `everyone`, `adults` (admins and adults), or `guardian-managed`, which means children only: a guardian turns it on for their child, and it is never on for a household or an adult. A money plugin is never on for a child, whatever the audience. `scope` decides what `ctx.subject` is: a member id for `member`, a household id for `household`. A plugin with `both` receives whichever the member chose when creating the item. `contract` must be a version the host supports, or the plugin is refused at install.

## 3. What a plugin exports

Sketch of the contract. The final form is `wit/family-assistant.wit`, which differs in a few details listed in [DECISIONS.md](DECISIONS.md) entry 69. Structured values cross the boundary as JSON strings to keep the contract small and stable.

```wit
package family:assistant@0.1.0;

interface types {
  record ctx {
    viewer: string,        // member id of who is acting; "system" for events and schedules; "display" for a hub display
    subject: string,       // member id or household id whose data this call concerns
    role: string,          // admin | adult | child (a hub display is "child", the strictest)
    mode: string,          // standard | kid | senior | hub
    now: string,           // ISO 8601, from the host
    timezone: string,
  }
  record event {
    id: string,
    topic: string,
    owner: string,
    data-class: string,
    payload: string,       // JSON
    at: string,
  }
  variant error { invalid(string), denied(string), unavailable(string), failed(string) }
}

world plugin {
  import store;  import bus;  import tasks;  import notify;
  import decide; import peer; import web;    import log;
  import files;

  export render:       func(c: ctx, view: string, params: string) -> result<string, error>;
  export action:       func(c: ctx, name: string, payload: string) -> result<string, error>;
  export handle-event: func(c: ctx, e: event) -> result<_, error>;
  export intake:       func(c: ctx, text: string) -> result<string, error>;
  export summary:      func(c: ctx) -> result<string, error>;
  export report:       func(c: ctx, period: string) -> result<string, error>;
  export migrate:      func(from-version: string) -> result<_, error>;
}
```

| Export | Called when | Returns |
|---|---|---|
| `render` | A member with Full access opens a view | A screen description (section 5) |
| `action` | A member submits a form or presses a button | A screen description, or `{"ok": true, "message": "..."}` |
| `handle-event` | A subscribed event or schedule fires, an asynchronous result arrives, or feedback is left on one of its screens | Nothing |
| `intake` | Intake routed text to this plugin | A confirmation card containing the action to run on confirm; or `{"ask": "...", "options": [...]}` for one follow-up question; or `{"claim": false}` |
| `summary` | Home and Family cards, Summary-level sharing, `peer` calls, Hub mode | `{"status": "ok|attention|urgent", "headline": "...", "metrics": [...]}` using only `safe_fields` |
| `report` | The reviewer builds a monthly, quarterly or annual review | A report section: highlights, numbers, suggested next steps |
| `migrate` | A new version is installed over an older one | Nothing; fails safe |

The SDK provides defaults for `intake` (does not claim), `report` (empty section) and `migrate` (no-op), so the smallest plugin implements `render`, `action` and `summary`.

## 4. Host services

| Service | Functions | Notes |
|---|---|---|
| `store` | `get(collection, id)`, `put(collection, id, json, opts)`, `delete(collection, id)`, `query(collection, filter)` | Always scoped to this plugin and `ctx.subject`. `opts` sets data class and the private flag. Filters are simple field comparisons and ordering. |
| `bus` | `publish(topic, json, data_class)` | Topic must be listed under `publishes`. |
| `tasks` | `upsert(task)`, `complete(id)`, `remove(id)`, `list(filter)` | Tasks appear on Home, sync to Google Calendar/Tasks if the member enabled it, and drive reminders. Each task has a data class; give sensitive tasks a `public_title` or the host uses a generic one off the server. A task may name an `approver`. Tasks for people outside the subject's household arrive as requests. |
| `notify` | `send(severity, title, body, link)` | The host picks channels from the member's preferences. |
| `decide` | `rules(table, input)`, `classify(question, options, state, data_class)`, `generate(prompt, data_class, opts)`, `research(question, opts)` | See ARCHITECTURE section 7. `rules` and `classify` answer in the call. `generate` and `research` return a request id and answer later (below). Any of them may be `unavailable` when budget or privacy rules prevent the call; the plugin must handle that. |
| `peer` | `summary(plugin_id)` | Another plugin's summary for the same subject. Plugin must be listed under `[permissions] peers`. |
| `web` | `fetch(url, opts)` | Allow-listed hosts only; requests must carry no personal or sensitive data. Credentials named in the manifest are attached by the host. |
| `log` | `info(msg)`, `warn(msg)` | No sensitive data. |
| `files` | `info(id)`, `text(id)`, `delete(id)` | Attachments arrive through an `upload` field; the action receives the file id. `text` returns extracted text where the host can produce it locally. |
| `packs` | `get(name)` | The plugin's own data pack `assets/<name>.json`, checked against `data-pack.schema.json`, with `reviewed` added. Always allowed. A pack with `reviewed: false` has not been checked by a person: say so, or refuse what depends on its figures. Use this instead of compiling the pack in. |
| `members` | `list()` | The members `ctx.subject` concerns, as `{id, name, role, generation, guardians}`: a household's members, or a member with their guardians and the members of their households. No emails. To have a child's guardian approve a task, put a guardian's id in the task's `approver`. |

### Asynchronous results

`generate` and `research` take an optional `tag` (any short string the plugin chooses) and return a request id immediately. The plugin should save a pending marker and show a `pending` component. Later the host calls `handle-event` with topic `decide.result`, which the plugin receives only if it lists `decide.result` under `[events] subscribes` (DECISIONS 317):

```json
{ "request": "req_01J...", "tag": "gift-ideas:b_42", "ok": true,
  "text": "...", "sources": [ { "title": "...", "url": "https://..." } ] }
```

When `ok` is false the payload carries `"reason": "unavailable"` and the plugin applies its fallback. Never wait for a result inside a call.

## 5. Screen descriptions

A screen is a JSON tree built from a fixed component set, validated against `schemas/view.schema.json`.

| Component | Purpose |
|---|---|
| `page` | Root: title, optional subtitle, children |
| `section` | Titled group |
| `card` | Boxed content with optional status colour |
| `stat` | One number with a label and optional trend |
| `list`, `table` | Rows of items; rows may carry actions |
| `checklist` | Tickable items bound to an action |
| `timeline` | Dated items, past and upcoming |
| `progress` | Progress toward a goal |
| `chart` | `line`, `bar` or `donut` from supplied series |
| `form` | Fields: `text`, `number`, `money`, `date`, `select`, `toggle`, `slider`, `longtext`, `upload`; submits to an action |
| `button` | Runs an action or opens a view |
| `callout` | Info, tip, warning or disclaimer text |
| `interview` | A multi-step question flow that saves progress and submits to an action |
| `confirm` | Intake confirmation card: what will be saved, confirm and edit buttons |
| `empty` | Friendly empty state with a first action |
| `file` | A stored attachment: name, type, open and delete |
| `pending` | "Working on it" placeholder for an asynchronous result |
| `sources` | A list of links backing a research answer |

Every component accepts `hide_in` (list of modes) and `simple_text` (wording for Kid and Senior modes).

Screens reload themselves when the plugin writes a record for the subject being shown, so a `pending` card becomes its result without any plugin work. The core also adds a feedback strip (comments and cheers) under screens shown to someone other than the owner; a plugin that wants to react lists `feedback.received` under `[events] subscribes`; one that does not list it gets nothing, and the feedback is still stored and shown. Only the plugin whose screen it was receives the event. For a money or health plugin the payload has no `text`: the fact and the feedback id are enough, and the text stays on the screen (see PLUGIN_CATALOG section 4 for the payload).

Likewise a plugin that makes tasks may list `task.completed` (or any other `task.*` topic in PLUGIN_CATALOG section 4) to hear about its own tasks instead of looking for them on a schedule. It receives only events for tasks whose `source` is itself.

```json
{
  "type": "page",
  "title": "Vehicles",
  "children": [
    { "type": "card", "status": "attention", "title": "Family car",
      "children": [
        { "type": "stat", "label": "Next service", "value": "Tire rotation", "note": "due 3 March" },
        { "type": "button", "label": "Mark done", "action": "service_done", "payload": { "vehicle": "v1", "service": "tire_rotation" } }
      ] },
    { "type": "button", "label": "Add a vehicle", "view": "add_vehicle" }
  ]
}
```

## 6. Archetypes

An archetype is a pattern, not a base class: it tells an author which exports matter and which services to use. The SDK ships a helper module for each.

| Archetype | Core job | Leans on |
|---|---|---|
| Tracker | Record things over time and show trends | `store`, `chart`, `summary` |
| Scheduler | Recurring tasks from intervals or seasons | `[[schedules]]`, `tasks`, decision tables |
| Reminder | One-off dated nudges | `tasks`, `notify` |
| Planner | Goal, timeline, steps, budget | `interview`, `timeline`, `progress`, `tasks` |
| Coach | Small regular goals with feedback | `store`, `decide.classify`, local-model `generate` |
| Advisor | Assess a situation and recommend | summary files, `decide.rules`, `callout` disclaimers |
| Shopper | Find and compare options for a need | `web`, public `generate`, `purchase.planned` |
| Recommender | Suggest from preferences | `store`, public `generate` |
| Monitor | Watch a value and alert on a threshold | `[[schedules]]`, `web`, `notify` |
| Reporter | Roll data up for a period | `report`, `peer` |

## 7. Rules for plugin authors

1. **Label every piece of data.** `public`, `personal` or `sensitive` on every `put`, `publish` and `decide` call. When unsure, choose the stricter one.
2. **Work without AI.** Handle `unavailable` from `decide` with a rule-based or plain fallback.
3. **Try rules first.** Use `decide.generate` only for wording or general research, never for arithmetic, dates or thresholds.
4. **Never put sensitive values in events.** Publish a fact ("retirement plan updated") not the figures.
5. **Summaries are for other people.** Only `safe_fields`, no amounts in money plugins, no clinical detail in health plugins.
6. **Confirm before saving intake.** `intake` returns a `confirm` card; the save happens in `action`.
7. **Use shared topics** from the event catalogue ([PLUGIN_CATALOG.md](PLUGIN_CATALOG.md) section 4) before inventing new ones.
8. **Version data.** Each record carries a `schema` number; `migrate` upgrades old records.
9. **Stay small.** One plugin, one job. If two jobs share no records, they are two plugins.
10. **Slow work is asynchronous.** `generate` and `research` answer later; show a `pending` component and finish in `handle-event`.
11. **Research answers show their sources.** Render the `sources` list, and never present a researched price or date as certain.
12. **Yearly figures come from a data pack.** Limits, brackets, intervals and similar figures live in `assets/` with a header naming the official source and the reviewer ([DATA_FORMATS.md](DATA_FORMATS.md) section 7). If the pack for the needed year is missing or unreviewed, say so instead of estimating.
13. **Sensitive tasks need a safe public title.** Anything health or money related must not reveal detail in the title that leaves the server.

## 7a. Summary files

`fa_plugin_sdk::summary_files` is the shared machinery for the interview, manual edit, import and versions of a summary file (DATA_FORMATS section 1; DECISIONS 470-482). Everything it stores is `sensitive` and `private`, in the plugin's own store. The manifest needs the `store` and `files` services and `data_class_max = "sensitive"`, and declares the views.

```rust
use fa_plugin_sdk::summary_files::{Person, SummaryFiles};

fn sf() -> SummaryFiles { SummaryFiles::health() }   // or SummaryFiles::financial(vec![Person::new("m_a1", "You")])

// in Plugin::render
if let Some(screen) = sf().render(cx, view, params)? { return Ok(screen); }
// in Plugin::action
if let Some(result) = sf().action(cx, name, payload)? { return Ok(result); }
// reading, for an analysis: the newest version, or any other
let latest = sf().latest_health()?;   // Option<Stored<HealthFile>>: .version, .file.data
```

- Views to declare: `<kind>_interview`, `_edit`, `_import`, `_versions`, `_version` (`kind` is `financial` or `health`); `sf.view_ids()` lists them. Link to `<kind>_versions` from the plugin's home. `<kind>_interview` takes `{ "restart": true }` to start again from the latest version.
- Actions it answers: `<kind>_save_step`, `_finish`, `_edit_save`, `_import_read`, `_import_save`, `_import_cancel`, `_discard_draft` (`sf.action_names()`).
- `list()`, `get(n)`, `latest()` and the typed `latest_financial()`, `latest_health()`, `get_financial(n)`, `get_health(n)` read versions; `save(cx, &file)` validates and writes the next version. The subject must be a household id for `financial` and a member id for `health`.
- A file read from the store or an import is already validated. To build one yourself use `Envelope::new` and `SummaryFile::validate_for(subject, today)`.
- Never copy figures from a file into an event, a log line, a summary card or a task title. Errors from this module never contain file content; keep your own messages the same.
- Contract 0.1 has no list of household members: pass the people for the financial interview yourself.
- Tests: implement `Host` in memory and use `SummaryFiles::with_host` (see `crates/fa-plugin-sdk/src/summary_files/tests.rs`).

## 8. Building and testing

Commands (`fa-cli` is `cargo run -p fa-cli --` in a checkout):

```
cp -r plugins/_template plugins/my-plugin        # then add it to the workspace members
cargo build -p fa-plugin-my-plugin --target wasm32-wasip2 --release
fa-cli plugin validate plugins/my-plugin        # manifest, component, every view and the summary against the schemas
fa-cli plugin test plugins/my-plugin            # runs the plugin's scenario files against an in-memory host
fa-cli plugin install plugins/my-plugin         # copies into <FA_DATA_DIR>/plugins/<id>/<version>/; the server picks it up
```

The commands find the component as `plugin.wasm` in the folder, the workspace's release build, or the file given with `--wasm`. An installed version goes live once an admin approves any new permissions (DECISIONS 90, 94).

**Scenario tests** are JSON files in `plugins/<id>/tests/`: a starting set of records, a sequence of calls (`action`, `handle-event`, `render`), and the expected records, tasks, events and view fragments. They run without a server, which keeps plugin work cheap to verify. A scenario may declare `members` (role, name, generation, guardians) and `households` (with their members), so approvals by a guardian and household screens can be tested; any other member id it mentions is an adult. The plugin is on for everyone in the scenario, so its tasks can be listed and ticked, and an adult of the subject household sees its private records, as on the server.

## 9. Template contents

```
plugins/_template/
├── Cargo.toml
├── manifest.toml
├── src/lib.rs          render, action, summary implemented for a tiny example
├── assets/             an example decision table
├── tests/basic.json    one scenario
└── README.md           checklist for a new plugin
```
