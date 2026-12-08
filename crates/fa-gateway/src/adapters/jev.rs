//! Jev, TypeSafe's decision model ("System One"), choose-one only.
//!
//! Checked against https://docs.typesafe.ai/api/system-one on 2026-12-08:
//! `POST {base}/v1/systemone` with `Authorization: Bearer <key>` and
//! `{model, state, questions: {<name>: {type: "choice", instructions,
//! criteria: {<option>: null}}}}`; the answer is `answers.<name>.choice` and
//! `usage.{input_tokens, output_tokens}`. A choice question takes 1 to 255
//! options. Jev does no free text, so `chat` is `Unsupported`.

use serde_json::{Map, Value, json};

use super::{Secret, count, join, send_json};
use crate::provider::{BoxFuture, ChoiceRequest, ChoiceResponse, Provider, ProviderError, Usage};

/// Most options a `choice` question takes.
pub const MAX_OPTIONS: usize = 255;

/// The name of the one question each call asks.
const QUESTION: &str = "q";

/// The Jev API.
pub struct Jev {
    client: reqwest::Client,
    base_url: String,
    api_key: Secret,
    model: String,
}

impl Jev {
    /// `base_url` is the API root, e.g. `https://api.typesafe.ai`.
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

impl Provider for Jev {
    fn name(&self) -> &'static str {
        "jev"
    }

    fn model(&self) -> &str {
        &self.model
    }

    fn choose<'a>(
        &'a self,
        request: &'a ChoiceRequest,
    ) -> BoxFuture<'a, Result<ChoiceResponse, ProviderError>> {
        Box::pin(async move {
            if request.options.is_empty() || request.options.len() > MAX_OPTIONS {
                return Err(ProviderError::Unsupported);
            }
            let criteria: Map<String, Value> = request
                .options
                .iter()
                .map(|o| (o.clone(), Value::Null))
                .collect();
            let body = json!({
                "model": self.model,
                "state": request.state,
                "questions": {
                    QUESTION: {
                        "type": "choice",
                        "instructions": request.question,
                        "criteria": criteria,
                    }
                },
            });
            let answer = send_json(
                self.client
                    .post(join(&self.base_url, "v1/systemone"))
                    .bearer_auth(self.api_key.expose())
                    .json(&body),
            )
            .await?;
            let choice = answer
                .get("answers")
                .and_then(|a| a.get(QUESTION))
                .and_then(|q| q.get("choice"))
                .and_then(Value::as_str)
                .ok_or(ProviderError::BadResponse("no choice in the answer"))?;
            if !request.options.iter().any(|o| o == choice) {
                return Err(ProviderError::BadResponse("the choice is not an option"));
            }
            Ok(ChoiceResponse {
                choice: choice.to_owned(),
                usage: Usage {
                    input_tokens: count(&answer, "usage", "input_tokens"),
                    output_tokens: count(&answer, "usage", "output_tokens"),
                    web_searches: 0,
                },
            })
        })
    }
}
