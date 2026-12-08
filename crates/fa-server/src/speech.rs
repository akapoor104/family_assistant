//! Voice (WP-4.6; ARCHITECTURE 5.4, DESIGN_SPEC section 6).
//!
//! | Route | Does |
//! |---|---|
//! | `GET /api/intake/voice` | `{ "available": bool }`: speech is configured and the speech server answered its last health check |
//! | `POST /api/intake/audio` | The raw recording in the body (`Content-Type` one of `audio/webm`, `audio/ogg`, `audio/mp4`, `audio/wav`, at most 5 MB) answers `{ "text": "..." }` |
//!
//! The recording is held in memory only. It is posted to the speech server
//! (any OpenAI-compatible `POST <FA_SPEECH_URL>/audio/transcriptions`) and
//! dropped. It is never written to disk, never stored and never logged, and
//! neither is the transcript (CLAUDE.md rule 6). The speech server is on the
//! home network, so plain http is allowed; redirects are not followed, and
//! when it fails the member sees a generic `503 voice_unavailable` that
//! never repeats what it said. Without `FA_SPEECH_URL` the audio route is
//! `404 not_found`. The transcript is only text for the intake box: the member
//! reads it and sends it like anything they typed.

use std::sync::Mutex;
use std::time::{Duration, Instant};

use axum::body::Body;
use axum::extract::{Request, State};
use axum::http::{StatusCode, header};
use axum::routing::{get, post};
use axum::{Json, Router};
use serde_json::{Value, json};

use crate::config::{ConfigError, SpeechConfig};
use crate::{ApiError, AppState, CurrentSession};

/// Largest recording accepted, in bytes.
pub(crate) const MAX_AUDIO_BYTES: usize = 5 * 1024 * 1024;

/// Longest transcript returned, in characters (the intake box's limit).
pub(crate) const MAX_TRANSCRIPT_CHARS: usize = 500;

/// Largest answer read from the speech server, in bytes.
const MAX_REPLY_BYTES: usize = 256 * 1024;

/// How long the health probe may take.
const PROBE_TIMEOUT: Duration = Duration::from_secs(2);

/// The recording types accepted and the file extension each is sent with.
const TYPES: [(&str, &str); 4] = [
    ("audio/webm", "webm"),
    ("audio/ogg", "ogg"),
    ("audio/mp4", "mp4"),
    ("audio/wav", "wav"),
];

/// The speech server could not give a transcript. Carries no detail on
/// purpose: its answer is never passed on.
#[derive(Debug)]
pub(crate) struct Unavailable;

/// The speech server's client and the outcome of its last check.
pub(crate) struct Speech {
    cfg: SpeechConfig,
    http: reqwest::Client,
    /// When the server was last seen up (`true`) or down (`false`).
    last: Mutex<Option<(Instant, bool)>>,
}

impl Speech {
    pub(crate) fn new(cfg: SpeechConfig) -> Result<Self, ConfigError> {
        let http = reqwest::Client::builder()
            .connect_timeout(Duration::from_secs(3))
            .timeout(cfg.timeout)
            .redirect(reqwest::redirect::Policy::none())
            .build()
            .map_err(|e| ConfigError::HttpClient(e.to_string()))?;
        Ok(Self {
            cfg,
            http,
            last: Mutex::new(None),
        })
    }

    fn remember(&self, ok: bool) {
        *self
            .last
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = Some((Instant::now(), ok));
    }

    /// The server's own `/health`, at the root of the configured address
    /// (that is where speaches serves it).
    fn health_url(&self) -> String {
        let mut url = self.cfg.url.clone();
        url.set_path("/health");
        url.set_query(None);
        url.to_string()
    }

    /// Whether the server is up: the outcome of the last probe or real call
    /// if it is younger than the configured time to live, else a fresh probe.
    /// Any answer other than a server error counts as up (a server with no
    /// `/health` route says 404).
    pub(crate) async fn healthy(&self) -> bool {
        let known = *self
            .last
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if let Some((at, ok)) = known
            && at.elapsed() < self.cfg.health_ttl
        {
            return ok;
        }
        let ok = match self
            .http
            .get(self.health_url())
            .timeout(PROBE_TIMEOUT)
            .send()
            .await
        {
            Ok(r) => !r.status().is_server_error(),
            Err(_) => false,
        };
        self.remember(ok);
        ok
    }

    /// Sends the recording and returns the transcript, trimmed and bounded.
    pub(crate) async fn transcribe(
        &self,
        audio: &[u8],
        mime: &str,
        extension: &str,
    ) -> Result<String, Unavailable> {
        let result = self.call(audio, mime, extension).await;
        self.remember(result.is_ok());
        if result.is_err() {
            // Not the server's answer, not the audio: only that it failed.
            tracing::warn!("speech server did not return a transcript");
        }
        result
    }

    async fn call(&self, audio: &[u8], mime: &str, extension: &str) -> Result<String, Unavailable> {
        let mut boundary = [0u8; 12];
        getrandom::fill(&mut boundary).map_err(|_| Unavailable)?;
        let boundary: String = boundary.iter().map(|b| format!("{b:02x}")).collect();
        let mut body = Vec::with_capacity(audio.len() + 512);
        let mut field = |name: &str, value: &str| {
            body.extend_from_slice(
                format!(
                    "--{boundary}\r\nContent-Disposition: form-data; name=\"{name}\"\r\n\r\n{value}\r\n"
                )
                .as_bytes(),
            );
        };
        if let Some(model) = &self.cfg.model {
            field("model", model);
        }
        field("response_format", "json");
        body.extend_from_slice(
            format!(
                "--{boundary}\r\nContent-Disposition: form-data; name=\"file\"; filename=\"audio.{extension}\"\r\nContent-Type: {mime}\r\n\r\n"
            )
            .as_bytes(),
        );
        body.extend_from_slice(audio);
        body.extend_from_slice(format!("\r\n--{boundary}--\r\n").as_bytes());

        let url = format!(
            "{}/audio/transcriptions",
            self.cfg.url.as_str().trim_end_matches('/')
        );
        let mut resp = self
            .http
            .post(url)
            .header(
                header::CONTENT_TYPE,
                format!("multipart/form-data; boundary={boundary}"),
            )
            .body(body)
            .send()
            .await
            .map_err(|_| Unavailable)?;
        if !resp.status().is_success() {
            return Err(Unavailable);
        }
        let mut reply = Vec::new();
        while let Some(chunk) = resp.chunk().await.map_err(|_| Unavailable)? {
            if reply.len() + chunk.len() > MAX_REPLY_BYTES {
                return Err(Unavailable);
            }
            reply.extend_from_slice(&chunk);
        }
        let value: Value = serde_json::from_slice(&reply).map_err(|_| Unavailable)?;
        let text = value
            .get("text")
            .and_then(Value::as_str)
            .ok_or(Unavailable)?;
        Ok(text.trim().chars().take(MAX_TRANSCRIPT_CHARS).collect())
    }
}

/// The state of the speech server for the System screen:
/// `not_configured`, `ok` or `unreachable`. Probes if the last outcome is old.
pub(crate) async fn status_json(state: &AppState) -> Value {
    match &state.inner.speech {
        None => json!({ "state": "not_configured" }),
        Some(s) => json!({
            "state": if s.healthy().await { "ok" } else { "unreachable" },
            "model": s.cfg.model,
        }),
    }
}

pub(crate) fn routes() -> Router<AppState> {
    Router::new()
        .route("/intake/voice", get(voice_status))
        .route("/intake/audio", post(audio))
}

async fn voice_status(State(state): State<AppState>, _current: CurrentSession) -> Json<Value> {
    let available = match &state.inner.speech {
        Some(s) => s.healthy().await,
        None => false,
    };
    Json(json!({ "available": available }))
}

/// The recording type without parameters (`audio/webm;codecs=opus` is
/// `audio/webm`) and its file extension, if allowed.
fn allowed(content_type: &str) -> Option<(&'static str, &'static str)> {
    let base = content_type.split(';').next()?.trim().to_ascii_lowercase();
    TYPES.iter().copied().find(|(mime, _)| *mime == base)
}

async fn audio(
    State(state): State<AppState>,
    current: CurrentSession,
    request: Request<Body>,
) -> Result<Json<Value>, ApiError> {
    let Some(speech) = &state.inner.speech else {
        return Err(ApiError::NotFound);
    };
    if !state
        .inner
        .audio_limiter
        .allow(current.member.id.as_str(), state.now())
    {
        return Err(ApiError::TooManyRequests);
    }
    let content_type = request
        .headers()
        .get(header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .unwrap_or_default()
        .to_owned();
    let Some((mime, extension)) = allowed(&content_type) else {
        return Err(ApiError::Status(
            StatusCode::UNSUPPORTED_MEDIA_TYPE,
            "unsupported_type",
        ));
    };
    let too_large = || ApiError::Status(StatusCode::PAYLOAD_TOO_LARGE, "too_large");
    if request
        .headers()
        .get(header::CONTENT_LENGTH)
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.parse::<usize>().ok())
        .is_some_and(|n| n > MAX_AUDIO_BYTES)
    {
        return Err(too_large());
    }
    let audio = axum::body::to_bytes(request.into_body(), MAX_AUDIO_BYTES)
        .await
        .map_err(|_| too_large())?;
    if audio.is_empty() {
        return Err(crate::people::invalid());
    }
    match speech.transcribe(&audio, mime, extension).await {
        Ok(text) => Ok(Json(json!({ "text": text }))),
        Err(Unavailable) => Err(ApiError::Unavailable("voice_unavailable")),
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use axum::extract::Multipart;

    use super::*;

    /// What the fake speech server saw: (field name, file name, bytes).
    type Field = (String, Option<String>, Vec<u8>);

    async fn fake(
        status: StatusCode,
        reply: String,
        delay: Duration,
    ) -> (String, Arc<Mutex<Vec<Field>>>) {
        let seen = Arc::new(Mutex::new(Vec::new()));
        let s = seen.clone();
        let app = Router::new()
            .route(
                "/v1/audio/transcriptions",
                post(move |mut m: Multipart| {
                    let s = s.clone();
                    let reply = reply.clone();
                    async move {
                        while let Some(f) = m.next_field().await.unwrap() {
                            let name = f.name().unwrap().to_owned();
                            let file = f.file_name().map(str::to_owned);
                            let bytes = f.bytes().await.unwrap().to_vec();
                            s.lock().unwrap().push((name, file, bytes));
                        }
                        tokio::time::sleep(delay).await;
                        (status, reply)
                    }
                }),
            )
            .route("/health", get(|| async { "ok" }));
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}/v1", listener.local_addr().unwrap());
        tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        (base, seen)
    }

    fn speech(url: &str, model: Option<&str>, timeout: Duration) -> Speech {
        let mut cfg = SpeechConfig::new(url.parse().unwrap(), model.map(str::to_owned));
        cfg.timeout = timeout;
        cfg.health_ttl = Duration::ZERO;
        Speech::new(cfg).unwrap()
    }

    #[tokio::test]
    async fn posts_the_file_model_and_format_and_trims_the_text() {
        let (base, seen) = fake(
            StatusCode::OK,
            r#"{"text":"  rotate the tires  "}"#.into(),
            Duration::ZERO,
        )
        .await;
        let s = speech(&base, Some("small"), Duration::from_secs(5));
        let text = s.transcribe(b"RIFFdata", "audio/wav", "wav").await.unwrap();
        assert_eq!(text, "rotate the tires");
        let seen = seen.lock().unwrap();
        let field = |n: &str| seen.iter().find(|f| f.0 == n).unwrap();
        assert_eq!(field("model").2, b"small");
        assert_eq!(field("response_format").2, b"json");
        assert_eq!(field("file").1.as_deref(), Some("audio.wav"));
        assert_eq!(field("file").2, b"RIFFdata");
    }

    #[tokio::test]
    async fn no_model_field_without_a_model_and_long_text_is_cut() {
        let long = format!(r#"{{"text":"{}"}}"#, "a".repeat(900));
        let (base, seen) = fake(StatusCode::OK, long, Duration::ZERO).await;
        let s = speech(&format!("{base}/"), None, Duration::from_secs(5));
        let text = s.transcribe(b"x", "audio/webm", "webm").await.unwrap();
        assert_eq!(text.chars().count(), MAX_TRANSCRIPT_CHARS);
        assert!(seen.lock().unwrap().iter().all(|f| f.0 != "model"));
    }

    #[tokio::test]
    async fn errors_become_unavailable_without_the_servers_words() {
        for (status, body) in [
            (StatusCode::INTERNAL_SERVER_ERROR, "secret internal detail"),
            (StatusCode::UNPROCESSABLE_ENTITY, r#"{"detail":"nope"}"#),
            (StatusCode::OK, "not json"),
            (StatusCode::OK, r#"{"other":1}"#),
        ] {
            let (base, _) = fake(status, body.into(), Duration::ZERO).await;
            let s = speech(&base, None, Duration::from_secs(5));
            assert!(s.transcribe(b"x", "audio/ogg", "ogg").await.is_err());
        }
        let s = speech("http://127.0.0.1:1/v1", None, Duration::from_secs(5));
        assert!(s.transcribe(b"x", "audio/ogg", "ogg").await.is_err());
    }

    #[tokio::test]
    async fn a_slow_server_times_out() {
        let (base, _) = fake(
            StatusCode::OK,
            r#"{"text":"hi"}"#.into(),
            Duration::from_secs(3),
        )
        .await;
        let s = speech(&base, None, Duration::from_millis(200));
        assert!(s.transcribe(b"x", "audio/ogg", "ogg").await.is_err());
    }

    #[tokio::test]
    async fn redirects_are_not_followed() {
        let app = Router::new().route(
            "/v1/audio/transcriptions",
            post(|| async { (StatusCode::TEMPORARY_REDIRECT, [("location", "/elsewhere")]) }),
        );
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}/v1", listener.local_addr().unwrap());
        tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        let s = speech(&base, None, Duration::from_secs(5));
        assert!(s.transcribe(b"x", "audio/ogg", "ogg").await.is_err());
    }

    #[tokio::test]
    async fn health_follows_the_server_and_a_failed_call_marks_it_down() {
        let (base, _) = fake(StatusCode::OK, r#"{"text":""}"#.into(), Duration::ZERO).await;
        let s = speech(&base, None, Duration::from_secs(5));
        assert!(s.healthy().await);
        let down = speech("http://127.0.0.1:1/v1", None, Duration::from_secs(1));
        assert!(!down.healthy().await);

        // With a long time to live the last real call decides.
        let mut cfg = SpeechConfig::new("http://127.0.0.1:1/v1".parse().unwrap(), None);
        cfg.health_ttl = Duration::from_secs(60);
        let s = Speech::new(cfg).unwrap();
        s.remember(true);
        assert!(s.healthy().await);
        let _ = s.transcribe(b"x", "audio/ogg", "ogg").await;
        assert!(!s.healthy().await);
    }

    #[test]
    fn only_the_listed_types_are_allowed_and_parameters_are_ignored() {
        assert_eq!(
            allowed("audio/webm;codecs=opus"),
            Some(("audio/webm", "webm"))
        );
        assert_eq!(allowed("Audio/MP4"), Some(("audio/mp4", "mp4")));
        assert_eq!(
            allowed("audio/ogg; codecs=opus"),
            Some(("audio/ogg", "ogg"))
        );
        assert_eq!(allowed("text/plain"), None);
        assert_eq!(allowed("video/webm"), None);
        assert_eq!(allowed(""), None);
    }
}
