//! Anthropic's Messages API, with the web search tool when asked.
//!
//! Checked against Anthropic's documentation on 2026-12-08:
//! `POST {base}/v1/messages` with `x-api-key`, `anthropic-version:
//! 2023-06-01`; the web search tool is `{"type": "web_search_20250305",
//! "name": "web_search", "max_uses": 5}`. The answer's `content` holds
//! `text` blocks (which may carry `citations` of type
//! `web_search_result_location`), `server_tool_use` blocks and
//! `web_search_tool_result` blocks (a list of `web_search_result`, or an
//! error object, which is skipped). `stop_reason` `pause_turn` means the
//! server paused a long turn: the content so far is sent back as an
//! assistant message to continue, at most [`MAX_CONTINUATIONS`] times.
//! Usage is `input_tokens`, `output_tokens` and
//! `server_tool_use.web_search_requests`.

use serde_json::{Value, json};

use super::{Secret, count, join, model_ids, send_json};
use crate::provider::{
    BoxFuture, ChatRequest, ChatResponse, Provider, ProviderError, Source, Usage,
};

/// How many times a paused turn is continued.
pub(crate) const MAX_CONTINUATIONS: usize = 3;
/// Searches one request may use.
pub(crate) const MAX_SEARCHES: u32 = 5;
const VERSION: &str = "2023-06-01";

/// The Anthropic API.
pub struct Anthropic {
    client: reqwest::Client,
    base_url: String,
    api_key: Secret,
    model: String,
}

impl Anthropic {
    /// `base_url` is the API root, e.g. `https://api.anthropic.com`.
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

    async fn call(&self, body: &Value) -> Result<Value, ProviderError> {
        send_json(
            self.client
                .post(join(&self.base_url, "v1/messages"))
                .header("x-api-key", self.api_key.expose())
                .header("anthropic-version", VERSION)
                .json(body),
        )
        .await
    }
}

/// Adds `source` unless its URL is already there.
fn add_source(sources: &mut Vec<Source>, url: Option<&str>, title: Option<&str>) {
    let Some(url) = url.filter(|u| !u.is_empty()) else {
        return;
    };
    if sources.iter().any(|s| s.url == url) {
        return;
    }
    sources.push(Source {
        title: title.unwrap_or_default().to_owned(),
        url: url.to_owned(),
    });
}

/// The text and sources in one answer's `content`.
fn read_content(content: &[Value], text: &mut String, sources: &mut Vec<Source>) {
    for block in content {
        match block.get("type").and_then(Value::as_str) {
            Some("text") => {
                if let Some(t) = block.get("text").and_then(Value::as_str) {
                    text.push_str(t);
                }
                for c in block
                    .get("citations")
                    .and_then(Value::as_array)
                    .into_iter()
                    .flatten()
                {
                    if c.get("type").and_then(Value::as_str) == Some("web_search_result_location") {
                        add_source(
                            sources,
                            c.get("url").and_then(Value::as_str),
                            c.get("title").and_then(Value::as_str),
                        );
                    }
                }
            }
            Some("web_search_tool_result") => {
                // An error is an object, not a list: no sources from it.
                for r in block
                    .get("content")
                    .and_then(Value::as_array)
                    .into_iter()
                    .flatten()
                {
                    if r.get("type").and_then(Value::as_str) == Some("web_search_result") {
                        add_source(
                            sources,
                            r.get("url").and_then(Value::as_str),
                            r.get("title").and_then(Value::as_str),
                        );
                    }
                }
            }
            _ => {}
        }
    }
}

impl Provider for Anthropic {
    fn name(&self) -> &'static str {
        "anthropic"
    }

    fn model(&self) -> &str {
        &self.model
    }

    /// `GET {base}/v1/models?limit=1000`; the answer is `data[].id`.
    fn list_models(&self) -> BoxFuture<'_, Result<Vec<String>, ProviderError>> {
        Box::pin(async move {
            let answer = send_json(
                self.client
                    .get(join(&self.base_url, "v1/models?limit=1000"))
                    .header("x-api-key", self.api_key.expose())
                    .header("anthropic-version", VERSION),
            )
            .await?;
            model_ids(&answer, "data", "id", "")
        })
    }

    fn supports_web_search(&self) -> bool {
        true
    }

    fn chat<'a>(
        &'a self,
        request: &'a ChatRequest,
    ) -> BoxFuture<'a, Result<ChatResponse, ProviderError>> {
        Box::pin(async move {
            let mut messages = vec![json!({"role": "user", "content": request.user})];
            let mut body = json!({
                "model": self.model,
                "max_tokens": request.max_tokens,
                "messages": messages,
            });
            if let Some(system) = &request.system {
                body["system"] = json!(system);
            }
            if request.web_search {
                body["tools"] = json!([{
                    "type": "web_search_20250305",
                    "name": "web_search",
                    "max_uses": MAX_SEARCHES,
                }]);
            }
            let mut text = String::new();
            let mut sources = Vec::new();
            let mut usage = Usage::default();
            for _ in 0..=MAX_CONTINUATIONS {
                let answer = self.call(&body).await?;
                usage.add(Usage {
                    input_tokens: count(&answer, "usage", "input_tokens"),
                    output_tokens: count(&answer, "usage", "output_tokens"),
                    web_searches: u32::try_from(
                        answer
                            .pointer("/usage/server_tool_use/web_search_requests")
                            .and_then(Value::as_u64)
                            .unwrap_or(0),
                    )
                    .unwrap_or(u32::MAX),
                });
                let content = answer
                    .get("content")
                    .and_then(Value::as_array)
                    .ok_or(ProviderError::BadResponse("no content"))?;
                read_content(content, &mut text, &mut sources);
                if answer.get("stop_reason").and_then(Value::as_str) != Some("pause_turn") {
                    if text.trim().is_empty() {
                        return Err(ProviderError::BadResponse("no text"));
                    }
                    return Ok(ChatResponse {
                        text: text.trim().to_owned(),
                        usage,
                        sources,
                    });
                }
                messages.push(json!({"role": "assistant", "content": content}));
                body["messages"] = json!(messages);
            }
            Err(ProviderError::BadResponse("the turn kept pausing"))
        })
    }
}
