//! Health coach: habits, check-ins and encouragement.
//!
//! The member picks a few habits (walking, sleep, water, strength, or their
//! own; a child gets active play, water and bedtime), checks them off with a
//! tap or by typing "walked 20 minutes", and sees streaks and the week's
//! progress. A health interview builds the health summary file, which only
//! suggests habits. Everything is `sensitive` and stays on the server.
//!
//! | File | Job |
//! |---|---|
//! | `lib.rs` | The `Plugin` implementation: routes each export |
//! | `model.rs` | Records, ids, the check-in task, shared formatting |
//! | `stats.rs` | Streaks and weekly progress (pure) |
//! | `coach.rs` | Habit ideas from the health file, built-in encouragement, the request for wording (all rules, no AI) |
//! | `who.rs` | Kid, Senior and adult presentation |
//! | `views.rs` | `render` |
//! | `actions.rs` | `action`: input checks, then writes and events |
//! | `events.rs` | `handle_event`, and the only builders of event payloads |
//! | `daily.rs` | The daily schedule: task, missed check-in |
//! | `wording.rs` | Optional local-model wording, arriving as `decide.result` |
//! | `intake.rs` | `intake`: text as a confirm card |
//! | `summary.rs` | `summary` and `report`: status words and counts |
//! | `dates.rs` | Calendar arithmetic (a plugin has no clock) |
//!
//! Every part works when `decide` is `unavailable` (CLAUDE.md rule 7). Not
//! medical advice: every screen says so.

use fa_plugin_sdk::prelude::*;
use fa_plugin_sdk::summary_files::SummaryFiles;

mod actions;
mod coach;
mod daily;
mod dates;
mod events;
mod intake;
mod model;
#[cfg(test)]
mod privacy;
mod stats;
mod summary;
mod views;
mod who;
mod wording;

/// The member's health summary file (DECISIONS 460).
fn sf() -> SummaryFiles {
    SummaryFiles::health()
}

struct HealthCoach;

impl Plugin for HealthCoach {
    const NAME: &'static str = "Health Coach";

    fn render(cx: &Ctx, view: &str, params: &Value) -> Result<Value> {
        views::render(cx, view, params)
    }

    fn action(cx: &Ctx, name: &str, payload: &Value) -> Result<Value> {
        actions::run(cx, name, payload)
    }

    fn handle_event(cx: &Ctx, event: &Event) -> Result<()> {
        events::handle(cx, event)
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

fa_plugin_sdk::plugin!(HealthCoach);
