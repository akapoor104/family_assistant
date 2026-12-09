//! The provider trait and the types its calls share (ARCHITECTURE section 7,
//! "Provider adapters"). One small trait, four implementations in
//! [`crate::adapters`]. An adapter implements what its service supports; the
//! rest answers [`ProviderError::Unsupported`].
//!
//! Errors never carry the response body: a provider may echo the prompt back,
//! and errors end up in logs.

use std::future::Future;
use std::pin::Pin;

use thiserror::Error;

/// A boxed future, so the trait stays usable as `dyn Provider`.
pub type BoxFuture<'a, T> = Pin<Box<dyn Future<Output = T> + Send + 'a>>;

/// A text request: a system prompt and one user message.
#[derive(Debug, Clone)]
pub struct ChatRequest {
    /// Instructions for the model.
    pub system: Option<String>,
    /// The user's text.
    pub user: String,
    /// Longest answer, in tokens.
    pub max_tokens: u32,
    /// Let the model search the web (research; Anthropic only so far).
    pub web_search: bool,
}

/// What a call used, for the budget ledger.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Usage {
    /// Tokens sent.
    pub input_tokens: u64,
    /// Tokens received.
    pub output_tokens: u64,
    /// Web searches billed.
    pub web_searches: u32,
}

impl Usage {
    /// Adds another call's usage (a continued Anthropic turn).
    pub fn add(&mut self, other: Usage) {
        self.input_tokens += other.input_tokens;
        self.output_tokens += other.output_tokens;
        self.web_searches += other.web_searches;
    }
}

/// A cited web page.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Source {
    /// Page title (may be empty).
    pub title: String,
    /// Page address.
    pub url: String,
}

/// A text answer.
#[derive(Debug, Clone)]
pub struct ChatResponse {
    /// The text.
    pub text: String,
    /// What the call used.
    pub usage: Usage,
    /// Pages cited, one per URL.
    pub sources: Vec<Source>,
}

/// A choose-one request (Jev's `choice` question).
#[derive(Debug, Clone)]
pub struct ChoiceRequest {
    /// What to decide.
    pub question: String,
    /// The allowed answers, one of which is returned.
    pub options: Vec<String>,
    /// What the question is about, as text (JSON for structured state).
    pub state: String,
}

/// The chosen option.
#[derive(Debug, Clone)]
pub struct ChoiceResponse {
    /// One of the request's options.
    pub choice: String,
    /// What the call used.
    pub usage: Usage,
}

/// Why a provider call produced nothing.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum ProviderError {
    /// This provider does not do that kind of call.
    #[error("the provider does not support this request")]
    Unsupported,
    /// The key was refused (401 or 403).
    #[error("the provider refused the credentials")]
    Unauthorized,
    /// Too many requests (429).
    #[error("the provider is rate limiting")]
    RateLimited,
    /// The provider is overloaded (529, 503).
    #[error("the provider is overloaded")]
    Overloaded,
    /// Another HTTP status.
    #[error("the provider answered with HTTP {0}")]
    Status(u16),
    /// No connection, or the call took too long.
    #[error("the provider could not be reached")]
    Network,
    /// The answer was not the shape the provider documents, or the model
    /// did not answer within the rules (for example not one of the options).
    #[error("the provider's answer could not be used: {0}")]
    BadResponse(&'static str),
}

/// A model service.
pub trait Provider: Send + Sync {
    /// A short name for logs and the System screen.
    fn name(&self) -> &'static str;

    /// The model asked for.
    fn model(&self) -> &str;

    /// Whether `chat` with `web_search: true` is supported and confirmed
    /// against the vendor's documentation (research needs it). Only the
    /// Anthropic adapter says yes; the others answer research as
    /// `unavailable` (DECISIONS 450).
    fn supports_web_search(&self) -> bool {
        false
    }

    /// Text from a system prompt and a user message.
    fn chat<'a>(
        &'a self,
        _request: &'a ChatRequest,
    ) -> BoxFuture<'a, Result<ChatResponse, ProviderError>> {
        Box::pin(std::future::ready(Err(ProviderError::Unsupported)))
    }

    /// The models the service offers, by name. A listing costs nothing, so
    /// `fa-cli ai check` uses it to test a key and to see whether the
    /// configured model exists without spending any of the budget. The
    /// gateway itself never calls it. `Unsupported` where the service has no
    /// such call.
    fn list_models(&self) -> BoxFuture<'_, Result<Vec<String>, ProviderError>> {
        Box::pin(std::future::ready(Err(ProviderError::Unsupported)))
    }

    /// One of the options.
    fn choose<'a>(
        &'a self,
        _request: &'a ChoiceRequest,
    ) -> BoxFuture<'a, Result<ChoiceResponse, ProviderError>> {
        Box::pin(std::future::ready(Err(ProviderError::Unsupported)))
    }
}

/// Maps an HTTP status to the error it means (never called for 2xx).
pub(crate) fn status_error(status: reqwest::StatusCode) -> ProviderError {
    match status.as_u16() {
        401 | 403 => ProviderError::Unauthorized,
        429 => ProviderError::RateLimited,
        503 | 529 => ProviderError::Overloaded,
        other => ProviderError::Status(other),
    }
}

/// Maps a transport error. The error text can hold the URL, so it is dropped.
pub(crate) fn transport_error(_: reqwest::Error) -> ProviderError {
    ProviderError::Network
}
