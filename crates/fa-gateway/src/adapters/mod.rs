//! The provider adapters (WP-4.1): OpenAI-compatible (the local model and
//! hosted OpenAI-compatible services), Anthropic, Gemini and Jev.

mod anthropic;
mod gemini;
mod jev;
mod openai;

pub use anthropic::Anthropic;
pub(crate) use anthropic::{MAX_CONTINUATIONS, MAX_SEARCHES};
pub use gemini::Gemini;
pub use jev::Jev;
pub use openai::OpenAiCompatible;

use reqwest::RequestBuilder;
use serde_json::Value;

use crate::provider::{ProviderError, status_error, transport_error};

/// A key that never prints.
#[derive(Clone)]
pub struct Secret(String);

impl Secret {
    /// Wraps a key.
    #[must_use]
    pub fn new(value: impl Into<String>) -> Self {
        Self(value.into())
    }

    /// The key, for the one header that carries it.
    pub(crate) fn expose(&self) -> &str {
        &self.0
    }
}

impl std::fmt::Debug for Secret {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Secret(..)")
    }
}

/// `base` and `path` joined with exactly one slash.
pub(crate) fn join(base: &str, path: &str) -> String {
    format!(
        "{}/{}",
        base.trim_end_matches('/'),
        path.trim_start_matches('/')
    )
}

/// Sends a request and reads the JSON answer, mapping failures to
/// [`ProviderError`] without keeping the body.
pub(crate) async fn send_json(request: RequestBuilder) -> Result<Value, ProviderError> {
    let response = request.send().await.map_err(transport_error)?;
    let status = response.status();
    if !status.is_success() {
        return Err(status_error(status));
    }
    response
        .json::<Value>()
        .await
        .map_err(|_| ProviderError::BadResponse("the body is not JSON"))
}

/// A non-negative integer at `value[a][b]`, or 0.
pub(crate) fn count(value: &Value, a: &str, b: &str) -> u64 {
    value
        .get(a)
        .and_then(|v| v.get(b))
        .and_then(Value::as_u64)
        .unwrap_or(0)
}

/// The `id` of each entry of `value[list]`, with `prefix` removed (Gemini
/// names models `models/<id>`).
pub(crate) fn model_ids(
    value: &Value,
    list: &str,
    key: &str,
    prefix: &str,
) -> Result<Vec<String>, ProviderError> {
    let entries = value
        .get(list)
        .and_then(Value::as_array)
        .ok_or(ProviderError::BadResponse("no model list"))?;
    Ok(entries
        .iter()
        .filter_map(|m| m.get(key).and_then(Value::as_str))
        .map(|id| id.strip_prefix(prefix).unwrap_or(id).to_owned())
        .collect())
}
