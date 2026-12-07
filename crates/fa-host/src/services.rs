//! The host side of each service a plugin imports.
//!
//! Every function first checks the manifest grants the service (else
//! `denied`). In this package `store`, `log` and `bus` work; `tasks`,
//! `notify`, `decide`, `peer`, `web` and `files` answer `unavailable` until
//! the packages that build them land (CLAUDE.md rule 7: plugins must cope).

use fa_contract::{DecideKind, Service};
use fa_core::{DataClass, EventId, PluginId, Topic};
use fa_store::{Filter, PutOptions, StoreError};
use serde_json::Value;

use crate::bindings::family::assistant::{
    bus, decide, files, log, notify, peer, store, tasks, types, web,
};
use crate::bindings::{WitDataClass, WitError};
use crate::ids;
use crate::state::State;

/// Longest log line kept, in bytes.
const MAX_LOG_LINE: usize = 500;

pub(crate) fn data_class(c: WitDataClass) -> DataClass {
    match c {
        WitDataClass::Public => DataClass::Public,
        WitDataClass::Personal => DataClass::Personal,
        WitDataClass::Sensitive => DataClass::Sensitive,
    }
}

fn denied(what: &str) -> WitError {
    WitError::Denied(format!("{what} is not granted in the manifest"))
}

fn unavailable(what: &str) -> WitError {
    WitError::Unavailable(format!("{what} is not available on this host yet"))
}

fn store_error(e: StoreError) -> WitError {
    match e {
        StoreError::Invalid(reason) => WitError::Invalid(reason.to_owned()),
        StoreError::NotFound => WitError::Denied("record is not visible".to_owned()),
        other => {
            tracing::error!(error = %other, "store error in plugin call");
            WitError::Failed("storage error".to_owned())
        }
    }
}

fn parse_json(text: &str, what: &str) -> Result<Value, WitError> {
    serde_json::from_str(text).map_err(|_| WitError::Invalid(format!("{what} is not valid JSON")))
}

impl State {
    fn require(&self, service: Service) -> Result<(), WitError> {
        if self.env.manifest.permissions.allows(service) {
            Ok(())
        } else {
            Err(denied(service.as_str()))
        }
    }

    fn plugin(&self) -> &PluginId {
        &self.env.manifest.id
    }
}

impl types::Host for State {}

impl store::Host for State {
    async fn get(&mut self, collection: String, id: String) -> Result<Option<String>, WitError> {
        self.require(Service::Store)?;
        let record = self
            .env
            .store
            .records()
            .get(&self.env.scope, &collection, &id)
            .await
            .map_err(store_error)?;
        record
            .map(|r| serde_json::to_string(&r).map_err(|_| WitError::Failed("encode".into())))
            .transpose()
    }

    async fn put(
        &mut self,
        collection: String,
        id: String,
        body: String,
        opts: store::PutOptions,
    ) -> Result<(), WitError> {
        self.require(Service::Store)?;
        let class = data_class(opts.data_class);
        if class > self.env.manifest.permissions.data_class_max {
            return Err(WitError::Denied(
                "data class is stricter than the manifest's data_class_max".into(),
            ));
        }
        let body = parse_json(&body, "body")?;
        let put = PutOptions {
            data_class: class,
            private: opts.private,
            schema: opts.schema,
        };
        self.env
            .store
            .records()
            .put(&self.env.scope, &collection, &id, &body, put, self.env.now)
            .await
            .map_err(store_error)?;
        self.env
            .observer
            .record_changed(self.plugin(), &self.env.scope.subject);
        Ok(())
    }

    async fn delete(&mut self, collection: String, id: String) -> Result<bool, WitError> {
        self.require(Service::Store)?;
        let deleted = self
            .env
            .store
            .records()
            .delete(&self.env.scope, &collection, &id)
            .await
            .map_err(store_error)?;
        if deleted {
            self.env
                .observer
                .record_changed(self.plugin(), &self.env.scope.subject);
        }
        Ok(deleted)
    }

    async fn query(&mut self, collection: String, filter: String) -> Result<String, WitError> {
        self.require(Service::Store)?;
        let filter = Filter::from_json(&parse_json(&filter, "filter")?).map_err(store_error)?;
        let records = self
            .env
            .store
            .records()
            .query(&self.env.scope, &collection, &filter)
            .await
            .map_err(store_error)?;
        serde_json::to_string(&records).map_err(|_| WitError::Failed("encode".into()))
    }
}

impl bus::Host for State {
    async fn publish(
        &mut self,
        topic: String,
        payload: String,
        data_class: WitDataClass,
    ) -> Result<String, WitError> {
        self.require(Service::Bus)?;
        if !self.env.manifest.events.publishes.contains(&topic) {
            return Err(WitError::Denied(format!(
                "topic {topic} is not listed under publishes"
            )));
        }
        let class = data_class_checked(data_class)?;
        let payload = parse_json(&payload, "payload")?;
        if !payload.is_object() {
            return Err(WitError::Invalid("payload must be a JSON object".into()));
        }
        let topic = Topic::parse(topic).map_err(|_| WitError::Invalid("topic".into()))?;
        let id = ids::ulid(self.env.now)
            .and_then(|body| EventId::parse(format!("evt_{body}")).ok())
            .ok_or_else(|| WitError::Failed("could not make an event id".into()))?;
        let event = fa_core::Event::new(
            id.clone(),
            topic,
            self.env.scope.subject.clone(),
            self.plugin().clone(),
            class,
            self.env.now,
            payload,
        )
        .map_err(|_| WitError::Invalid("sensitive events are refused".into()))?;
        self.env.observer.published(&event);
        Ok(id.to_string())
    }
}

fn data_class_checked(c: WitDataClass) -> Result<DataClass, WitError> {
    let class = data_class(c);
    if class.is_sensitive() {
        return Err(WitError::Invalid(
            "events must not carry sensitive data; publish the fact, keep figures in records"
                .into(),
        ));
    }
    Ok(class)
}

impl tasks::Host for State {
    async fn upsert(&mut self, _task: String) -> Result<String, WitError> {
        self.require(Service::Tasks)?;
        Err(unavailable("tasks"))
    }
    async fn complete(&mut self, _id: String) -> Result<(), WitError> {
        self.require(Service::Tasks)?;
        Err(unavailable("tasks"))
    }
    async fn remove(&mut self, _id: String) -> Result<(), WitError> {
        self.require(Service::Tasks)?;
        Err(unavailable("tasks"))
    }
    async fn list(&mut self, _filter: String) -> Result<String, WitError> {
        self.require(Service::Tasks)?;
        Err(unavailable("tasks"))
    }
}

impl notify::Host for State {
    async fn send(
        &mut self,
        _severity: notify::Severity,
        _title: String,
        _body: String,
        _link: Option<String>,
        _data_class: WitDataClass,
    ) -> Result<(), WitError> {
        self.require(Service::Notify)?;
        Err(unavailable("notify"))
    }
}

impl State {
    fn require_decide(&self, kind: DecideKind, name: &str) -> Result<(), WitError> {
        self.require(Service::Decide)?;
        if self.env.manifest.permissions.decide.contains(&kind) {
            Ok(())
        } else {
            Err(denied(&format!("decide.{name}")))
        }
    }
}

impl decide::Host for State {
    async fn rules(&mut self, _table: String, _input: String) -> Result<String, WitError> {
        self.require_decide(DecideKind::Rules, "rules")?;
        Err(unavailable("decide.rules"))
    }
    async fn classify(
        &mut self,
        _question: String,
        _options: Vec<String>,
        _state: String,
        _data_class: WitDataClass,
    ) -> Result<String, WitError> {
        self.require_decide(DecideKind::Classify, "classify")?;
        Err(unavailable("decide.classify"))
    }
    async fn generate(
        &mut self,
        _prompt: String,
        _data_class: WitDataClass,
        _opts: String,
    ) -> Result<String, WitError> {
        self.require_decide(DecideKind::Generate, "generate")?;
        Err(unavailable("decide.generate"))
    }
    async fn research(
        &mut self,
        _question: String,
        data_class: WitDataClass,
        _opts: String,
    ) -> Result<String, WitError> {
        self.require_decide(DecideKind::Research, "research")?;
        if data_class == WitDataClass::Sensitive {
            return Err(WitError::Denied(
                "sensitive questions never leave the server".into(),
            ));
        }
        Err(unavailable("decide.research"))
    }
}

impl peer::Host for State {
    async fn summary(&mut self, plugin_id: String) -> Result<Option<String>, WitError> {
        self.require(Service::Peer)?;
        let listed = self
            .env
            .manifest
            .permissions
            .peers
            .iter()
            .any(|p| p.as_str() == plugin_id);
        if !listed {
            return Err(denied(&format!("peer {plugin_id}")));
        }
        Err(unavailable("peer"))
    }
}

impl web::Host for State {
    async fn fetch(&mut self, _req: web::Request) -> Result<web::Response, WitError> {
        self.require(Service::Web)?;
        Err(unavailable("web"))
    }
}

impl files::Host for State {
    async fn info(&mut self, _id: String) -> Result<Option<String>, WitError> {
        self.require(Service::Files)?;
        Err(unavailable("files"))
    }
    async fn text(&mut self, _id: String) -> Result<Option<String>, WitError> {
        self.require(Service::Files)?;
        Err(unavailable("files"))
    }
    async fn delete(&mut self, _id: String) -> Result<bool, WitError> {
        self.require(Service::Files)?;
        Err(unavailable("files"))
    }
}

impl log::Host for State {
    async fn info(&mut self, msg: String) {
        if let Some(line) = self.log_line(&msg) {
            tracing::info!(plugin = %self.plugin(), "{line}");
        }
    }
    async fn warn(&mut self, msg: String) {
        if let Some(line) = self.log_line(&msg) {
            tracing::warn!(plugin = %self.plugin(), "{line}");
        }
    }
}

impl State {
    /// A log line made safe to write: control characters replaced, length
    /// capped, and at most a fixed number of lines per call.
    fn log_line(&mut self, msg: &str) -> Option<String> {
        if self.env.log_lines_left == 0 {
            return None;
        }
        self.env.log_lines_left -= 1;
        let mut line: String = msg
            .chars()
            .map(|c| if c.is_control() { ' ' } else { c })
            .collect();
        if line.len() > MAX_LOG_LINE {
            let cut = (0..=MAX_LOG_LINE)
                .rev()
                .find(|&i| line.is_char_boundary(i))
                .unwrap_or(0);
            line.truncate(cut);
            line.push('…');
        }
        if self.env.log_lines_left == 0 {
            line.push_str(" (further lines from this call dropped)");
        }
        Some(line)
    }
}
