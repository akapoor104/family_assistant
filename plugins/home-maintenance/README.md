# Home maintenance (the reference plugin)

A household keeps a list of things in the house (a furnace, a dryer, the
drains). Each has jobs that repeat on an interval or once a season. The
plugin shows what is due, records what was done, turns each job into a
task on Home, and publishes `home.task.due` and `home.task.done`.

It is the plugin other plugins copy (start with `car-care`), so it uses the
common path through the contract and nothing exotic: store, tasks, a daily
schedule, a summary, a report, a data pack, scenario tests. No AI is used.

| | |
|---|---|
| Archetype | Scheduler |
| For | adults |
| Scope | household (`ctx.subject` is the household id) |
| Data class | personal (everything it stores and publishes) |
| Services | `store`, `tasks`, `bus` (no `notify`, no `decide`, no `web`, no `files`) |
| Publishes | `home.task.due`, `home.task.done` |
| Subscribes | `schedule.home-maintenance.daily` (07:00 every day) |
| Views | `home`, `item`, `history` |
| Summary fields | `status`, `overdue_count`, `next_due_label` |

## Layout

```
plugins/home-maintenance/
├── Cargo.toml              a cdylib depending on fa-plugin-sdk only
├── manifest.toml           identity, permissions, events, schedule, views
├── assets/
│   └── default-intervals.json   the data pack of default intervals
├── src/
│   ├── lib.rs              the Plugin impl: routes each export to a module
│   ├── model.rs            records, the task and bus calls, "mark done"
│   ├── views.rs            render
│   ├── actions.rs          action: validate, then write
│   ├── daily.rs            handle_event: the daily schedule
│   ├── summary.rs          summary and report
│   ├── pack.rs             reads the data pack
│   └── dates.rs            calendar arithmetic (a plugin has no clock)
└── tests/                  scenario files for fa-cli plugin test
```

## What to copy, and what to notice

- **One module per export.** `lib.rs` has no logic. Keep that.
- **Validate, then write.** Every action checks ids, lengths, ranges and
  dates before the first `store::put` (`actions.rs`). Nothing is trusted
  from a payload.
- **Label everything.** `Put::personal()` on every record; `DataClass::Personal`
  on every event. A task carries `"data_class": "personal"`.
- **Ids come from a counter record** (`model::next_id`); a plugin has no
  random source. Time comes from `ctx.today()`; dates are `YYYY-MM-DD`
  strings that sort as text.
- **Tasks are upserted by `source_ref`** (`job:<id>`) with a recurrence.
  The plugin's job record owns the due date; the task is how it reaches
  Home and reminders. A household's task needs an assignee, so the job
  keeps the adult who added it.
- **The schedule is idempotent.** The daily check announces each due date
  once (`notified_due`) and can run twice safely. Delivery is at least
  once, so a plugin must expect repeats.
- **Failures after a save are logged, not raised.** A task or bus problem
  must not make a person redo a saved step (`model::sync_task`,
  `model::complete`); the daily check repairs a missing task.
- **Modes.** Kid never opens an adult plugin. Senior keeps the lists and
  the Done buttons with plain wording and hides the setup forms
  (`hide_in`). Hub is read-only, drawn by the renderer.
- **Summaries are for other people.** The card shows a count and a date,
  never an item or job name.
- **Works without AI.** There is no `decide` call, so `unavailable` cannot
  matter.

## The data pack

`assets/default-intervals.json` holds the suggested jobs and intervals for
common items, with its sources (DATA_FORMATS section 7). Figures live
there, not in code (CLAUDE.md rule 10). A plugin cannot read its own
`assets/`, so `pack.rs` compiles the file in with `include_str!`.

**The pack is unreviewed.** It was drafted by a model from the named
sources and no person has checked it. The schema has no "pending" value, so
the header says `reviewed_by: "m_unreviewed"` and `reviewed_on:
"0001-01-01"`, and the home screen shows a disclaimer. An administrator
checks each figure against the sources and the appliance manuals, then puts
their own member id and the date in those two fields; the disclaimer then
disappears. See DECISIONS 246 to 248.

## Build and test

```
cargo build -p fa-plugin-home-maintenance --target wasm32-wasip2 --release
cargo run -p fa-cli -- plugin validate plugins/home-maintenance
cargo run -p fa-cli -- plugin test plugins/home-maintenance
cargo test -p fa-plugin-home-maintenance          # unit tests: dates, schedules, pack, periods
```

Scenarios (`tests/`):

| File | Covers |
|---|---|
| `first_use.json` | An empty home, adding a furnace from the pack, its screens, bad input |
| `actions.json` | Adding an item and a job, marking it done, history, Senior wording, removal, input checks |
| `intake.json` | Intake: house text becomes a confirm card, other text is not claimed, `add_reminder` |
| `daily.json` | The scheduled event: one announcement per due date, a missing task restored |
| `summary.json` | The summary card, the report, an empty household |
| `two_households.json` | Two households with separate items, jobs, tasks, history and summaries |

There is no `migrate` scenario: there is only one version. When a second
version changes how records are stored, add a seeded-records scenario that
calls `migrate` from `0.1.0` (records carry `schema` 1).

## Checklist (IMPLEMENTATION_GUIDE section 5)

- [x] Row in PLUGIN_CATALOG; `home.task.due` and `home.task.done` are in the event catalogue.
- [x] Manifest validates; permissions are `store`, `tasks`, `bus`.
- [x] `render`, `action`, `summary` and `report` implemented; `intake` claims house text and answers with a confirm card (DECISIONS 399).
- [x] Every `put`, `publish` and task carries a data class (`personal`); there is no `decide` call.
- [x] Works with `decide` unavailable (it never calls it).
- [x] Kid and Senior: setup is hidden on purpose, lists stay.
- [x] Scenarios: first use, a normal action, a scheduled event, the summary, two households. (`migrate` once a second version exists.)
- [x] No sensitive values in events, logs or summaries.
- [x] `scope` is `household`, and a scenario has two households.
- [x] No sensitive tasks; no slow work; no research.
- [x] Intervals are in a data pack with a source header; the reviewer is pending (see above).
