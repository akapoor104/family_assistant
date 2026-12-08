//! Retirement and tax planner.
//!
//! Reads the household's financial summary file (built by interview or
//! imported; `fa_plugin_sdk::summary_files`) and works out, locally:
//!
//! - a retirement projection under three return scenarios
//!   ([`projection`]);
//! - contribution room for the data pack's tax year ([`room`]);
//! - a withdrawal order as a general rule ([`order`]);
//! - a federal tax estimate against withholding ([`tax`]);
//! - a dated checklist of tax tasks ([`checklist`], [`daily`]).
//!
//! Yearly figures come only from the tax data pack ([`pack`]), which ships
//! unreviewed; the tax estimate and contribution room are refused until a
//! person reviews it. Everything stored is `sensitive`; no amount reaches an
//! event, a log line, a task title, a summary or an error.
//!
//! No AI is used, so nothing here depends on `decide` (CLAUDE.md rule 7).
//!
//! | File | Job |
//! |---|---|
//! | `lib.rs` | The `Plugin` implementation |
//! | `views.rs`, `actions.rs`, `daily.rs`, `summary.rs` | The exports |
//! | `projection.rs`, `room.rs`, `order.rs`, `tax.rs` | The arithmetic |
//! | `pack.rs`, `checklist.rs` | The data pack and the dated tasks |
//! | `people.rs`, `model.rs`, `fmt.rs`, `dates.rs` | Helpers |

use fa_plugin_sdk::prelude::*;

mod actions;
mod checklist;
mod daily;
mod dates;
mod fmt;
mod model;
mod order;
mod pack;
mod people;
mod projection;
mod room;
mod summary;
mod tax;
mod views;

struct RetirementTaxPlanner;

impl Plugin for RetirementTaxPlanner {
    const NAME: &'static str = "Retirement and tax planner";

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

    // `intake` keeps the default (does not claim): a sentence about money is
    // never routed here without a person opening the screens, and nothing
    // sensitive may be saved from the intake box.
    // `migrate` keeps the no-op default until a second version changes how
    // records are stored.
}

fa_plugin_sdk::plugin!(RetirementTaxPlanner);
