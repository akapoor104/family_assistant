//! The pricing data pack (CLAUDE.md rule 10). Prices are never written from
//! memory: `data/pricing.json` names the official page each figure came from
//! and the date it was checked, and its header names the human who reviewed
//! it. A pack with no reviewer is "unreviewed": the budget treats every hosted
//! step as unavailable until an admin has checked the figures against the
//! sources and put their name in the header (a copy of the file given with
//! `FA_AI_PRICING_FILE`).
//!
//! One dollar per million tokens is exactly one micro-dollar per token, so
//! costs are computed in micro-dollars and rounded up (never under-count).

use serde::Deserialize;
use thiserror::Error;

/// The pack shipped in the binary.
const EMBEDDED: &str = include_str!("../../data/pricing.json");

/// Why a pack could not be used.
#[derive(Debug, Error)]
pub enum PricingError {
    /// Not valid JSON of the expected shape.
    #[error("pricing pack is not valid: {0}")]
    Parse(String),
    /// A rule of the pack is broken.
    #[error("pricing pack: {0}")]
    Invalid(&'static str),
}

/// Prices above a prompt size.
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LongPrompt {
    /// The tier applies to a request with more input tokens than this.
    pub over_input_tokens: u64,
    /// Dollars per million input tokens in the tier.
    pub input_usd_per_mtok: f64,
    /// Dollars per million output tokens in the tier.
    pub output_usd_per_mtok: f64,
}

/// One model's prices and where they came from.
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ModelPrice {
    /// `jev`, `anthropic`, ...
    pub provider: String,
    /// The model name as configured.
    pub model: String,
    /// Dollars per million input tokens.
    pub input_usd_per_mtok: f64,
    /// Dollars per million output tokens.
    pub output_usd_per_mtok: f64,
    /// Prices for very long prompts, if the vendor has a tier.
    #[serde(default)]
    pub long_prompt: Option<LongPrompt>,
    /// Dollars per 1,000 web searches, if the model can search.
    #[serde(default)]
    pub web_search_usd_per_1000: Option<f64>,
    /// The official page with the token prices.
    pub source_url: String,
    /// The official page with the search price.
    #[serde(default)]
    pub web_search_source_url: Option<String>,
    /// When the figures were read from the source.
    pub checked_on: String,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
struct Header {
    name: String,
    currency: String,
    sources: Vec<String>,
    checked_on: String,
    reviewer: Option<String>,
    reviewed_on: Option<String>,
    models: Vec<ModelPrice>,
}

/// A loaded pack.
#[derive(Debug, Clone)]
pub struct Pricing {
    header: Header,
}

/// What the screens show about a pack.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PricingInfo {
    /// The reviewer's name, if the pack was reviewed.
    pub reviewer: Option<String>,
    /// When it was reviewed.
    pub reviewed_on: Option<String>,
    /// When the figures were read from the vendors' pages.
    pub checked_on: String,
    /// The vendors' pages.
    pub sources: Vec<String>,
    /// `provider/model` of each priced model.
    pub models: Vec<String>,
}

fn nonneg(v: f64) -> bool {
    v.is_finite() && v >= 0.0
}

impl Pricing {
    /// The pack shipped with the server.
    ///
    /// # Panics
    ///
    /// Never in a release: a test parses the embedded file.
    #[must_use]
    pub fn embedded() -> Self {
        Self::parse(EMBEDDED).expect("the embedded pricing pack is valid")
    }

    /// Parses and checks a pack.
    pub fn parse(json: &str) -> Result<Self, PricingError> {
        let header: Header =
            serde_json::from_str(json).map_err(|e| PricingError::Parse(e.to_string()))?;
        if header.name.trim().is_empty() || header.currency != "USD" {
            return Err(PricingError::Invalid(
                "name and currency (USD) are required",
            ));
        }
        if header.checked_on.trim().is_empty() || header.sources.is_empty() {
            return Err(PricingError::Invalid("checked_on and sources are required"));
        }
        if header
            .reviewer
            .as_deref()
            .is_some_and(|r| r.trim().is_empty())
        {
            return Err(PricingError::Invalid("reviewer must be a name or null"));
        }
        for m in &header.models {
            let tier_ok = m
                .long_prompt
                .as_ref()
                .is_none_or(|t| nonneg(t.input_usd_per_mtok) && nonneg(t.output_usd_per_mtok));
            if m.model.trim().is_empty()
                || m.provider.trim().is_empty()
                || !nonneg(m.input_usd_per_mtok)
                || !nonneg(m.output_usd_per_mtok)
                || !m.web_search_usd_per_1000.is_none_or(nonneg)
                || !tier_ok
            {
                return Err(PricingError::Invalid(
                    "a model has a missing name or a bad price",
                ));
            }
            if !m.source_url.starts_with("https://") || m.checked_on.trim().is_empty() {
                return Err(PricingError::Invalid(
                    "every model needs an https source_url and checked_on",
                ));
            }
            if m.web_search_usd_per_1000.is_some()
                && !m
                    .web_search_source_url
                    .as_deref()
                    .is_some_and(|u| u.starts_with("https://"))
            {
                return Err(PricingError::Invalid(
                    "a search price needs an https web_search_source_url",
                ));
            }
        }
        for (i, a) in header.models.iter().enumerate() {
            if header.models[i + 1..].iter().any(|b| b.model == a.model) {
                return Err(PricingError::Invalid("a model is listed twice"));
            }
        }
        Ok(Self { header })
    }

    /// True once a person has named themselves as the reviewer.
    #[must_use]
    pub fn is_reviewed(&self) -> bool {
        self.header.reviewer.is_some()
    }

    /// The entry for a model.
    #[must_use]
    pub fn model(&self, model: &str) -> Option<&ModelPrice> {
        self.header.models.iter().find(|m| m.model == model)
    }

    /// What the screens show.
    #[must_use]
    pub fn info(&self) -> PricingInfo {
        PricingInfo {
            reviewer: self.header.reviewer.clone(),
            reviewed_on: self.header.reviewed_on.clone(),
            checked_on: self.header.checked_on.clone(),
            sources: self.header.sources.clone(),
            models: self
                .header
                .models
                .iter()
                .map(|m| format!("{}/{}", m.provider, m.model))
                .collect(),
        }
    }
}

impl ModelPrice {
    /// Cost in micro-dollars, rounded up. The long-prompt tier applies when
    /// the request's input is above its threshold.
    #[must_use]
    pub fn cost_micro(&self, input_tokens: u64, output_tokens: u64, searches: u32) -> u64 {
        let (inp, out) = match &self.long_prompt {
            Some(t) if input_tokens > t.over_input_tokens => {
                (t.input_usd_per_mtok, t.output_usd_per_mtok)
            }
            _ => (self.input_usd_per_mtok, self.output_usd_per_mtok),
        };
        let search = self.web_search_usd_per_1000.unwrap_or(0.0) * 1000.0;
        let micro =
            to_f(input_tokens) * inp + to_f(output_tokens) * out + f64::from(searches) * search;
        // Rounded up; a tiny epsilon keeps 0.1 * 10 from becoming 2.
        let rounded = (micro - 1e-6).ceil().max(0.0);
        #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
        {
            rounded as u64
        }
    }
}

#[allow(clippy::cast_precision_loss)]
fn to_f(v: u64) -> f64 {
    v as f64
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_embedded_pack_is_valid_unreviewed_and_has_its_sources() {
        let p = Pricing::embedded();
        assert!(
            !p.is_reviewed(),
            "a pack is reviewed by a person, not shipped as such"
        );
        let info = p.info();
        assert_eq!(info.checked_on, "2026-12-08");
        assert_eq!(
            info.models,
            [
                "jev/jev-latest",
                "anthropic/claude-haiku-5-5",
                "anthropic/claude-sonnet-5-5"
            ]
        );
        for m in &p.header.models {
            assert!(m.source_url.starts_with("https://"));
            assert_eq!(m.checked_on, "2026-12-08");
        }
    }

    #[test]
    fn costs_are_micro_dollars_rounded_up() {
        let p = Pricing::embedded();
        let haiku = p.model("claude-haiku-5-5").unwrap();
        // $0.10 per million in, $0.50 per million out: 0.1 and 0.5 micro-dollars a token.
        assert_eq!(haiku.cost_micro(100_000, 0, 0), 10_000);
        assert_eq!(haiku.cost_micro(0, 1_000_000, 0), 500_000);
        assert_eq!(
            haiku.cost_micro(1, 0, 0),
            1,
            "a fraction of a micro-dollar rounds up"
        );
        assert_eq!(haiku.cost_micro(0, 0, 0), 0);
        // $10 per 1,000 searches is a cent each.
        assert_eq!(haiku.cost_micro(0, 0, 3), 30_000);
        // The long-prompt tier starts above 100,000 input tokens.
        assert_eq!(haiku.cost_micro(100_000, 0, 0), 10_000);
        assert_eq!(haiku.cost_micro(100_001, 0, 0), 50_001);
        assert_eq!(haiku.cost_micro(100_001, 1_000_000, 0), 50_001 + 2_500_000);
        let sonnet = p.model("claude-sonnet-5-5").unwrap();
        assert_eq!(sonnet.cost_micro(1_000_000, 1_000_000, 0), 12_000_000);
        // Jev: input only, output is free.
        let jev = p.model("jev-latest").unwrap();
        assert_eq!(jev.cost_micro(1_000_000, 5_000, 0), 42_000);
        assert!(p.model("gpt-unknown").is_none());
    }

    #[test]
    fn a_bad_pack_is_refused() {
        let ok = include_str!("../../data/pricing.json");
        assert!(Pricing::parse(ok).is_ok());
        let named = ok.replace("\"reviewer\": null", "\"reviewer\": \"Pat\"");
        assert!(Pricing::parse(&named).unwrap().is_reviewed());
        assert!(Pricing::parse(&ok.replace("\"reviewer\": null", "\"reviewer\": \" \"")).is_err());
        assert!(Pricing::parse(&ok.replace("0.042", "-1")).is_err());
        assert!(
            Pricing::parse(&ok.replace(
                "\"source_url\": \"https://typesafe",
                "\"source_url\": \"http://typesafe"
            ))
            .is_err()
        );
        assert!(Pricing::parse("{}").is_err());
        assert!(Pricing::parse(&ok.replace("jev-latest", "claude-haiku-5-5")).is_err());
    }
}
