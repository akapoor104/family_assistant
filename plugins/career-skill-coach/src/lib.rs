//! Career and skill coach: an adult path and a child path.
//!
//! An interview (a few questions, resumable) becomes a skill plan: a target,
//! a few milestones and small weekly practice tasks. The plugin counts
//! weeks of practice in a row by reading the host's tasks, reaches
//! milestones and says so as `goal.milestone.reached`. A child's practice
//! can wait for a guardian to confirm it.
//!
//! | File | Job |
//! |---|---|
//! | `lib.rs` | The `Plugin` implementation: routes each export |
//! | `skills.rs` | The built-in starter plans, one per skill |
//! | `model.rs` | Records, ids, tasks, milestones, shared formatting |
//! | `streak.rs` | Counting weeks in a row from `tasks.list` |
//! | `outbound.rs` | The only place a question for `decide` is built |
//! | `research.rs` | Asking for research and encouragement, `decide.result` |
//! | `views.rs` | `render` |
//! | `actions.rs` | `action`: input checks, then writes and events |
//! | `events.rs` | `handle_event`: the daily check and research answers |
//! | `intake.rs` | `intake`: "practised piano 20 minutes" as a confirm card |
//! | `summary.rs` | `summary` and `report` |
//! | `dates.rs` | Calendar arithmetic (a plugin has no clock) |
//!
//! Every part works when `decide` is `unavailable` (CLAUDE.md rule 7): the
//! starter plans are built in, and encouragement has a built-in line.
//! Career output is informational, and every screen says so.

use fa_plugin_sdk::prelude::*;

mod actions;
mod dates;
mod events;
mod intake;
mod model;
mod outbound;
mod research;
mod skills;
mod streak;
mod summary;
mod views;

struct CareerSkillCoach;

impl Plugin for CareerSkillCoach {
    const NAME: &'static str = "Career and Skills";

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

fa_plugin_sdk::plugin!(CareerSkillCoach);
