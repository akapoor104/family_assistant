//! Gemini through the `generateContent` REST method, text only.
//!
//! UNVERIFIED: the repository's documents do not describe Gemini's API and
//! it was not checked against Google's pages. This adapter is written from
//! the documented REST shape as remembered and kept to the minimum:
//! `POST {base}/v1beta/models/{model}:generateContent` with the key in the
//! `x-goog-api-key` header and `{systemInstruction, contents,
//! generationConfig.maxOutputTokens}`; the answer is the text parts of
//! `candidates[0].content.parts` and `usageMetadata.{promptTokenCount,
//! candidatesTokenCount}`. No grounding or search, no streaming. An admin
//! must try it once with a real key before relying on it (DECISIONS,
//! WP-4.1 section).

use serde_json::{Value, json};

use super::{Secret, count, join, model_ids, send_json};
use crate::provider::{BoxFuture, ChatRequest, ChatResponse, Provider, ProviderError, Usage};

/// The Gemini API.
pub struct Gemini {
    client: reqwest::Client,
    base_url: String,
    api_key: Secret,
    model: String,
}

impl Gemini {
    /// `base_url` is the API root, e.g. `https://generativelanguage.googleapis.com`.
    #[must_use]
    pub fn new(
        client: reqwest::Client,
        base_url: impl Into<String>,
        api_key: Secret,
        model: impl Into<String>,
    ) -> Self {
        Self {
            client,
            base_url: base_url.into(),
            api_key,
            model: model.into(),
        }
    }
}

impl Provider for Gemini {
    fn name(&self) -> &'static str {
        "gemini"
    }

    fn model(&self) -> &str {
        &self.model
    }

    /// `GET {base}/v1beta/models?pageSize=1000`; the answer is
    /// `models[].name`, each `models/<id>`.
    fn list_models(&self) -> BoxFuture<'_, Result<Vec<String>, ProviderError>> {
        Box::pin(async move {
            let answer = send_json(
                self.client
                    .get(join(&self.base_url, "v1beta/models?pageSize=1000"))
                    .header("x-goog-api-key", self.api_key.expose()),
            )
            .await?;
            model_ids(&answer, "models", "name", "models/")
        })
    }

    fn chat<'a>(
        &'a self,
        request: &'a ChatRequest,
    ) -> BoxFuture<'a, Result<ChatResponse, ProviderError>> {
        Box::pin(async move {
            if request.web_search {
                return Err(ProviderError::Unsupported);
            }
            let mut body = json!({
                "contents": [{"role": "user", "parts": [{"text": request.user}]}],
                "generationConfig": {"maxOutputTokens": request.max_tokens},
            });
            if let Some(system) = &request.system {
                body["systemInstruction"] = json!({"parts": [{"text": system}]});
            }
            let url = join(
                &self.base_url,
                &format!("v1beta/models/{}:generateContent", self.model),
            );
            let answer = send_json(
                self.client
                    .post(url)
                    .header("x-goog-api-key", self.api_key.expose())
                    .json(&body),
            )
            .await?;
            let parts = answer
                .pointer("/candidates/0/content/parts")
                .and_then(Value::as_array)
                .ok_or(ProviderError::BadResponse("no candidate"))?;
            let text: String = parts
                .iter()
                .filter_map(|p| p.get("text").and_then(Value::as_str))
                .collect();
            if text.trim().is_empty() {
                return Err(ProviderError::BadResponse("no text"));
            }
            Ok(ChatResponse {
                text: text.trim().to_owned(),
                usage: Usage {
                    input_tokens: count(&answer, "usageMetadata", "promptTokenCount"),
                    output_tokens: count(&answer, "usageMetadata", "candidatesTokenCount"),
                    web_searches: 0,
                },
                sources: Vec::new(),
            })
        })
    }
}
