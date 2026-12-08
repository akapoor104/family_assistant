//! Event planner: birthdays and trips as plans.
//!
//! A plan has a date, people, a budget and a checklist. Checklist items with
//! a date become tasks (so they reach Home and the calendar). The plugin
//! publishes `event.birthday.upcoming` once per birthday inside its lead time
//! and `event.trip.planned` when a trip is saved or changed, and can ask for
//! public ideas through `decide.research` (no names, ever).
//!
//! | File | Job |
//! |---|---|
//! | `lib.rs` | The `Plugin` implementation: routes each export |
//! | `model.rs` | Records, the starter checklists, the task service |
//! | `views.rs` | `render`: screens built from records |
//! | `actions.rs` | `action`: input checks, then writes |
//! | `ideas.rs` | The research question, its pending marker and its result |
//! | `daily.rs` | `handle_event`: the daily schedule and `decide.result` |
//! | `intake.rs` | `intake`: text from the intake box, as a confirm card |
//! | `summary.rs` | `summary` and `report` |
//! | `dates.rs` | Calendar arithmetic (a plugin has no clock) |
//!
//! It works the same when the decision ladder is unavailable (CLAUDE.md
//! rule 7): the starter checklist is always there.

use fa_plugin_sdk::prelude::*;

mod actions;
mod daily;
mod dates;
mod ideas;
mod intake;
mod model;
mod summary;
mod views;

struct EventPlanner;

impl Plugin for EventPlanner {
    const NAME: &'static str = "Event planner";

    fn render(cx: &Ctx, view: &str, params: &Value) -> Result<Value> {
        views::render(cx, view, params)
    }

    fn action(cx: &Ctx, name: &str, payload: &Value) -> Result<Value> {
        actions::run(cx, name, payload)
    }

    fn handle_event(cx: &Ctx, event: &Event) -> Result<()> {
        daily::handle(cx, event)
    }

    fn summary(cx: &Ctx) -> Result<Value> {
        summary::summary(cx)
    }

    fn report(cx: &Ctx, period: &str) -> Result<Value> {
        summary::report(cx, period)
    }

    fn intake(cx: &Ctx, text: &str) -> Result<Value> {
        intake::intake(cx, text)
    }

    // `migrate` keeps the no-op default until a second version changes how
    // records are stored.
}

fa_plugin_sdk::plugin!(EventPlanner);
