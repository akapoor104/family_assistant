//! The decision gateway in the server (WP-4.1): building it from settings,
//! publishing its results as `decide.result` events, adding the text to
//! those events when the plugin is called, and its System screen status.
//!
//! The stored event carries `{request, tag, ok, reason?}` and never any text
//! (rule 6, DECISIONS 81). The text stays in the gateway's `decide_jobs`
//! table, sealed when the job is personal or sensitive, and
//! [`with_text`] adds `text` and `sources` to a copy of the event for the one
//! call to `handle-event`.

use std::sync::Arc;

use fa_bus::{Bus, DeliveryError};
use fa_core::{Event, EventId, PluginId, RequestId, Topic};
use fa_gateway::{Delivery, Gateway, GatewayConfig, GatewayError, Outcome, ResultSink, Tuning};
use fa_store::Store;
use serde_json::{Value, json};

use crate::clock::Clock;

/// The topic of a result event.
pub const RESULT_TOPIC: &str = "decide.result";

/// Longest `text` of a `decide.result` payload, in characters
/// (`decide-result.schema.json`).
const MAX_TEXT_CHARS: usize = 20_000;
/// Most sources in a payload.
const MAX_SOURCES: usize = 50;
/// Longest source title.
const MAX_TITLE_CHARS: usize = 200;

/// Builds the gateway over `store`. Steps without settings are off; with
/// none on, every request still completes, as `unavailable`.
pub fn build(
    store: Store,
    config: &GatewayConfig,
    clock: Clock,
) -> Result<Gateway, GatewayError> {
    Gateway::new(store, clock, config, Tuning::default())
}

/// Publishes each finished job as `decide.result` to the plugin that asked,
/// owned by the job's subject.
pub struct BusSink {
    bus: Bus,
    clock: Clock,
}

impl BusSink {
    /// A sink publishing on `bus`.
    #[must_use]
    pub fn new(bus: Bus, clock: Clock) -> Arc<dyn ResultSink> {
        Arc::new(Self { bus, clock })
    }
}

impl ResultSink for BusSink {
    fn deliver<'a>(
        &'a self,
        delivery: &'a Delivery,
    ) -> fa_gateway::BoxFuture<'a, Result<(), String>> {
        Box::pin(async move {
            let event = Event::new(
                EventId::parse(delivery.event_id()).map_err(|e| e.to_string())?,
                Topic::parse(RESULT_TOPIC).map_err(|e| e.to_string())?,
                delivery.subject.clone(),
                PluginId::parse(fa_bus::CORE_SOURCE).map_err(|e| e.to_string())?,
                delivery.event_class(),
                (self.clock)(),
                delivery.payload(),
            )
            .map_err(|e| e.to_string())?;
            // The subscriber's manifest must list `decide.result` under
            // `subscribes`, and the filter still applies at delivery. A
            // plugin that does not subscribe simply never sees the result.
            self.bus
                .publish_to(&event, std::slice::from_ref(&delivery.plugin))
                .await
                .map(|_| ())
                .map_err(|e| e.to_string())
        })
    }
}

/// A copy of the stored `decide.result` event with `text` and `sources`
/// added. When the job is gone or has no answer after all, the copy says
/// `ok: false, reason: failed`, so the plugin never sees an `ok` result
/// without text.
pub async fn with_text(gateway: &Gateway, event: &Event) -> Result<Event, DeliveryError> {
    let mut payload = event.payload().clone();
    let request = payload
        .get("request")
        .and_then(Value::as_str)
        .and_then(|r| RequestId::parse(r).ok());
    if payload.get("ok") == Some(&Value::Bool(true)) {
        let outcome = match &request {
            Some(id) => gateway
                .outcome(id)
                .await
                .map_err(|e| DeliveryError::retry(e.to_string()))?,
            None => None,
        };
        splice(&mut payload, outcome);
    }
    Event::new(
        event.id().clone(),
        event.topic().clone(),
        event.owner().clone(),
        event.source().clone(),
        event.data_class(),
        event.at(),
        payload,
    )
    .map_err(|e| DeliveryError::permanent(e.to_string()))
}

/// Adds the outcome's text and sources to an `ok: true` payload, or turns it
/// into `ok: false, reason: failed`.
fn splice(payload: &mut Value, outcome: Option<Outcome>) {
    let Some(map) = payload.as_object_mut() else {
        return;
    };
    match outcome {
        Some(Outcome::Answer(result)) if !result.text.is_empty() => {
            map.insert(
                "text".into(),
                json!(result.text.chars().take(MAX_TEXT_CHARS).collect::<String>()),
            );
            let sources: Vec<Value> = result
                .sources
                .iter()
                .filter(|s| s.url.starts_with("https://"))
                .take(MAX_SOURCES)
                .map(|s| {
                    let title = if s.title.trim().is_empty() {
                        &s.url
                    } else {
                        &s.title
                    };
                    json!({
                        "title": title.chars().take(MAX_TITLE_CHARS).collect::<String>(),
                        "url": s.url,
                    })
                })
                .collect();
            if !sources.is_empty() {
                map.insert("sources".into(), Value::Array(sources));
            }
        }
        _ => {
            map.insert("ok".into(), json!(false));
            map.insert("reason".into(), json!("failed"));
        }
    }
}

/// The local model's entry on the System screen: `not_configured`,
/// `configured` (not called since start), `ok` or `unreachable` (the last
/// call failed), with the model name. Reachability is the last call's
/// outcome, not a probe.
#[must_use]
pub fn step_json(step: &fa_gateway::StepStatus) -> Value {
    if !step.configured {
        return json!({"state": "not_configured"});
    }
    let state = match step.last_call {
        None => "configured",
        Some(call) if call.ok => "ok",
        Some(_) => "unreachable",
    };
    json!({
        "state": state,
        "provider": step.provider,
        "model": step.model,
        "last_call_at": step.last_call.map(|c| c.at.to_rfc3339()),
    })
}

#[cfg(test)]
mod tests {
    use fa_store::{JobResult, JobSource};

    use super::*;

    fn answer(text: &str, sources: &[(&str, &str)]) -> Option<Outcome> {
        Some(Outcome::Answer(JobResult {
            text: text.into(),
            sources: sources
                .iter()
                .map(|(t, u)| JobSource {
                    title: (*t).into(),
                    url: (*u).into(),
                })
                .collect(),
        }))
    }

    #[test]
    fn the_text_and_sources_are_added_to_an_ok_payload() {
        let mut p = json!({"request": "req_1", "ok": true, "tag": "t"});
        splice(
            &mut p,
            answer(
                "hello",
                &[
                    ("A", "https://a.example/x"),
                    ("", "https://b.example/"),
                    ("Plain", "http://c.example/"),
                ],
            ),
        );
        assert_eq!(p["text"], "hello");
        assert_eq!(p["tag"], "t");
        let sources = p["sources"].as_array().unwrap();
        assert_eq!(sources.len(), 2, "http links are dropped");
        assert_eq!(sources[1]["title"], "https://b.example/");
    }

    #[test]
    fn a_missing_job_is_a_failed_result_never_ok_without_text() {
        for outcome in [
            None,
            Some(Outcome::Pending),
            Some(Outcome::NoAnswer("unavailable".into())),
            answer("", &[]),
        ] {
            let mut p = json!({"request": "req_1", "ok": true});
            splice(&mut p, outcome);
            assert_eq!(p["ok"], false);
            assert_eq!(p["reason"], "failed");
            assert!(p.get("text").is_none());
        }
    }

    #[test]
    fn long_text_is_cut_to_the_schema_limit() {
        let mut p = json!({"request": "req_1", "ok": true});
        splice(&mut p, answer(&"é".repeat(25_000), &[]));
        assert_eq!(p["text"].as_str().unwrap().chars().count(), 20_000);
    }

    #[test]
    fn step_json_reports_the_last_call() {
        let configured = |last_call| fa_gateway::StepStatus {
            configured: true,
            provider: Some("local"),
            model: Some("llama3.2".into()),
            last_call,
        };
        let off = fa_gateway::StepStatus {
            configured: false,
            provider: None,
            model: None,
            last_call: None,
        };
        assert_eq!(step_json(&off)["state"], "not_configured");
        assert_eq!(step_json(&configured(None))["state"], "configured");
        let at = chrono::DateTime::parse_from_rfc3339("2027-01-01T00:00:00Z").unwrap();
        let ok = Some(fa_gateway::LastCall { ok: true, at });
        let bad = Some(fa_gateway::LastCall { ok: false, at });
        assert_eq!(step_json(&configured(ok))["state"], "ok");
        assert_eq!(step_json(&configured(bad))["state"], "unreachable");
        assert_eq!(step_json(&configured(ok))["model"], "llama3.2");
    }
}
