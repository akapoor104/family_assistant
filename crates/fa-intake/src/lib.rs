//! Shared text and voice intake router (ARCHITECTURE 5.4, WP-4.5).
//!
//! This crate decides which plugin gets a piece of text and what the
//! member is shown. It holds no state and never stores or logs the text.
//! The server supplies the two things it cannot know: which plugins are
//! enabled for the member ([`Candidate`]), and how to ask the gateway
//! ([`Classifier`]) and the plugin ([`Claimer`]).
//!
//! Routing order:
//!
//! 1. Score every candidate from its manifest intents ([`score`]).
//! 2. One clear winner: ask that plugin. Otherwise ask the gateway to pick
//!    one of the candidates or `none` ([`NONE`]).
//! 3. If the gateway has no answer, use the scores; with no score at all
//!    the member is offered a plain task.
//! 4. A plugin that answers `{"claim": false}` passes the text to the next
//!    candidate in score order; when none claims it, the plain task offer.

use std::collections::BTreeSet;
use std::future::Future;

use fa_contract::Intent;
use fa_core::{DataClass, PluginId};
use serde_json::Value;

/// The classify option that means "no plugin".
pub const NONE: &str = "none";

/// Points for each keyword found in the text.
const KEYWORD_POINTS: u32 = 3;
/// Most follow-up answers one intake takes (ARCHITECTURE 5.4).
pub const MAX_ROUNDS: u8 = 2;
/// Longest text routed, in characters.
pub const MAX_TEXT_CHARS: usize = 500;
/// Longest task title, in characters (`task-input.schema.json`).
const MAX_TITLE_CHARS: usize = 200;
/// The public title of a sensitive plain task (DECISIONS 157).
pub const GENERIC_TITLE: &str = "Private reminder";

const STOPWORDS: &[&str] = &[
    "the", "and", "for", "our", "my", "to", "a", "an", "of", "in", "on", "at", "is", "it", "we",
    "was", "are", "with", "this", "that", "has", "have", "need", "get", "got",
];

/// A plugin that is on for the member and may be asked.
#[derive(Debug, Clone)]
pub struct Candidate {
    /// The plugin.
    pub id: PluginId,
    /// Its name and description, shown to the classifier (no member data).
    pub describe: String,
    /// Its manifest intents.
    pub intents: Vec<Intent>,
}

/// Lowercased alphanumeric words of `text`.
fn words(text: &str) -> Vec<String> {
    text.split(|c: char| !c.is_alphanumeric())
        .filter(|w| !w.is_empty())
        .map(str::to_lowercase)
        .collect()
}

/// Whether the words of `keyword` appear in order, whole words, in `text_words`.
fn has_phrase(text_words: &[String], keyword: &str) -> bool {
    let k = words(keyword);
    !k.is_empty() && text_words.windows(k.len()).any(|w| w == k.as_slice())
}

/// How well `text` fits `intents`: [`KEYWORD_POINTS`] for each keyword that
/// appears as whole words (case does not matter), plus the largest number
/// of meaningful words the text shares with one example.
#[must_use]
pub fn score(text: &str, intents: &[Intent]) -> u32 {
    let text_words = words(text);
    let have: BTreeSet<&str> = text_words
        .iter()
        .map(String::as_str)
        .filter(|w| w.chars().count() >= 3 && !STOPWORDS.contains(w))
        .collect();
    let mut total = 0;
    for intent in intents {
        let hits = intent
            .keywords
            .iter()
            .filter(|k| has_phrase(&text_words, k))
            .count();
        total += KEYWORD_POINTS * u32::try_from(hits).unwrap_or(0);
        let overlap = intent
            .examples
            .iter()
            .map(|e| {
                words(e)
                    .iter()
                    .filter(|w| have.contains(w.as_str()))
                    .collect::<BTreeSet<_>>()
                    .len()
            })
            .max()
            .unwrap_or(0);
        total += u32::try_from(overlap).unwrap_or(0);
    }
    total
}

/// The candidates that scored, best first (ties keep the given order), and
/// whether the best one is a clear winner (more than twice the runner-up).
#[must_use]
pub fn rank(text: &str, candidates: &[Candidate]) -> (Vec<PluginId>, bool) {
    let mut scored: Vec<(u32, &Candidate)> = candidates
        .iter()
        .map(|c| (score(text, &c.intents), c))
        .filter(|(s, _)| *s > 0)
        .collect();
    scored.sort_by_key(|a| std::cmp::Reverse(a.0));
    let clear = match scored.as_slice() {
        [] => false,
        [_] => true,
        [first, second, ..] => first.0 > second.0 * 2,
    };
    (
        scored.into_iter().map(|(_, c)| c.id.clone()).collect(),
        clear,
    )
}

/// The gateway's `classify`, as the router needs it.
pub trait Classifier: Sync {
    /// One of `options`, or `None` when no model can answer (unavailable or
    /// failed). `text` is the member's text; the implementation passes the
    /// data class so the gateway keeps sensitive text local.
    fn classify(
        &self,
        question: &str,
        options: &[String],
        text: &str,
    ) -> impl Future<Output = Option<String>> + Send;
}

/// What a plugin's `intake` answered.
#[derive(Debug, Clone, PartialEq)]
pub enum Reply {
    /// A `confirm` card.
    Card(Value),
    /// One follow-up question.
    Ask {
        /// The question.
        ask: String,
        /// Suggested answers.
        options: Vec<String>,
    },
    /// The plugin does not claim the text.
    NoClaim,
}

impl Reply {
    /// Reads a schema-checked `intake` result.
    #[must_use]
    pub fn parse(value: Value) -> Self {
        if value.get("claim") == Some(&Value::Bool(false)) {
            return Self::NoClaim;
        }
        if let Some(ask) = value.get("ask").and_then(Value::as_str) {
            let options = value
                .get("options")
                .and_then(Value::as_array)
                .map(|a| {
                    a.iter()
                        .filter_map(|o| o.as_str().map(str::to_owned))
                        .collect()
                })
                .unwrap_or_default();
            return Self::Ask {
                ask: ask.to_owned(),
                options,
            };
        }
        Self::Card(value)
    }
}

/// Calls a plugin's `intake`.
pub trait Claimer: Sync {
    /// `None` when the call failed (the plugin is skipped, never retried).
    fn intake(&self, plugin: &PluginId, text: &str) -> impl Future<Output = Option<Reply>> + Send;
}

/// What the member is shown.
#[derive(Debug, Clone, PartialEq)]
pub enum Outcome {
    /// A plugin proposes something to save.
    Card {
        /// The plugin.
        plugin: PluginId,
        /// Its `confirm` card.
        card: Value,
    },
    /// A plugin needs one more answer.
    Ask {
        /// The plugin.
        plugin: PluginId,
        /// The question.
        ask: String,
        /// Suggested answers.
        options: Vec<String>,
    },
    /// Nobody claimed it: offer a plain task.
    Task(TaskOffer),
}

/// A plain task, made only if the member confirms.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TaskOffer {
    /// The title (the member's own words, trimmed).
    pub title: String,
    /// The class of the text.
    pub data_class: DataClass,
    /// The only title that leaves the server, for sensitive text.
    pub public_title: Option<String>,
}

/// The plain task offer for `text`.
#[must_use]
pub fn task_offer(text: &str, class: DataClass) -> TaskOffer {
    let title: String = text
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .chars()
        .take(MAX_TITLE_CHARS)
        .collect();
    TaskOffer {
        title,
        data_class: class,
        public_title: class.is_sensitive().then(|| GENERIC_TITLE.to_owned()),
    }
}

/// The text sent to the plugin after a follow-up answer: the original text,
/// a newline, then the answer (DECISIONS 390).
#[must_use]
pub fn with_answer(original: &str, answer: &str) -> String {
    format!("{}\n{}", original.trim(), answer.trim())
}

fn classify_question(candidates: &[&Candidate]) -> String {
    let mut q = String::from(
        "Which one of these helpers should handle the family member's note? \
         Answer with exactly one option, or \"none\" if no helper fits.\n",
    );
    for c in candidates {
        q.push_str(&format!("- {}: {}\n", c.id.as_str(), c.describe));
    }
    q
}

/// Routes `text` (first round): which plugin, then what it says.
pub async fn route(
    text: &str,
    class: DataClass,
    candidates: &[Candidate],
    classifier: &impl Classifier,
    claimer: &impl Claimer,
) -> Outcome {
    if candidates.is_empty() {
        return Outcome::Task(task_offer(text, class));
    }
    let (ranked, clear) = rank(text, candidates);
    let mut order: Vec<PluginId> = Vec::new();
    if clear {
        order = ranked;
    } else {
        let pool: Vec<&Candidate> = if ranked.is_empty() {
            candidates.iter().collect()
        } else {
            candidates
                .iter()
                .filter(|c| ranked.contains(&c.id))
                .collect()
        };
        let mut options: Vec<String> = pool.iter().map(|c| c.id.as_str().to_owned()).collect();
        options.push(NONE.to_owned());
        match classifier
            .classify(&classify_question(&pool), &options, text)
            .await
        {
            Some(choice) if choice == NONE => return Outcome::Task(task_offer(text, class)),
            Some(choice) => {
                if let Some(c) = pool.iter().find(|c| c.id.as_str() == choice) {
                    order.push(c.id.clone());
                }
                let rest: Vec<PluginId> = ranked
                    .into_iter()
                    .filter(|id| !order.contains(id))
                    .collect();
                order.extend(rest);
            }
            // No model: the best intent score, if any.
            None => order = ranked,
        }
    }
    for plugin in order {
        match claimer.intake(&plugin, text).await {
            Some(Reply::Card(card)) => return Outcome::Card { plugin, card },
            Some(Reply::Ask { ask, options }) => {
                return Outcome::Ask {
                    plugin,
                    ask,
                    options,
                };
            }
            Some(Reply::NoClaim) | None => {}
        }
    }
    Outcome::Task(task_offer(text, class))
}

/// Routes the answer to a follow-up question straight back to the plugin
/// that asked. A plugin that asks again or does not claim ends in the plain
/// task offer for the original text: the question limit is [`MAX_ROUNDS`].
pub async fn follow_up(
    original: &str,
    answer: &str,
    class: DataClass,
    plugin: &PluginId,
    claimer: &impl Claimer,
) -> Outcome {
    match claimer.intake(plugin, &with_answer(original, answer)).await {
        Some(Reply::Card(card)) => Outcome::Card {
            plugin: plugin.clone(),
            card,
        },
        _ => Outcome::Task(task_offer(original, class)),
    }
}

#[cfg(test)]
mod tests;
mod when;

pub use when::due_from_text;
