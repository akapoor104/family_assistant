//! The host side of each service a plugin imports.
//!
//! Every function first checks the manifest grants the service (else
//! `denied`). `store`, `log`, `bus`, `files`, and (when attached) `tasks` and
//! `notify` work, `decide` goes to the gateway when the observer has one, and
//! `peer` asks the observer (the server decides consent);
//! `web` answers `unavailable` until the package that builds it lands;
//! `decide.rules` reads the plugin version's own decision tables.

use fa_contract::{DecideKind, Service};
use fa_core::{DataClass, EventId, FileId, PluginId, Topic};
use fa_store::{Filter, PutOptions, StoreError};
use serde_json::Value;

use crate::bindings::family::assistant::{
    bus, decide, files, log, members, notify, packs, peer, store, tasks, types, web,
};
use crate::bindings::{WitDataClass, WitError};
use crate::ids;
use crate::state::State;
use crate::{NoticeError, NoticeSeverity, PeerError, PeerRequest, PluginNotice};

/// Largest plain-text file `files.text` returns, in bytes.
const MAX_FILE_TEXT: usize = 1024 * 1024;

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
        self.env.observer.publish(&event).await.map_err(|reason| {
            tracing::error!(plugin = %self.plugin(), reason, "event was not accepted by the bus");
            WitError::Failed("could not queue the event".into())
        })?;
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

impl State {
    /// The tasks service and who a task call is for, or `unavailable`.
    fn tasks_call(&self) -> Result<(fa_bus::Tasks, PluginId), WitError> {
        self.require(Service::Tasks)?;
        let tasks = self
            .env
            .observer
            .tasks()
            .ok_or_else(|| unavailable("tasks"))?;
        Ok((tasks, self.plugin().clone()))
    }
}

fn task_error(e: fa_bus::TaskError) -> WitError {
    use fa_bus::TaskError as E;
    match e {
        E::Invalid(reason) => WitError::Invalid(reason),
        E::Denied(reason) => WitError::Denied(reason),
        E::NotFound => WitError::Denied("task is not visible".into()),
        E::WrongState => WitError::Invalid("the task is not in a state this applies to".into()),
        other => {
            tracing::error!(error = %other, "task error in plugin call");
            WitError::Failed("task storage error".into())
        }
    }
}

macro_rules! task_source {
    ($self:ident, $plugin:ident) => {
        fa_bus::Source {
            source: $plugin.as_str(),
            owner: &$self.env.scope.subject,
            actor: $self.env.actor.as_ref(),
            max_class: $self.env.manifest.permissions.data_class_max,
        }
    };
}

impl tasks::Host for State {
    async fn upsert(&mut self, task: String) -> Result<String, WitError> {
        let (tasks, plugin) = self.tasks_call()?;
        let input = parse_json(&task, "task")?;
        let src = task_source!(self, plugin);
        let id = tasks
            .plugin_upsert(&src, &input, self.env.now)
            .await
            .map_err(task_error)?;
        Ok(id.to_string())
    }
    async fn complete(&mut self, id: String) -> Result<(), WitError> {
        let (tasks, plugin) = self.tasks_call()?;
        let src = task_source!(self, plugin);
        tasks
            .plugin_complete(&src, &id, self.env.now)
            .await
            .map_err(task_error)
    }
    async fn remove(&mut self, id: String) -> Result<(), WitError> {
        let (tasks, plugin) = self.tasks_call()?;
        let src = task_source!(self, plugin);
        tasks.plugin_remove(&src, &id).await.map_err(task_error)
    }
    async fn list(&mut self, filter: String) -> Result<String, WitError> {
        let (tasks, plugin) = self.tasks_call()?;
        let filter = parse_json(&filter, "filter")?;
        let src = task_source!(self, plugin);
        let rows = tasks.plugin_list(&src, &filter).await.map_err(task_error)?;
        serde_json::to_string(&rows).map_err(|_| WitError::Failed("encode".into()))
    }
}

/// Longest notification title, in characters.
const MAX_NOTICE_TITLE: usize = 200;
/// Longest notification body, in characters.
const MAX_NOTICE_BODY: usize = 2000;

impl notify::Host for State {
    async fn send(
        &mut self,
        severity: notify::Severity,
        title: String,
        body: String,
        link: Option<String>,
        wit_class: WitDataClass,
    ) -> Result<(), WitError> {
        self.require(Service::Notify)?;
        let class = data_class(wit_class);
        if class > self.env.manifest.permissions.data_class_max {
            return Err(WitError::Denied(
                "data class is stricter than the manifest's data_class_max".into(),
            ));
        }
        if title.trim().is_empty() || title.chars().count() > MAX_NOTICE_TITLE {
            return Err(WitError::Invalid(
                "title must be 1 to 200 characters".into(),
            ));
        }
        if body.chars().count() > MAX_NOTICE_BODY {
            return Err(WitError::Invalid(
                "body is longer than 2000 characters".into(),
            ));
        }
        let link = match link.filter(|l| !l.trim().is_empty()) {
            None => None,
            Some(text) => {
                let value = parse_json(&text, "link")?;
                let own = value.get("plugin").and_then(Value::as_str)
                    == Some(self.plugin().as_str())
                    && value.get("view").is_some_and(Value::is_string);
                if !own {
                    return Err(WitError::Invalid(
                        "link must name a view of this plugin".into(),
                    ));
                }
                Some(value)
            }
        };
        let notice = PluginNotice {
            plugin: self.plugin().clone(),
            family: self.env.manifest.family.clone(),
            subject: self.env.scope.subject.clone(),
            severity: match severity {
                notify::Severity::Info => NoticeSeverity::Info,
                notify::Severity::ActionNeeded => NoticeSeverity::ActionNeeded,
                notify::Severity::Urgent => NoticeSeverity::Urgent,
            },
            title,
            body,
            link,
            data_class: class,
        };
        match self.env.observer.notify(&notice).await {
            Ok(()) => Ok(()),
            Err(NoticeError::Unavailable) => Err(unavailable("notify")),
            Err(NoticeError::Failed(reason)) => Err(WitError::Failed(reason)),
        }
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

    /// A `decide` call's data class must not be stricter than the manifest
    /// says the plugin may handle.
    fn require_decide_class(&self, class: DataClass) -> Result<(), WitError> {
        if class > self.env.manifest.permissions.data_class_max {
            return Err(WitError::Denied(
                "data class is stricter than the manifest's data_class_max".into(),
            ));
        }
        Ok(())
    }

    /// The gateway and the request for a `generate` or `research` call from
    /// this plugin and subject. Sync, so no borrow of the state is held across
    /// the await that queues it.
    fn decide_request(
        &self,
        kind: fa_store::JobKind,
        prompt: String,
        class: DataClass,
        opts: &str,
    ) -> Result<(fa_gateway::Gateway, fa_gateway::NewRequest), WitError> {
        let options = fa_gateway::DecideOptions::parse(opts)
            .map_err(|reason| WitError::Invalid(reason.to_owned()))?;
        if prompt.trim().is_empty() || prompt.chars().count() > fa_gateway::MAX_TEXT_CHARS {
            return Err(WitError::Invalid(
                "the text must be 1 to 20000 characters".into(),
            ));
        }
        let gateway = self
            .env
            .observer
            .gateway()
            .ok_or_else(|| unavailable("decide"))?;
        let viewer = match &self.env.viewer {
            crate::Viewer::Member { id, .. } => Some(id.clone()),
            crate::Viewer::System | crate::Viewer::Display { .. } => None,
        };
        Ok((
            gateway,
            fa_gateway::NewRequest {
                plugin: self.plugin().clone(),
                subject: self.env.scope.subject.clone(),
                viewer,
                kind,
                data_class: class,
                options,
                prompt,
            },
        ))
    }
}

/// Queues the request and returns its id.
async fn enqueue(
    gateway: fa_gateway::Gateway,
    request: fa_gateway::NewRequest,
) -> Result<String, WitError> {
    gateway
        .enqueue(request)
        .await
        .map(|id| id.to_string())
        .map_err(|e| match e {
            fa_gateway::GatewayError::Invalid(reason) => WitError::Invalid(reason.to_owned()),
            other => {
                tracing::error!(error = %other, "could not queue a decide request");
                WitError::Failed("could not queue the request".into())
            }
        })
}

/// Checks a `classify` call's question, options and state.
fn check_classify(question: &str, options: &[String], state: &str) -> Result<(), WitError> {
    use fa_gateway::{MAX_OPTION_CHARS, MAX_OPTIONS, MAX_TEXT_CHARS};
    if question.trim().is_empty() || question.chars().count() > MAX_TEXT_CHARS {
        return Err(WitError::Invalid(
            "question must be 1 to 20000 characters".into(),
        ));
    }
    if options.is_empty() || options.len() > MAX_OPTIONS {
        return Err(WitError::Invalid(
            "options must list 1 to 50 choices".into(),
        ));
    }
    for (i, option) in options.iter().enumerate() {
        if option.trim().is_empty() || option.chars().count() > MAX_OPTION_CHARS {
            return Err(WitError::Invalid(
                "each option must be 1 to 200 characters".into(),
            ));
        }
        if options[..i].contains(option) {
            return Err(WitError::Invalid("options must be different".into()));
        }
    }
    if state.chars().count() > MAX_TEXT_CHARS {
        return Err(WitError::Invalid(
            "state is longer than 20000 characters".into(),
        ));
    }
    if serde_json::from_str::<Value>(state).is_err() {
        return Err(WitError::Invalid("state is not valid JSON".into()));
    }
    Ok(())
}

/// A rules failure as the plugin sees it.
fn rules_error(e: fa_gateway::RulesError) -> WitError {
    use fa_gateway::RulesError;
    match e {
        RulesError::Unavailable => unavailable("decide.rules"),
        RulesError::Invalid(reason) => WitError::Invalid(reason),
        RulesError::TooLarge(what) => WitError::Invalid(format!("{what} is too large")),
        RulesError::TooSlow => WitError::Failed("the table took too long".into()),
    }
}

impl decide::Host for State {
    async fn rules(&mut self, table: String, input: String) -> Result<String, WitError> {
        self.require_decide(DecideKind::Rules, "rules")?;
        // Rules are pure and free, so the host evaluates them itself instead
        // of going through the gateway: they also work in the scenario runner
        // and `fa-cli plugin test`, which have no gateway (DECISIONS 374).
        let input = fa_gateway::rules::parse_input(&input).map_err(rules_error)?;
        let answer = self
            .env
            .tables
            .get(&table)
            .and_then(|t| t.evaluate(&input))
            .map_err(rules_error)?;
        serde_json::to_string(&answer)
            .map_err(|_| WitError::Failed("could not encode the answer".into()))
    }
    async fn classify(
        &mut self,
        question: String,
        options: Vec<String>,
        state: String,
        label: WitDataClass,
    ) -> Result<String, WitError> {
        self.require_decide(DecideKind::Classify, "classify")?;
        let class = data_class(label);
        self.require_decide_class(class)?;
        check_classify(&question, &options, &state)?;
        let gateway = self
            .env
            .observer
            .gateway()
            .ok_or_else(|| unavailable("decide.classify"))?;
        gateway
            .classify(self.plugin(), &question, &options, &state, class)
            .await
            .map_err(|_| unavailable("decide.classify"))
    }
    async fn generate(
        &mut self,
        prompt: String,
        label: WitDataClass,
        opts: String,
    ) -> Result<String, WitError> {
        self.require_decide(DecideKind::Generate, "generate")?;
        let class = data_class(label);
        self.require_decide_class(class)?;
        let (gateway, request) =
            self.decide_request(fa_store::JobKind::Generate, prompt, class, &opts)?;
        enqueue(gateway, request).await
    }
    async fn research(
        &mut self,
        question: String,
        label: WitDataClass,
        opts: String,
    ) -> Result<String, WitError> {
        self.require_decide(DecideKind::Research, "research")?;
        if label == WitDataClass::Sensitive {
            return Err(WitError::Denied(
                "sensitive questions never leave the server".into(),
            ));
        }
        let class = data_class(label);
        self.require_decide_class(class)?;
        let (gateway, request) =
            self.decide_request(fa_store::JobKind::Research, question, class, &opts)?;
        enqueue(gateway, request).await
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
        if self.env.in_peer {
            return Err(WitError::Unavailable(
                "peer summaries cannot ask for peers".into(),
            ));
        }
        let peer =
            PluginId::parse(&plugin_id).map_err(|_| WitError::Invalid("not a plugin id".into()))?;
        let request = PeerRequest {
            caller: self.plugin().clone(),
            peer,
            subject: self.env.scope.subject.clone(),
            viewer: self.env.viewer.clone(),
            now: self.env.now,
            timezone: self.env.timezone.clone(),
        };
        match self.env.observer.peer_summary(&request).await {
            Ok(card) => card
                .map(|c| serde_json::to_string(&c).map_err(|_| WitError::Failed("encode".into())))
                .transpose(),
            Err(PeerError::Unavailable) => Err(unavailable("peer")),
        }
    }
}

impl web::Host for State {
    async fn fetch(&mut self, _req: web::Request) -> Result<web::Response, WitError> {
        self.require(Service::Web)?;
        Err(unavailable("web"))
    }
}

impl State {
    /// The file if it belongs to this plugin and subject; others are
    /// answered as absent.
    async fn own_file(&mut self, id: &str) -> Result<Option<fa_store::StoredFile>, WitError> {
        self.require(Service::Files)?;
        let Ok(id) = FileId::parse(id) else {
            return Err(WitError::Invalid("not a file id".into()));
        };
        self.env
            .store
            .files()
            .get_in(self.plugin(), &self.env.scope.subject, &id)
            .await
            .map_err(store_error)
    }
}

impl files::Host for State {
    async fn info(&mut self, id: String) -> Result<Option<String>, WitError> {
        Ok(self.own_file(&id).await?.map(|f| f.to_ref().to_string()))
    }

    async fn text(&mut self, id: String) -> Result<Option<String>, WitError> {
        let Some(file) = self.own_file(&id).await? else {
            return Ok(None);
        };
        if file.media_type != "text/plain" || file.size > MAX_FILE_TEXT as u64 {
            return Ok(None);
        }
        let Some(bytes) = self
            .env
            .store
            .files()
            .read(&file)
            .await
            .map_err(store_error)?
        else {
            return Ok(None);
        };
        let text = bytes.strip_prefix(b"\xEF\xBB\xBF").unwrap_or(&bytes);
        Ok(std::str::from_utf8(text).ok().map(str::to_owned))
    }

    async fn delete(&mut self, id: String) -> Result<bool, WitError> {
        let Some(file) = self.own_file(&id).await? else {
            return Ok(false);
        };
        self.env
            .store
            .files()
            .delete(&file.id)
            .await
            .map_err(store_error)
    }
}

/// The `reviewed_by` that packs shipped before `null` was allowed used for
/// "no one has checked this yet".
const UNREVIEWED_PLACEHOLDER: &str = "m_unreviewed";

impl packs::Host for State {
    async fn get(&mut self, name: String) -> Result<String, WitError> {
        let text = self.env.tables.read_text(&name).map_err(|e| match e {
            fa_gateway::RulesError::Invalid(m) => WitError::Invalid(m),
            other => WitError::Invalid(other.to_string()),
        })?;
        let mut pack = parse_json(&text, "the pack")?;
        if pack.get("format").and_then(Value::as_str) != Some("family-assistant/data-pack") {
            return Err(WitError::Invalid(format!("{name} is not a data pack")));
        }
        fa_contract::validate(fa_contract::Schema::DataPack, &pack)
            .map_err(|e| WitError::Invalid(format!("pack {name}: {e}")))?;
        let reviewed = pack
            .get("reviewed_by")
            .and_then(Value::as_str)
            .is_some_and(|who| who != UNREVIEWED_PLACEHOLDER);
        pack["reviewed"] = Value::Bool(reviewed);
        Ok(pack.to_string())
    }
}

impl members::Host for State {
    async fn list(&mut self) -> Result<String, WitError> {
        self.require(Service::Members)?;
        let store = &self.env.store;
        let mut ids: Vec<fa_core::MemberId> = Vec::new();
        match &self.env.scope.subject {
            fa_core::Subject::Household(h) => {
                ids.extend(store.households().members(h).await.map_err(store_error)?);
            }
            fa_core::Subject::Member(m) => {
                ids.push(m.clone());
                ids.extend(
                    store
                        .relations()
                        .guardians_of(m)
                        .await
                        .map_err(store_error)?,
                );
                for h in store
                    .relations()
                    .households_of(m)
                    .await
                    .map_err(store_error)?
                {
                    ids.extend(store.households().members(&h).await.map_err(store_error)?);
                }
            }
        }
        ids.sort();
        ids.dedup();
        let mut out = Vec::new();
        for id in ids {
            let Some(m) = store.members().get(&id).await.map_err(store_error)? else {
                continue;
            };
            let guardians = store
                .relations()
                .guardians_of(&id)
                .await
                .map_err(store_error)?;
            // Names and family links only: never an email, a birth year or
            // anything about sign-in.
            out.push(serde_json::json!({
                "id": m.id,
                "name": m.name,
                "role": m.role,
                "generation": m.generation.map(fa_store::Generation::as_str),
                "guardians": guardians,
            }));
        }
        Ok(Value::Array(out).to_string())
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
