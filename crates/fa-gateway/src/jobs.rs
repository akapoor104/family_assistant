//! The job worker: runs queued `generate` and `research` jobs one at a time,
//! stores each outcome and hands it to the [`ResultSink`].
//!
//! A job survives a restart: queued and running jobs are run again, and
//! finished jobs not yet handed over are handed over again. Hand-over is at
//! least once, so the sink must be idempotent (the server's event id is
//! derived from the request id, and the bus ignores an id it already holds).
//! A delivered job, with its text, is kept [`crate::Tuning::keep_delivered`]
//! (7 days by default) because the bus delivers to the plugin later and may
//! retry; then it is deleted.

use std::sync::Arc;

use fa_core::{DataClass, PluginId, RequestId, Subject, Timestamp};
use fa_store::{DecideJob, JobKind, JobResult, JobSource};
use serde_json::{Value, json};
use tokio::task::JoinHandle;

use crate::ladder::{GenerateOptions, NoAnswer};
use crate::options::{DecideOptions, Quality};
use crate::provider::BoxFuture;
use crate::{Gateway, GatewayError, research};

/// A finished job, as the sink needs it. It carries no text: the result
/// event never holds any (see the crate documentation).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Delivery {
    /// The request.
    pub request: RequestId,
    /// The plugin that asked, and the only subscriber.
    pub plugin: PluginId,
    /// Whose data; the event's owner.
    pub subject: Subject,
    /// The job's class.
    pub data_class: DataClass,
    /// The plugin's tag.
    pub tag: Option<String>,
    /// Whether there is an answer.
    pub ok: bool,
    /// `unavailable` or `failed`, when there is none.
    pub reason: Option<String>,
}

impl Delivery {
    /// The class of the event: `public` for a public job, else `personal`.
    /// Events are never `sensitive`.
    #[must_use]
    pub fn event_class(&self) -> DataClass {
        if self.data_class == DataClass::Public {
            DataClass::Public
        } else {
            DataClass::Personal
        }
    }

    /// The event's id: `evt_` and the request's body, so handing the same
    /// job over twice stores one event.
    #[must_use]
    pub fn event_id(&self) -> String {
        format!("evt_{}", self.request.as_str().trim_start_matches("req_"))
    }

    /// The payload without `text` or `sources`: `{request, tag?, ok,
    /// reason?}`.
    #[must_use]
    pub fn payload(&self) -> Value {
        let mut payload = json!({"request": self.request.as_str(), "ok": self.ok});
        if let Some(tag) = &self.tag {
            payload["tag"] = json!(tag);
        }
        if let Some(reason) = &self.reason {
            payload["reason"] = json!(reason);
        }
        payload
    }
}

/// Takes finished jobs. The server implements it by publishing
/// `decide.result` to the requesting plugin.
pub trait ResultSink: Send + Sync {
    /// Hands over one finished job. `Err` leaves it to be handed over again
    /// on a later pass.
    fn deliver<'a>(&'a self, delivery: &'a Delivery) -> BoxFuture<'a, Result<(), String>>;
}

/// What a request ended as.
#[derive(Debug, Clone, PartialEq)]
pub enum Outcome {
    /// Not finished yet.
    Pending,
    /// An answer.
    Answer(JobResult),
    /// No answer, with the `reason` the payload carries.
    NoAnswer(String),
}

impl Outcome {
    pub(crate) fn of(job: &DecideJob) -> Self {
        match (job.ok, &job.result) {
            (Some(true), Some(result)) => Self::Answer(result.clone()),
            (Some(_), _) => Self::NoAnswer(
                job.reason
                    .clone()
                    .unwrap_or_else(|| NoAnswer::Failed.reason().to_owned()),
            ),
            (None, _) => Self::Pending,
        }
    }
}

pub(crate) fn new_request_id(at: Timestamp) -> Result<RequestId, GatewayError> {
    const ALPHABET: &[u8; 32] = b"0123456789ABCDEFGHJKMNPQRSTVWXYZ";
    let millis = u128::try_from(at.timestamp_millis().max(0)).unwrap_or(0) & ((1 << 48) - 1);
    let mut random = [0u8; 10];
    getrandom::fill(&mut random).map_err(|_| GatewayError::Id)?;
    let mut value = millis << 80;
    for (i, byte) in random.iter().enumerate() {
        value |= u128::from(*byte) << (8 * (9 - i));
    }
    let mut out = String::from("req_");
    for i in 0..26 {
        let shift = 5 * (25 - i);
        out.push(char::from(ALPHABET[((value >> shift) & 0x1f) as usize]));
    }
    RequestId::parse(out).map_err(|_| GatewayError::Id)
}

impl Gateway {
    /// Starts the worker. It also picks up what was queued or finished but
    /// not handed over when the server last stopped.
    #[must_use]
    pub fn spawn_worker(&self, sink: Arc<dyn ResultSink>) -> JoinHandle<()> {
        let gateway = self.clone();
        tokio::spawn(async move {
            loop {
                if !gateway.pass(sink.as_ref()).await {
                    tokio::select! {
                        () = gateway.inner.wake.notified() => {}
                        () = tokio::time::sleep(gateway.inner.tuning.poll) => {}
                    }
                }
            }
        })
    }

    /// One look for work: hands over finished jobs, runs the oldest open
    /// job, prunes. Returns whether anything moved.
    pub async fn pass(&self, sink: &dyn ResultSink) -> bool {
        let jobs = self.inner.store.decide_jobs();
        let mut moved = false;
        match jobs.undelivered(20).await {
            Ok(done) => {
                for job in done {
                    moved |= self.hand_over(sink, &job).await;
                }
            }
            Err(e) => tracing::error!(error = %e, "could not read finished decide jobs"),
        }
        match jobs.runnable(1).await {
            Ok(open) => {
                if let Some(job) = open.first() {
                    self.run(sink, job).await;
                    moved = true;
                }
            }
            Err(e) => tracing::error!(error = %e, "could not read queued decide jobs"),
        }
        let cutoff = (self.inner.clock)() - self.inner.tuning.keep_delivered;
        match jobs.prune_delivered(cutoff).await {
            Ok(n) if n > 0 => tracing::info!(count = n, "old decide jobs removed"),
            Ok(_) => {}
            Err(e) => tracing::error!(error = %e, "decide job prune failed"),
        }
        moved
    }

    async fn run(&self, sink: &dyn ResultSink, job: &DecideJob) {
        let jobs = self.inner.store.decide_jobs();
        let now = (self.inner.clock)();
        if let Err(e) = jobs.mark_running(&job.id, now).await {
            tracing::error!(error = %e, "could not start a decide job");
            return;
        }
        let work = self.execute(job);
        let outcome = match tokio::time::timeout(self.inner.tuning.request_timeout, work).await {
            Ok(outcome) => outcome,
            Err(_) => Err(NoAnswer::Failed),
        };
        let now = (self.inner.clock)();
        let finished = match &outcome {
            Ok((result, class)) => {
                let seal = job.data_class != DataClass::Public || *class != DataClass::Public;
                jobs.finish(&job.id, Ok(result), seal, now).await
            }
            Err(no) => jobs.finish(&job.id, Err(no.reason()), true, now).await,
        };
        if let Err(e) = finished {
            tracing::error!(error = %e, "could not store a decide job's outcome");
            return;
        }
        let delivery = Delivery {
            request: job.id.clone(),
            plugin: job.plugin.clone(),
            subject: job.subject.clone(),
            data_class: job.data_class,
            tag: job.tag.clone(),
            ok: outcome.is_ok(),
            reason: outcome.as_ref().err().map(|n| n.reason().to_owned()),
        };
        self.deliver(sink, &delivery).await;
    }

    /// The ladder's work for one job: the answer and the class to keep it as.
    async fn execute(&self, job: &DecideJob) -> Result<(JobResult, DataClass), NoAnswer> {
        match job.kind {
            JobKind::Generate => {
                let options: DecideOptions =
                    serde_json::from_value(job.opts.clone()).unwrap_or_default();
                let generated = self
                    .inner
                    .ladder
                    .generate(
                        &job.plugin,
                        &job.prompt,
                        job.data_class,
                        GenerateOptions {
                            high_quality: options.quality == Quality::High,
                            max_words: options.max_words,
                        },
                    )
                    .await?;
                let sources = generated
                    .sources
                    .into_iter()
                    .map(|s| JobSource {
                        title: s.title,
                        url: s.url,
                    })
                    .collect();
                Ok((
                    JobResult {
                        text: generated.text,
                        sources,
                    },
                    generated.class,
                ))
            }
            JobKind::Research => {
                let result = research::run(&self.inner.ladder, job).await?;
                Ok((result, job.data_class))
            }
        }
    }

    async fn hand_over(&self, sink: &dyn ResultSink, job: &DecideJob) -> bool {
        let delivery = Delivery {
            request: job.id.clone(),
            plugin: job.plugin.clone(),
            subject: job.subject.clone(),
            data_class: job.data_class,
            tag: job.tag.clone(),
            ok: job.ok == Some(true),
            reason: job.reason.clone(),
        };
        self.deliver(sink, &delivery).await
    }

    async fn deliver(&self, sink: &dyn ResultSink, delivery: &Delivery) -> bool {
        match sink.deliver(delivery).await {
            Ok(()) => {
                let now = (self.inner.clock)();
                if let Err(e) = self
                    .inner
                    .store
                    .decide_jobs()
                    .mark_delivered(&delivery.request, now)
                    .await
                {
                    tracing::error!(error = %e, "could not mark a decide job delivered");
                    return false;
                }
                true
            }
            Err(reason) => {
                tracing::warn!(reason, "a decide result was not handed over; will retry");
                false
            }
        }
    }
}
