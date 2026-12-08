//! Shared helpers: the summary file machinery and the child guard.

use fa_plugin_sdk::prelude::*;
use fa_plugin_sdk::summary_files::SummaryFiles;

use crate::people;

/// The financial summary file flows, with the people remembered so far.
pub fn sf() -> Result<SummaryFiles> {
    Ok(SummaryFiles::financial(people::for_summary_files()?))
}

/// Refuses a child, and Kid mode. A child never has a money plugin
/// (DECISIONS 148); the core already keeps it off, and this is a second
/// check in case a call arrives anyway.
pub fn guard(cx: &Ctx) -> Result<()> {
    if cx.role == "child" || cx.mode == "kid" {
        return Err(Error::Denied(
            "this plugin is not available to children".to_owned(),
        ));
    }
    Ok(())
}
