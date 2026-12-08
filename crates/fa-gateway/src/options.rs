//! The `opts` of `decide.generate` and `decide.research`
//! (`schemas/decide-options.schema.json`): `tag`, `quality`, `max_words`;
//! unknown fields are refused.

use serde::{Deserialize, Serialize};

/// Longest tag, in characters.
pub const MAX_TAG: usize = 64;
/// Most words a plugin may ask for.
pub const MAX_WORDS: u32 = 2000;

/// How good an answer to ask for.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Quality {
    /// The local model.
    #[default]
    Standard,
    /// A cloud model when privacy and budget allow.
    High,
}

/// Parsed options.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DecideOptions {
    /// Returned with the result.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tag: Option<String>,
    /// `generate` only.
    #[serde(default)]
    pub quality: Quality,
    /// Longest answer, in words.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_words: Option<u32>,
}

impl DecideOptions {
    /// Parses and checks `opts`; an empty string means `{}`. The error is a
    /// short reason safe to show the plugin.
    pub fn parse(opts: &str) -> Result<Self, &'static str> {
        let text = if opts.trim().is_empty() { "{}" } else { opts };
        // serde would also read a struct from a JSON array.
        if !text.trim_start().starts_with('{') {
            return Err("opts must be a JSON object");
        }
        let parsed: Self = serde_json::from_str(text)
            .map_err(|_| "opts must be a JSON object with only tag, quality and max_words")?;
        if let Some(tag) = &parsed.tag
            && (tag.chars().count() > MAX_TAG
                || !tag
                    .chars()
                    .all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | ':' | '.' | '-')))
        {
            return Err("tag must be at most 64 characters of letters, digits and _ : . -");
        }
        if let Some(n) = parsed.max_words
            && !(1..=MAX_WORDS).contains(&n)
        {
            return Err("max_words must be 1 to 2000");
        }
        Ok(parsed)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_the_schema_and_refuses_the_rest() {
        assert_eq!(DecideOptions::parse("").unwrap(), DecideOptions::default());
        assert_eq!(
            DecideOptions::parse("{}").unwrap(),
            DecideOptions::default()
        );
        let o =
            DecideOptions::parse(r#"{"tag":"gift:b_42","quality":"high","max_words":50}"#).unwrap();
        assert_eq!(o.quality, Quality::High);
        assert_eq!(o.max_words, Some(50));
        for bad in [
            r#"{"extra":1}"#,
            r#"{"quality":"best"}"#,
            r#"{"max_words":0}"#,
            r#"{"max_words":2001}"#,
            r#"{"tag":"has space"}"#,
            "[]",
            "nope",
        ] {
            assert!(DecideOptions::parse(bad).is_err(), "{bad}");
        }
        let long = format!(r#"{{"tag":"{}"}}"#, "a".repeat(65));
        assert!(DecideOptions::parse(&long).is_err());
    }
}
