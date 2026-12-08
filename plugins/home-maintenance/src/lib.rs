//! Home maintenance: the reference plugin.
//!
//! A household keeps a list of things in the house (a furnace, a dryer,
//! the drains). Each has jobs that repeat on an interval or once a season.
//! The plugin shows what is due, records what was done, turns each job into
//! a task on Home and publishes `home.task.due` and `home.task.done`.
//!
//! How the files divide the work (copy this layout for a new plugin):
//!
//! | File | Job |
//! |---|---|
//! | `lib.rs` | The `Plugin` implementation: routes each export |
//! | `model.rs` | Records, the task service, the shared "mark done" step |
//! | `views.rs` | `render`: screens built from records |
//! | `actions.rs` | `action`: input checks, then writes |
//! | `daily.rs` | `handle_event`: the daily schedule |
//! | `intake.rs` | `intake`: text from the intake box, as a confirm card |
//! | `summary.rs` | `summary` and `report` |
//! | `pack.rs`, `dates.rs` | The data pack and calendar arithmetic |
//!
//! No AI is used, so nothing here depends on `decide`; it works the same
//! when the decision ladder is unavailable (CLAUDE.md rule 7).

use fa_plugin_sdk::prelude::*;

mod actions;
mod daily;
mod dates;
mod intake;
mod model;
mod pack;
mod summary;
mod views;

struct HomeMaintenance;

impl Plugin for HomeMaintenance {
    const NAME: &'static str = "Home maintenance";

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

fa_plugin_sdk::plugin!(HomeMaintenance);
