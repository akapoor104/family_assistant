//! `decide.research`: step 4 with web search, cached for a week.
//!
//! One question goes to the cloud LLM with the web search tool. Everything
//! that guards a hosted call is in [`Ladder::cloud_chat`] and is not
//! repeated here: the privacy guard (public as is, personal redacted and
//! restored, sensitive refused), the cache (7 days, keyed on the redacted
//! question, so a hit costs nothing and makes no call), the budget (research
//! share and per-plugin daily limit) and the ledger. This module adds the
//! prompt, the provider check and the tidy-up of the sources.
//!
//! Only a provider that says it supports web search is used (today the
//! Anthropic adapter); with any other cloud model, or none, the job is
//! `unavailable`. The Anthropic adapter's `max_uses` (5) and its
//! `pause_turn` continuation (3 times) apply to every call.

use fa_store::{DecideJob, JobResult, JobSource};

use crate::budget::CallKind;
use crate::ladder::{Ladder, NoAnswer, Skipped, tokens_for};
use crate::options::DecideOptions;
use crate::provider::{ChatRequest, ProviderError};

/// Most sources a result carries (the plugin-facing schema allows 50).
pub const MAX_SOURCES: usize = 50;
/// The least output a research call may use: the model also writes text
/// around its searches, and a small `max_words` must not cut the answer off.
const MIN_TOKENS: u32 = 1024;

const RESEARCH_SYSTEM: &str = "You answer a family's question using web search. Reply with a \
    concise, factual answer in plain text. Base it on what the pages you found say, name the \
    source of each fact in the text, and do not invent facts, dates, prices or figures. If the \
    sources disagree or do not answer the question, say so.";

fn system_for(max_words: Option<u32>) -> String {
    match max_words {
        Some(n) => format!("{RESEARCH_SYSTEM} Use at most {n} words."),
        None => RESEARCH_SYSTEM.to_owned(),
    }
}

/// Runs one research job. The question is `job.prompt`; the class to treat
/// it as is `job.data_class` (never sensitive: the host refuses that before
/// a job exists, and the guard catches sensitive text that was labelled
/// otherwise). Returns the text with its sources, placeholders restored.
pub async fn run(ladder: &Ladder, job: &DecideJob) -> Result<JobResult, NoAnswer> {
    if !ladder.cloud_can_search() {
        tracing::debug!("research skipped: no cloud model with web search");
        return Err(NoAnswer::Unavailable);
    }
    let options: DecideOptions = serde_json::from_value(job.opts.clone()).unwrap_or_default();
    let request = ChatRequest {
        system: Some(system_for(options.max_words)),
        user: job.prompt.clone(),
        max_tokens: tokens_for(options.max_words).max(MIN_TOKENS),
        web_search: true,
    };
    match ladder
        .cloud_chat(&job.plugin, CallKind::Research, &request, job.data_class)
        .await
    {
        Ok(answer) => {
            let mut sources: Vec<JobSource> = Vec::new();
            for s in answer.sources {
                // Only https pages, one entry per address, in first-seen order.
                if s.url.starts_with("https://") && !sources.iter().any(|t| t.url == s.url) {
                    sources.push(JobSource {
                        title: s.title,
                        url: s.url,
                    });
                }
            }
            sources.truncate(MAX_SOURCES);
            Ok(JobResult {
                text: answer.text,
                sources,
            })
        }
        Err(Skipped::Failed(ProviderError::Unsupported)) => Err(NoAnswer::Unavailable),
        Err(Skipped::Failed(_)) => Err(NoAnswer::Failed),
        Err(skipped) => {
            // Names the reason only, never the question.
            tracing::debug!(?skipped, "research skipped");
            Err(NoAnswer::Unavailable)
        }
    }
}
