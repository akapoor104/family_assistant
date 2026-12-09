//! Shopper: gift and bargain modes, and a child's wish list.
//!
//! A need ("a gift for a 10-year-old who likes robotics, under 50") becomes
//! a shortlist with reasons. Gift mode reacts to `event.birthday.upcoming`;
//! bargain mode keeps the prices the member saw next to a target. Research
//! answers arrive later, with sources. A chosen item is announced as
//! `purchase.planned` and a bought one as `purchase.made`.
//!
//! | File | Job |
//! |---|---|
//! | `lib.rs` | The `Plugin` implementation: routes each export |
//! | `model.rs` | Records, ids, tasks, shared formatting |
//! | `outbound.rs` | The only place a question for `decide` is built: no names |
//! | `research.rs` | Asking for research, receiving `decide.result` |
//! | `views.rs` | `render` |
//! | `actions.rs` | `action`: input checks, then writes and events |
//! | `events.rs` | `handle_event`: birthdays and research answers |
//! | `intake.rs` | `intake`: text as a confirm card |
//! | `summary.rs` | `summary` and `report` |
//! | `dates.rs` | Calendar arithmetic (a plugin has no clock) |
//!
//! Every part works when `decide` is `unavailable` (CLAUDE.md rule 7): the
//! member adds ideas and prices by hand.

use fa_plugin_sdk::prelude::*;

mod actions;
mod dates;
mod events;
mod intake;
mod model;
mod outbound;
mod research;
mod summary;
mod views;

struct Shopper;

impl Plugin for Shopper {
    const NAME: &'static str = "Shopper";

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

fa_plugin_sdk::plugin!(Shopper);
