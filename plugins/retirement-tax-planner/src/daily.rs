//! The daily schedule, run for each household that has the plugin on.
//!
//! It makes the dated tax tasks from the pack and, each January, the task
//! asking an administrator to review the pack. It publishes nothing and
//! reads no figure from the financial summary. Tasks go to the first adult
//! in the plan: the household's adults once `members` is granted
//! ([`people::seed`]), otherwise the first adult who opened the plugin.

use fa_plugin_sdk::prelude::*;

use crate::{checklist, pack::Pack, people};

/// The topic the core fires once a day (manifest `[[schedules]]`).
pub const DAILY: &str = "schedule.retirement-tax-planner.daily";

pub fn handle(cx: &Ctx, event: &Event) -> Result<()> {
    match event.topic.as_str() {
        DAILY => daily(cx),
        // Subscribed to nothing else; ignore anything unexpected.
        _ => Ok(()),
    }
}

fn daily(cx: &Ctx) -> Result<()> {
    people::seed()?;
    let Some(assignee) = people::assignee()? else {
        return Ok(());
    };
    // A pack that cannot be read still leaves the January review task.
    let pack = match Pack::load() {
        Ok(p) => Some(p),
        Err(e) => {
            log::warn(&format!("{e}"));
            None
        }
    };
    checklist::sync(cx.today(), &assignee, pack.as_ref())?;
    Ok(())
}
