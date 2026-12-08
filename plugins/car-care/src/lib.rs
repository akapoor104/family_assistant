//! Car care: vehicles with their odometer and dates, and the services each
//! one needs by time, by distance or from a date (battery, registration).
//!
//! It follows the reference plugin (`plugins/home-maintenance`) file for
//! file. How the files divide the work:
//!
//! | File | Job |
//! |---|---|
//! | `lib.rs` | The `Plugin` implementation: routes each export |
//! | `model.rs` | Records, the task service, the shared "mark done" step |
//! | `due.rs` | Due dates: by time, by distance (an average rate), by date |
//! | `views.rs` | `render`: screens built from records |
//! | `actions.rs` | `action`: input checks, then writes |
//! | `daily.rs` | `handle_event`: the daily schedule |
//! | `summary.rs` | `summary` and `report` |
//! | `pack.rs`, `dates.rs` | The data pack and calendar arithmetic |
//!
//! No AI is used, so nothing here depends on `decide`; it works the same
//! when the decision ladder is unavailable (CLAUDE.md rule 7).

use fa_plugin_sdk::prelude::*;

mod actions;
mod daily;
mod dates;
mod due;
mod model;
mod pack;
mod summary;
mod views;

struct CarCare;

impl Plugin for CarCare {
    const NAME: &'static str = "Car care";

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

    // `intake` keeps the SDK default (does not claim): the manifest's
    // `[[intents]]` are for routing only. `migrate` keeps the no-op default
    // until a second version changes how records are stored.
}

fa_plugin_sdk::plugin!(CarCare);
