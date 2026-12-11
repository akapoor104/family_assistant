//! OpenAI-compatible chat completions: the local model (Ollama, llama.cpp
//! server, vLLM, ...) and hosted OpenAI-compatible services share it.
//!
//! `POST {base_url}/chat/completions` with `{model, messages, max_tokens}`;
//! the answer is `choices[0].message.content` and `usage.prompt_tokens` and
//! `usage.completion_tokens`. The key is optional (a local server has none).
//! Web search is not part of this API, so a request for it is `Unsupported`.

use serde_json::{Value, json};

use super::{Secret, count, join, model_ids, send_json};
use crate::provider::{BoxFuture, ChatRequest, ChatResponse, Provider, ProviderError, Usage};

/// An OpenAI-compatible server.
pub struct OpenAiCompatible {
    client: reqwest::Client,
    base_url: String,
    api_key: Option<Secret>,
    model: String,
    name: &'static str,
}

impl OpenAiCompatible {
    /// `base_url` includes the version path, e.g. `http://localhost:11434/v1`.
    /// `name` is `local` or `openai` for logs.
    #[must_use]
    pub fn new(
        client: reqwest::Client,
        name: &'static str,
        base_url: impl Into<String>,
        api_key: Option<Secret>,
        model: impl Into<String>,
    ) -> Self {
        Self {
            client,
            base_url: base_url.into(),
            api_key,
            model: model.into(),
            name,
        }
    }

    fn body(&self, request: &ChatRequest) -> Value {
        let mut messages = Vec::new();
        if let Some(system) = &request.system {
            messages.push(json!({"role": "system", "content": system}));
        }
        messages.push(json!({"role": "user", "content": request.user}));
        json!({
            "model": self.model,
            "messages": messages,
            "max_tokens": request.max_tokens,
            "stream": false,
        })
    }
}

impl Provider for OpenAiCompatible {
    fn name(&self) -> &'static str {
        self.name
    }

    fn model(&self) -> &str {
        &self.model
    }

    /// `GET {base_url}/models`; the answer is `data[].id` (Ollama and
    /// speaches answer it with the models downloaded on the server).
    fn list_models(&self) -> BoxFuture<'_, Result<Vec<String>, ProviderError>> {
        Box::pin(async move {
            let mut request = self.client.get(join(&self.base_url, "models"));
            if let Some(key) = &self.api_key {
                request = request.bearer_auth(key.expose());
            }
            model_ids(&send_json(request).await?, "data", "id", "")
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
            let mut http = self
                .client
                .post(join(&self.base_url, "chat/completions"))
                .json(&self.body(request));
            if let Some(key) = &self.api_key {
                http = http.bearer_auth(key.expose());
            }
            let answer = send_json(http).await?;
            let text = answer
                .pointer("/choices/0/message/content")
                .and_then(Value::as_str)
                .ok_or(ProviderError::BadResponse("no message content"))?
                .trim()
                .to_owned();
            Ok(ChatResponse {
                text,
                usage: Usage {
                    input_tokens: count(&answer, "usage", "prompt_tokens"),
                    output_tokens: count(&answer, "usage", "completion_tokens"),
                    web_searches: 0,
                },
                sources: Vec::new(),
            })
        })
    }
}
