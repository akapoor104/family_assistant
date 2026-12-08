//! The decision ladder (ARCHITECTURE section 7): which step answers which
//! kind of request.
//!
//! - `classify`: step 2 (the local model, told to answer with exactly one
//!   option; anything else is a failure), then step 3 (Jev) when the privacy
//!   guard and the budget allow, else no answer. Step 1 (rules) is the
//!   plugin's own code or `decide.rules`.
//! - `generate`, standard quality: step 2 only. High quality: step 4 (a cloud
//!   LLM) when the guard and the budget allow, else step 2.
//! - `research`: [`crate::research`] (WP-4.8).
//!
//! Every hosted call goes through [`Guard`] and [`Budget`]. A step that is not
//! configured, refused or failing hands over to the next; with none left the
//! answer is "no answer", `unavailable` (nothing was tried) or `failed`
//! (something was tried and broke).

use std::sync::{Arc, Mutex};

use fa_core::{DataClass, PluginId, Timestamp};

use crate::Clock;
use crate::budget::{Budget, CacheKey, Cached, CallKind, Estimate, Permit, Step};
use crate::privacy::Guard;
use crate::provider::{ChatRequest, ChatResponse, ChoiceRequest, Provider, ProviderError, Source};

/// Longest answer the ladder asks for when the plugin gives no `max_words`.
const DEFAULT_MAX_TOKENS: u32 = 1024;
/// Most tokens any answer may use.
const MAX_TOKENS: u32 = 4096;
/// A choice is one option: a short answer is enough.
const CHOICE_TOKENS: u32 = 64;

const GENERATE_SYSTEM: &str = "You help a family with everyday tasks. Answer in plain, friendly \
    text. Do not invent facts, dates, prices or figures; if you do not know, say so.";

/// Joins a classify question and its state into one string for the guard.
const SEP: char = '\u{1e}';

const CLASSIFY_SYSTEM: &str = "You choose exactly one option. Reply with that option exactly as \
    written and nothing else: no quotes, no explanation.";

/// Why the ladder has no answer.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NoAnswer {
    /// No step could be tried (not configured, refused by privacy or budget).
    Unavailable,
    /// A step was tried and broke (error, bad answer, timeout).
    Failed,
}

impl NoAnswer {
    /// The `reason` a `decide.result` carries.
    #[must_use]
    pub fn reason(self) -> &'static str {
        match self {
            Self::Unavailable => "unavailable",
            Self::Failed => "failed",
        }
    }
}

/// The configured providers; a missing one switches its step off.
#[derive(Clone, Default)]
pub struct Providers {
    /// Step 2: the local model.
    pub local: Option<Arc<dyn Provider>>,
    /// Step 3: Jev.
    pub jev: Option<Arc<dyn Provider>>,
    /// Step 4: the cloud LLM.
    pub cloud: Option<Arc<dyn Provider>>,
}

/// How a `generate` call is tuned (`decide-options.schema.json`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct GenerateOptions {
    /// `quality: high`.
    pub high_quality: bool,
    /// `max_words`.
    pub max_words: Option<u32>,
}

/// A generated text.
#[derive(Debug, Clone)]
pub struct Generated {
    /// The text, placeholders restored.
    pub text: String,
    /// Cited sources.
    pub sources: Vec<Source>,
    /// The class the text is to be kept as: the stricter of the plugin's
    /// label and the guard's.
    pub class: DataClass,
}

/// Why a hosted call was not made or did not return.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Skipped {
    /// The step is not configured.
    NotConfigured,
    /// The privacy guard does not let this text go.
    Privacy,
    /// The budget refused.
    Budget(&'static str),
    /// The provider failed.
    Failed(ProviderError),
}

/// What the last call to a step did.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LastCall {
    /// It returned an answer.
    pub ok: bool,
    /// When.
    pub at: Timestamp,
}

/// One step on the System screen.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StepStatus {
    /// Settings name it.
    pub configured: bool,
    /// Provider name (`local`, `jev`, `anthropic`, ...).
    pub provider: Option<&'static str>,
    /// Model name.
    pub model: Option<String>,
    /// The latest call's outcome, if there has been one since start.
    pub last_call: Option<LastCall>,
}

/// The three paid or local steps.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Status {
    /// Step 2.
    pub local: StepStatus,
    /// Step 3.
    pub jev: StepStatus,
    /// Step 4.
    pub cloud: StepStatus,
}

#[derive(Default)]
struct LastCalls {
    local: Option<LastCall>,
    jev: Option<LastCall>,
    cloud: Option<LastCall>,
}

/// The ladder. Cheap to clone.
#[derive(Clone)]
pub struct Ladder {
    providers: Providers,
    guard: Guard,
    budget: Budget,
    clock: Clock,
    last: Arc<Mutex<LastCalls>>,
}

impl Ladder {
    /// A ladder over `providers`.
    #[must_use]
    pub fn new(providers: Providers, guard: Guard, budget: Budget, clock: Clock) -> Self {
        Self {
            providers,
            guard,
            budget,
            clock,
            last: Arc::default(),
        }
    }

    /// The privacy guard (WP-4.2 fills it).
    #[must_use]
    pub fn guard(&self) -> &Guard {
        &self.guard
    }

    /// The budget (WP-4.3 fills it).
    #[must_use]
    pub fn budget(&self) -> &Budget {
        &self.budget
    }

    /// Which steps are configured and how their last call went.
    #[must_use]
    pub fn status(&self) -> Status {
        let last = self.last.lock().unwrap_or_else(|e| e.into_inner());
        let step = |p: &Option<Arc<dyn Provider>>, last: Option<LastCall>| StepStatus {
            configured: p.is_some(),
            provider: p.as_ref().map(|p| p.name()),
            model: p.as_ref().map(|p| p.model().to_owned()),
            last_call: last,
        };
        Status {
            local: step(&self.providers.local, last.local),
            jev: step(&self.providers.jev, last.jev),
            cloud: step(&self.providers.cloud, last.cloud),
        }
    }

    fn note(&self, which: Which, ok: bool) {
        let call = LastCall {
            ok,
            at: (self.clock)(),
        };
        let mut last = self.last.lock().unwrap_or_else(|e| e.into_inner());
        match which {
            Which::Local => last.local = Some(call),
            Which::Jev => last.jev = Some(call),
            Which::Cloud => last.cloud = Some(call),
        }
    }

    /// `decide.classify`: one of `options`.
    pub async fn classify(
        &self,
        plugin: &PluginId,
        question: &str,
        options: &[String],
        state: &str,
        declared: DataClass,
    ) -> Result<String, NoAnswer> {
        let request = ChoiceRequest {
            question: question.to_owned(),
            options: options.to_vec(),
            state: state.to_owned(),
        };
        let mut tried = false;

        // Step 2: the local model, asked to name one option.
        if let Some(local) = &self.providers.local {
            tried = true;
            let chat = ChatRequest {
                system: Some(CLASSIFY_SYSTEM.to_owned()),
                user: choice_prompt(&request),
                max_tokens: CHOICE_TOKENS,
                web_search: false,
            };
            match local.chat(&chat).await {
                Ok(answer) => match match_option(&answer.text, options) {
                    Some(choice) => {
                        self.note(Which::Local, true);
                        return Ok(choice);
                    }
                    None => {
                        self.note(Which::Local, false);
                        tracing::warn!("the local model's answer was not one of the options");
                    }
                },
                Err(e) => {
                    self.note(Which::Local, false);
                    tracing::warn!(error = %e, "local model failed on a classify call");
                }
            }
        }

        // Step 3: Jev, for text the guard lets out and while the budget holds.
        if let Some(jev) = &self.providers.jev {
            // The options are guarded too: they go out as written (the answer
            // must be one of them), so if redaction would change any of them
            // the step is skipped rather than sending them.
            let text = format!("{question}{SEP}{state}{SEP}{}", options.join("\n"));
            let choices = options.join(&SEP.to_string());
            let shape = Shape {
                provider: jev.name(),
                model: jev.model(),
                options: &choices,
                extra_chars: choices.chars().count(),
                max_tokens: CHOICE_TOKENS,
                web_search: false,
            };
            match self
                .hosted_gate(
                    Step::Jev,
                    plugin,
                    CallKind::Classify,
                    &text,
                    declared,
                    &shape,
                )
                .await
            {
                // An identical question was answered within the day.
                Ok(Gated::Hit { cached, .. }) => {
                    if let Some(choice) = options.iter().find(|o| **o == cached.text) {
                        return Ok(choice.clone());
                    }
                }
                Ok(Gated::Go {
                    clean, permit, key, ..
                }) => {
                    // The answer is one of the plugin's own options: nothing to restore.
                    let mut parts = clean.splitn(3, SEP);
                    let (q, s, o) = (
                        parts.next().unwrap_or(""),
                        parts.next().unwrap_or(""),
                        parts.next().unwrap_or(""),
                    );
                    if o != options.join("\n") {
                        tracing::info!("Jev skipped: classify options hold personal values");
                        return Err(if tried {
                            NoAnswer::Failed
                        } else {
                            NoAnswer::Unavailable
                        });
                    }
                    let hosted = ChoiceRequest {
                        question: q.to_owned(),
                        state: s.to_owned(),
                        options: options.to_vec(),
                    };
                    tried = true;
                    match jev.choose(&hosted).await {
                        Ok(answer) => {
                            self.budget
                                .record(
                                    Step::Jev,
                                    plugin,
                                    CallKind::Classify,
                                    jev.model(),
                                    &answer.usage,
                                )
                                .await;
                            drop(permit);
                            self.budget
                                .cache_put(
                                    &key,
                                    CallKind::Classify,
                                    &Cached::new(&answer.choice, &[]),
                                )
                                .await;
                            self.note(Which::Jev, true);
                            return Ok(answer.choice);
                        }
                        Err(e) => {
                            self.note(Which::Jev, false);
                            tracing::warn!(error = %e, "Jev failed on a classify call");
                        }
                    }
                }
                Err(skipped) => log_skip(Step::Jev, &skipped),
            }
        }

        Err(if tried {
            NoAnswer::Failed
        } else {
            NoAnswer::Unavailable
        })
    }

    /// `decide.generate`.
    pub async fn generate(
        &self,
        plugin: &PluginId,
        prompt: &str,
        declared: DataClass,
        opts: GenerateOptions,
    ) -> Result<Generated, NoAnswer> {
        self.guard.refresh().await;
        let class = self.guard.assess(prompt, declared);
        let request = ChatRequest {
            system: Some(system_for(opts.max_words)),
            user: prompt.to_owned(),
            max_tokens: tokens_for(opts.max_words),
            web_search: false,
        };
        let mut tried = false;

        // Step 4, only when the plugin asked for higher quality.
        if opts.high_quality {
            match self
                .cloud_chat(plugin, CallKind::Generate, &request, declared)
                .await
            {
                Ok(answer) => {
                    return Ok(Generated {
                        text: answer.text,
                        sources: answer.sources,
                        class,
                    });
                }
                Err(Skipped::Failed(_)) => tried = true,
                Err(skipped) => log_skip(Step::Cloud, &skipped),
            }
        }

        // Step 2.
        if let Some(local) = &self.providers.local {
            tried = true;
            match local.chat(&request).await {
                Ok(answer) => {
                    self.note(Which::Local, true);
                    return Ok(Generated {
                        text: answer.text,
                        sources: answer.sources,
                        class,
                    });
                }
                Err(e) => {
                    self.note(Which::Local, false);
                    tracing::warn!(error = %e, "local model failed on a generate call");
                }
            }
        }
        Err(if tried {
            NoAnswer::Failed
        } else {
            NoAnswer::Unavailable
        })
    }

    /// A text call to the cloud LLM (step 4), through the privacy guard and
    /// the budget. `declared` is the plugin's label for `request.user`.
    /// The answer has placeholders restored and has been recorded in the
    /// ledger. [`crate::research`] (WP-4.8) uses this with `web_search`.
    pub async fn cloud_chat(
        &self,
        plugin: &PluginId,
        kind: CallKind,
        request: &ChatRequest,
        declared: DataClass,
    ) -> Result<ChatResponse, Skipped> {
        let Some(cloud) = &self.providers.cloud else {
            return Err(Skipped::NotConfigured);
        };
        let options = format!(
            "{}\u{1f}{}\u{1f}{}",
            request.system.as_deref().unwrap_or(""),
            request.max_tokens,
            request.web_search
        );
        let shape = Shape {
            provider: cloud.name(),
            model: cloud.model(),
            options: &options,
            extra_chars: request.system.as_deref().map_or(0, |s| s.chars().count()),
            max_tokens: request.max_tokens,
            web_search: request.web_search,
        };
        let (hosted, restore, permit, key) = match self
            .hosted_gate(Step::Cloud, plugin, kind, &request.user, declared, &shape)
            .await?
        {
            Gated::Hit { cached, restore } => {
                let mut sources = cached.sources();
                for source in &mut sources {
                    source.title = restore.apply(&source.title);
                }
                return Ok(ChatResponse {
                    text: restore.apply(&cached.text),
                    usage: crate::provider::Usage::default(),
                    sources,
                });
            }
            Gated::Go {
                clean,
                restore,
                permit,
                key,
            } => (clean, restore, permit, key),
        };
        let outgoing = ChatRequest {
            user: hosted,
            ..request.clone()
        };
        match cloud.chat(&outgoing).await {
            Ok(mut answer) => {
                self.budget
                    .record(Step::Cloud, plugin, kind, cloud.model(), &answer.usage)
                    .await;
                drop(permit);
                // Cached as the provider said it, placeholders and all.
                self.budget
                    .cache_put(&key, kind, &Cached::new(&answer.text, &answer.sources))
                    .await;
                self.note(Which::Cloud, true);
                answer.text = restore.apply(&answer.text);
                for source in &mut answer.sources {
                    // Titles only; a URL is never rewritten.
                    source.title = restore.apply(&source.title);
                }
                Ok(answer)
            }
            Err(e) => {
                self.note(Which::Cloud, false);
                tracing::warn!(error = %e, "cloud model failed");
                Err(Skipped::Failed(e))
            }
        }
    }

    /// The checks before any hosted call: the guard's class and its answer,
    /// then redaction, then the cache (an identical request is answered
    /// without a call, so it costs nothing), then the budget.
    async fn hosted_gate(
        &self,
        step: Step,
        plugin: &PluginId,
        kind: CallKind,
        text: &str,
        declared: DataClass,
        shape: &Shape<'_>,
    ) -> Result<Gated, Skipped> {
        self.guard.refresh().await;
        let class = self.guard.assess(text, declared);
        if class.is_sensitive() || !self.guard.allows_hosted(class) {
            return Err(Skipped::Privacy);
        }
        // Redact, then check the redacted text again: fail closed.
        let (clean, restore) = self
            .guard
            .redact_checked(text)
            .map_err(|_| Skipped::Privacy)?;
        let key = CacheKey::new(
            step,
            shape.provider,
            shape.model,
            kind,
            &clean,
            shape.options,
        );
        if let Some(cached) = self.budget.cache_get(&key).await {
            return Ok(Gated::Hit { cached, restore });
        }
        let estimate = Estimate::for_chat(
            shape.model,
            clean.chars().count() + shape.extra_chars,
            shape.max_tokens,
            shape.web_search,
        );
        let permit = self
            .budget
            .check(step, plugin, kind, &estimate)
            .await
            .map_err(|r| Skipped::Budget(r.reason))?;
        Ok(Gated::Go {
            clean,
            restore,
            permit,
            key,
        })
    }

    /// Whether the configured cloud model can search the web (research).
    #[must_use]
    pub fn cloud_can_search(&self) -> bool {
        self.providers
            .cloud
            .as_ref()
            .is_some_and(|p| p.supports_web_search())
    }

    /// The models of the hosted steps that are configured.
    #[must_use]
    pub fn hosted_models(&self) -> Vec<(Step, String)> {
        let mut out = Vec::new();
        if let Some(p) = &self.providers.jev {
            out.push((Step::Jev, p.model().to_owned()));
        }
        if let Some(p) = &self.providers.cloud {
            out.push((Step::Cloud, p.model().to_owned()));
        }
        out
    }
}

/// What the gate needs to know about the call it is guarding.
struct Shape<'a> {
    provider: &'a str,
    model: &'a str,
    /// Anything besides the prompt that changes the answer.
    options: &'a str,
    /// Characters sent besides the prompt (system prompt, option list).
    extra_chars: usize,
    max_tokens: u32,
    web_search: bool,
}

/// The gate's answer.
enum Gated {
    /// An identical request was answered before.
    Hit {
        cached: Cached,
        restore: crate::privacy::Restore,
    },
    /// Go ahead; the permit holds the reservation until it is dropped.
    Go {
        clean: String,
        restore: crate::privacy::Restore,
        permit: Permit,
        key: CacheKey,
    },
}

#[derive(Clone, Copy)]
enum Which {
    Local,
    Jev,
    Cloud,
}

fn log_skip(step: Step, skipped: &Skipped) {
    // Only reasons, never text.
    match skipped {
        Skipped::NotConfigured => {}
        Skipped::Privacy => tracing::debug!(?step, "not sent: the privacy guard keeps it home"),
        Skipped::Budget(reason) => tracing::info!(?step, reason, "not sent: budget"),
        Skipped::Failed(_) => {}
    }
}

/// The prompt that makes the local model answer with one option.
fn choice_prompt(request: &ChoiceRequest) -> String {
    let mut out = format!("Question: {}\n\nOptions:\n", request.question);
    for option in &request.options {
        out.push_str("- ");
        out.push_str(option);
        out.push('\n');
    }
    out.push_str("\nState (JSON): ");
    out.push_str(&request.state);
    out.push_str("\n\nReply with exactly one of the options.");
    out
}

/// The option the model named: an exact match, else a case-insensitive one;
/// anything else (extra words, two options, none) is no match.
fn match_option(answer: &str, options: &[String]) -> Option<String> {
    let answer = answer.trim();
    options
        .iter()
        .find(|o| o.as_str() == answer)
        .or_else(|| options.iter().find(|o| o.eq_ignore_ascii_case(answer)))
        .or_else(|| {
            let lower = answer.to_lowercase();
            options.iter().find(|o| o.to_lowercase() == lower)
        })
        .cloned()
}

fn system_for(max_words: Option<u32>) -> String {
    match max_words {
        Some(n) => format!("{GENERATE_SYSTEM} Use at most {n} words."),
        None => GENERATE_SYSTEM.to_owned(),
    }
}

pub(crate) fn tokens_for(max_words: Option<u32>) -> u32 {
    match max_words {
        // A word is about 1.3 tokens in English; leave room for other languages.
        Some(n) => n.saturating_mul(3).saturating_add(32).min(MAX_TOKENS),
        None => DEFAULT_MAX_TOKENS,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn options_match_exactly_or_ignoring_case_only() {
        let options = vec!["Yes".to_owned(), "No".to_owned(), "Maybe so".to_owned()];
        assert_eq!(match_option(" Yes \n", &options).as_deref(), Some("Yes"));
        assert_eq!(match_option("no", &options).as_deref(), Some("No"));
        assert_eq!(
            match_option("MAYBE SO", &options).as_deref(),
            Some("Maybe so")
        );
        assert_eq!(match_option("Yes, probably", &options), None);
        assert_eq!(match_option("Yes or No", &options), None);
        assert_eq!(match_option("", &options), None);
    }

    #[test]
    fn token_budget_follows_max_words_and_is_capped() {
        assert_eq!(tokens_for(None), DEFAULT_MAX_TOKENS);
        assert_eq!(tokens_for(Some(100)), 332);
        assert_eq!(tokens_for(Some(2000)), MAX_TOKENS);
    }
}
