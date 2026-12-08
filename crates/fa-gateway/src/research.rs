//! `decide.research`: step 4 with web search, cached for a week.
//!
//! WP-4.8 fills this module (the search prompt, the cache table in its own
//! migration, the research sub-cap and daily limit through [`crate::budget`];
//! [`Ladder::cloud_chat`] with `web_search: true` is the call to build on).
//! WP-4.1 ships the seam: the worker calls [`run`] for a research job, and
//! the stub answers [`NoAnswer::Unavailable`], so the plugin gets
//! `ok: false, reason: unavailable`.

use fa_store::{DecideJob, JobResult};

use crate::ladder::{Ladder, NoAnswer};

/// Runs one research job. The question is `job.prompt`; the class to treat
/// it as is `job.data_class` (never sensitive: the host refuses that before
/// a job exists). Returns the text with its sources.
#[allow(clippy::unused_async)]
pub async fn run(_ladder: &Ladder, _job: &DecideJob) -> Result<JobResult, NoAnswer> {
    Err(NoAnswer::Unavailable)
}
