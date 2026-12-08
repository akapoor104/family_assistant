# Event planner

Birthdays and trips as plans with a date, a budget and a checklist. A
checklist item with a date becomes a task, so it reaches Home and calendar
sync. The plugin publishes `event.birthday.upcoming` and `event.trip.planned`
and can ask for public ideas or an itinerary. Built like
[`home-maintenance`](../home-maintenance/README.md); decisions 500 to 514 in
`docs/DECISIONS.md`.

| | |
|---|---|
| Archetype | Planner |
| For | everyone (a child through a guardian) |
| Scope | `both`: a member's own plan, or a household plan, by whose page it is made on |
| Data class | personal (nothing sensitive is stored or sent) |
| Services | `store`, `tasks`, `bus`, `decide` (research only), `log` |
| Publishes | `event.birthday.upcoming`, `event.trip.planned` |
| Subscribes | `schedule.event-planner.daily` (07:00), `decide.result` |
| Views | `home`, `plan` |
| Summary fields | `status`, `upcoming_count`, `next_label` |

## Events

```
event.birthday.upcoming  { person: "p_1", date, days_ahead, plan, age_turning? }
event.trip.planned       { plan, destination, start, end?, travel_mode }
```

`person` is the plan's own reference, never a name. A member plan's
birthday event reaches that member's `shopper`; a household plan's reaches no
member-scope subscriber (DECISIONS 463, 510).

## Layout

`lib.rs` routes; `model.rs` records and tasks; `views.rs` screens;
`actions.rs` validated writes; `ideas.rs` the research question and result;
`daily.rs` the schedule, `decide.result` and the birthday payload;
`intake.rs`; `summary.rs`; `dates.rs`. Scenarios are in `tests/`.

## Without AI

`decide.research` may answer `unavailable` (no cloud search, privacy guard,
budget). The plan then says so, and its starter checklist is still there.

## Commands

```
cargo build -p fa-plugin-event-planner --target wasm32-wasip2 --release
cargo run -p fa-cli -- plugin validate plugins/event-planner
cargo run -p fa-cli -- plugin test plugins/event-planner
```
