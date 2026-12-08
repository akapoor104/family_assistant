//! The flows a plugin gets: interview, manual edit, import, and versions.
//!
//! [`SummaryFiles`] answers `render` and `action` calls for a fixed set of
//! view and action names (documented on [`SummaryFiles::view_ids`] and
//! [`SummaryFiles::action_names`]) and returns `None` for any other name, so
//! a plugin can try it first and fall through to its own screens.

use std::collections::BTreeSet;

use serde_json::{Map, Value, json};

use super::financial::{self, FinancialFile};
use super::health::{self, HealthFile};
use super::import::{self, Imported, Refusal};
use super::screens::{Step, StepProblem, with_values};
use super::{
    COLLECTION, DRAFTS, Envelope, Host, Kind, RECORD_SCHEMA, Source, Stored, SummaryFile,
    VersionInfo, Wit, check, record_id, version_of,
};
use crate::{Ctx, Error, Filter, Put, Result, ui};

/// A person the household interview asks about: a member id and the name to
/// show for them. The label is only ever shown to the member; it is never
/// stored in the file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Person {
    /// Member id, `m_...`.
    pub member: String,
    /// What to call them on screen ("You", "Your partner").
    pub label: String,
}

impl Person {
    /// A person with a display label.
    pub fn new(member: impl Into<String>, label: impl Into<String>) -> Self {
        Self {
            member: member.into(),
            label: label.into(),
        }
    }
}

/// A paused interview.
#[derive(Debug, Clone, PartialEq)]
pub struct Draft {
    /// The step to resume at.
    pub step: String,
    /// Answers so far, by field name.
    pub values: Map<String, Value>,
}

/// The summary-file flows of one kind for one plugin call.
#[derive(Debug, Clone)]
pub struct SummaryFiles<H: Host = Wit> {
    kind: Kind,
    people: Vec<Person>,
    host: H,
}

impl SummaryFiles<Wit> {
    /// The household's financial summary. `people` are the household members
    /// the interview asks about (at most four); when empty, the viewer alone
    /// is asked about. Contract 0.1 gives a plugin no list of household
    /// members, so the plugin supplies it (DECISIONS 477).
    #[must_use]
    pub fn financial(people: Vec<Person>) -> Self {
        Self::with_host(Kind::Financial, people, Wit)
    }

    /// A member's health summary. The subject of the call is the member.
    #[must_use]
    pub fn health() -> Self {
        Self::with_host(Kind::Health, Vec::new(), Wit)
    }
}

impl<H: Host> SummaryFiles<H> {
    /// The same with another host, for tests.
    #[must_use]
    pub fn with_host(kind: Kind, people: Vec<Person>, host: H) -> Self {
        Self { kind, people, host }
    }

    /// The kind.
    #[must_use]
    pub fn kind(&self) -> Kind {
        self.kind
    }

    fn name(&self, suffix: &str) -> String {
        format!("{}_{suffix}", self.kind.as_str())
    }

    /// The view ids this answers, to declare in the plugin's manifest:
    /// `<kind>_interview`, `<kind>_edit`, `<kind>_import`, `<kind>_versions`
    /// and `<kind>_version` (params `{ "version": n }`). `_interview` accepts
    /// `{ "restart": true }` to start again from the latest version.
    #[must_use]
    pub fn view_ids(&self) -> Vec<String> {
        ["interview", "edit", "import", "versions", "version"]
            .iter()
            .map(|s| self.name(s))
            .collect()
    }

    /// The action names this answers: `<kind>_save_step`, `<kind>_finish`,
    /// `<kind>_edit_save`, `<kind>_import_read`, `<kind>_import_save`,
    /// `<kind>_import_cancel` and `<kind>_discard_draft`.
    #[must_use]
    pub fn action_names(&self) -> Vec<String> {
        [
            "save_step",
            "finish",
            "edit_save",
            "import_read",
            "import_save",
            "import_cancel",
            "discard_draft",
        ]
        .iter()
        .map(|s| self.name(s))
        .collect()
    }

    // ---- reading versions -------------------------------------------------

    /// Every saved version, oldest first.
    pub fn list(&self) -> Result<Vec<VersionInfo>> {
        let records = self.host.query(
            COLLECTION,
            &Filter::new().eq("kind", self.kind.as_str()).limit(1000),
        )?;
        let mut out: Vec<VersionInfo> = records
            .iter()
            .filter_map(|r| {
                Some(VersionInfo {
                    version: version_of(self.kind, &r.id)?,
                    as_of: r.str("as_of").to_owned(),
                    source: Source::parse(r.str("source"))?,
                })
            })
            .collect();
        out.sort_by_key(|v| v.version);
        Ok(out)
    }

    /// One saved version.
    pub fn get(&self, version: u32) -> Result<Option<Stored<SummaryFile>>> {
        let Some(record) = self.host.get(COLLECTION, &record_id(self.kind, version))? else {
            return Ok(None);
        };
        match SummaryFile::from_value(&record.body) {
            Some(file) if file.kind() == self.kind => Ok(Some(Stored { version, file })),
            _ => Err(Error::failed("a stored summary file cannot be read")),
        }
    }

    /// The newest saved version.
    pub fn latest(&self) -> Result<Option<Stored<SummaryFile>>> {
        match self.list()?.last() {
            Some(v) => self.get(v.version),
            None => Ok(None),
        }
    }

    /// The newest financial file.
    pub fn latest_financial(&self) -> Result<Option<Stored<FinancialFile>>> {
        Ok(self.latest()?.and_then(|s| {
            s.file.into_financial().map(|file| Stored {
                version: s.version,
                file,
            })
        }))
    }

    /// The newest health file.
    pub fn latest_health(&self) -> Result<Option<Stored<HealthFile>>> {
        Ok(self.latest()?.and_then(|s| {
            s.file.into_health().map(|file| Stored {
                version: s.version,
                file,
            })
        }))
    }

    /// A financial file by version.
    pub fn get_financial(&self, version: u32) -> Result<Option<Stored<FinancialFile>>> {
        Ok(self.get(version)?.and_then(|s| {
            s.file.into_financial().map(|file| Stored {
                version: s.version,
                file,
            })
        }))
    }

    /// A health file by version.
    pub fn get_health(&self, version: u32) -> Result<Option<Stored<HealthFile>>> {
        Ok(self.get(version)?.and_then(|s| {
            s.file.into_health().map(|file| Stored {
                version: s.version,
                file,
            })
        }))
    }

    /// Checks `file` and saves it as the next version: a `sensitive`,
    /// private record. The file's owner must be the call's subject. Returns
    /// the new version number. The error never says what was wrong with the
    /// content.
    pub fn save(&self, cx: &Ctx, file: &SummaryFile) -> Result<u32> {
        if file.kind() != self.kind || !file.validate_for(&cx.subject, cx.today()).is_empty() {
            return Err(Error::invalid("the summary file is not valid"));
        }
        let next = self.list()?.last().map_or(1, |v| v.version + 1);
        self.host.put(
            COLLECTION,
            &record_id(self.kind, next),
            &file.to_value(),
            Put::sensitive().private().schema(RECORD_SCHEMA),
        )?;
        Ok(next)
    }

    // ---- drafts -----------------------------------------------------------

    /// The paused interview, if there is one.
    pub fn draft(&self) -> Result<Option<Draft>> {
        let Some(record) = self.host.get(DRAFTS, self.kind.as_str())? else {
            return Ok(None);
        };
        let values = record
            .body
            .get("values")
            .and_then(Value::as_object)
            .cloned();
        let step = record.str("step").to_owned();
        Ok(values.map(|values| Draft { step, values }))
    }

    fn store_draft(&self, cx: &Ctx, step: &str, values: &Map<String, Value>) -> Result<()> {
        self.host.put(
            DRAFTS,
            self.kind.as_str(),
            &json!({ "kind": self.kind.as_str(), "step": step, "values": values, "saved_at": cx.now }),
            Put::sensitive().private().schema(RECORD_SCHEMA),
        )
    }

    // ---- steps and answers ------------------------------------------------

    fn people_for(&self, cx: &Ctx) -> Vec<Person> {
        if !self.people.is_empty() {
            self.people.clone()
        } else if check::is_member_id(&cx.viewer) {
            vec![Person::new(&cx.viewer, "You")]
        } else {
            Vec::new()
        }
    }

    fn steps(&self, cx: &Ctx) -> Vec<Step> {
        match self.kind {
            Kind::Financial => financial::steps(&self.people_for(cx), &cx.subject),
            Kind::Health => health::steps(!cx.is_own()),
        }
    }

    fn require_owner(&self, cx: &Ctx) -> Result<()> {
        if self.kind.owns(&cx.subject) {
            Ok(())
        } else {
            Err(Error::invalid("this summary needs a different subject"))
        }
    }

    /// The answers that would reproduce `file`, and whether every entry of
    /// it fits the interview.
    fn answers_of(&self, cx: &Ctx, file: &SummaryFile) -> (Map<String, Value>, bool) {
        match file {
            SummaryFile::Financial(f) => {
                let people = self.people_for(cx);
                (
                    financial::answers(&f.data, &people),
                    f.data.fits_interview(&people),
                )
            }
            SummaryFile::Health(f) => (health::answers(&f.data), f.data.fits_interview()),
        }
    }

    fn build(
        &self,
        cx: &Ctx,
        answers: &Map<String, Value>,
        source: Source,
    ) -> std::result::Result<SummaryFile, Vec<StepProblem>> {
        let first = self
            .steps(cx)
            .first()
            .map(|s| s.id.clone())
            .unwrap_or_default();
        let file = match self.kind {
            Kind::Financial => {
                let data = financial::build(answers, &self.people_for(cx), &cx.subject)?;
                let members = data.people.iter().map(|p| p.member.clone()).collect();
                SummaryFile::Financial(Envelope::new(
                    self.kind,
                    cx.today(),
                    &cx.subject,
                    source,
                    members,
                    data,
                ))
            }
            Kind::Health => {
                let data = health::build(answers, &cx.subject)?;
                SummaryFile::Health(Envelope::new(
                    self.kind,
                    cx.today(),
                    &cx.subject,
                    source,
                    vec![cx.subject.clone()],
                    data,
                ))
            }
        };
        if file.validate_for(&cx.subject, cx.today()).is_empty() {
            Ok(file)
        } else {
            Err(vec![StepProblem::new(
                first,
                "Some answers need another look.",
            )])
        }
    }

    fn filter_answers(&self, cx: &Ctx, from: &Value) -> Map<String, Value> {
        let names: BTreeSet<String> = self.steps(cx).iter().flat_map(Step::field_names).collect();
        from.as_object()
            .map(|m| {
                m.iter()
                    .filter(|(k, v)| names.contains(*k) && keep(v))
                    .map(|(k, v)| (k.clone(), v.clone()))
                    .collect()
            })
            .unwrap_or_default()
    }

    // ---- render -----------------------------------------------------------

    /// A screen for one of this kind's views, or `None` when `view` is not
    /// one of [`SummaryFiles::view_ids`].
    pub fn render(&self, cx: &Ctx, view: &str, params: &Value) -> Result<Option<Value>> {
        let Some(suffix) = view
            .strip_prefix(self.kind.as_str())
            .and_then(|s| s.strip_prefix('_'))
        else {
            return Ok(None);
        };
        let page = match suffix {
            "interview" => self.interview_page(
                cx,
                params.get("restart").and_then(Value::as_bool) == Some(true),
            )?,
            "edit" => self.edit_page(cx)?,
            "import" => import::upload_page(self.kind, &self.name("import_read")),
            "versions" => self.versions_page(cx)?,
            "version" => self.version_page(params)?,
            _ => return Ok(None),
        };
        Ok(Some(page))
    }

    fn title(&self) -> String {
        match self.kind {
            Kind::Financial => "Your financial summary".to_owned(),
            Kind::Health => "Your health summary".to_owned(),
        }
    }

    fn private_note(&self) -> Value {
        ui::callout(
            "info",
            "This stays on this server, stored encrypted. It is never sent to an AI service or shared with anyone else.",
        )
    }

    fn interview_component(
        &self,
        steps: &[Step],
        values: &Map<String, Value>,
        start: Option<&str>,
    ) -> Value {
        let mut c = json!({
            "type": "interview",
            "title": self.title(),
            "action": self.name("finish"),
            "save_action": self.name("save_step"),
            "values": values,
            "steps": steps.iter().map(Step::to_json).collect::<Vec<_>>(),
        });
        if let Some(start) = start {
            c["start_step"] = json!(start);
        }
        c
    }

    fn interview_page(&self, cx: &Ctx, restart: bool) -> Result<Value> {
        self.require_owner(cx)?;
        let steps = self.steps(cx);
        let mut children = vec![self.private_note()];
        let mut values = Map::new();
        let mut start = None;
        let draft = if restart { None } else { self.draft()? };
        let mut resumed = false;
        if let Some(d) = draft {
            values = d.values;
            start = Some(d.step);
            resumed = true;
        } else if let Some(latest) = self.latest()? {
            let (answers, fits) = self.answers_of(cx, &latest.file);
            if fits {
                values = answers;
                children.push(ui::callout(
                    "tip",
                    &format!(
                        "Your answers from version {} are filled in. Change what is different; saving makes a new version.",
                        latest.version
                    ),
                ));
            } else {
                children.push(ui::callout(
                    "warning",
                    "The saved version has more entries than this interview holds, so it starts empty. The saved version is kept.",
                ));
            }
        }
        children.push(self.interview_component(&steps, &values, start.as_deref()));
        if resumed {
            children.push(ui::action_button(
                "Start again",
                &self.name("discard_draft"),
                json!({}),
            ));
        }
        Ok(page_with(
            &self.title(),
            children,
            &steps_simple(&self.kind),
        ))
    }

    fn retry_page(
        &self,
        cx: &Ctx,
        answers: &Map<String, Value>,
        problems: &[StepProblem],
    ) -> Value {
        let steps = self.steps(cx);
        let mut seen = BTreeSet::new();
        let mut children: Vec<Value> = problems
            .iter()
            .filter(|p| seen.insert(p.message))
            .map(|p| ui::callout("warning", p.message))
            .collect();
        let start = problems
            .first()
            .map(|p| p.step.as_str())
            .filter(|s| steps.iter().any(|st| st.id == *s));
        children.push(self.interview_component(&steps, answers, start));
        ui::page(&self.title(), children)
    }

    fn edit_page(&self, cx: &Ctx) -> Result<Value> {
        self.require_owner(cx)?;
        let title = format!("Edit the {} summary", self.kind.label());
        let Some(latest) = self.latest()? else {
            return Ok(ui::page(
                &title,
                vec![ui::empty(
                    "Nothing to edit yet",
                    Some(ui::view_button(
                        "Start the interview",
                        &self.name("interview"),
                        json!({}),
                    )),
                )],
            ));
        };
        let (answers, fits) = self.answers_of(cx, &latest.file);
        if !fits {
            return Ok(ui::page(
                &title,
                vec![
                    ui::callout(
                        "warning",
                        "This version has more entries than the form holds. Import a new file to change it.",
                    ),
                    ui::view_button("Import a file", &self.name("import"), json!({})),
                ],
            ));
        }
        let mut children = vec![
            self.private_note(),
            ui::callout(
                "info",
                &format!(
                    "Each part saves on its own and makes a new version, starting from version {}.",
                    latest.version
                ),
            ),
        ];
        for step in self.steps(cx) {
            let form = ui::with(
                ui::form(
                    &self.name("edit_save"),
                    "Save this part",
                    with_values(&step.fields, &answers),
                ),
                json!({ "payload": { "step": step.id } }),
            );
            children.push(ui::card(Some(&step.title), ui::Status::None, vec![form]));
        }
        Ok(ui::page(&title, children))
    }

    fn versions_page(&self, cx: &Ctx) -> Result<Value> {
        self.require_owner(cx)?;
        let versions = self.list()?;
        let title = format!("{} summary over time", capital(self.kind.label()));
        let mut children = Vec::new();
        if versions.is_empty() {
            children.push(ui::empty(
                "No summary yet",
                Some(ui::view_button(
                    "Start the interview",
                    &self.name("interview"),
                    json!({}),
                )),
            ));
        } else {
            let items: Vec<Value> = versions
                .iter()
                .filter(|v| check::is_date(&v.as_of))
                .map(|v| {
                    json!({
                        "date": v.as_of,
                        "title": format!("Version {}", v.version),
                        "note": v.source.label(),
                        "done": true,
                    })
                })
                .collect();
            children.push(json!({ "type": "timeline", "items": items }));
            let open: Vec<Value> = versions
                .iter()
                .rev()
                .map(|v| {
                    ui::with(
                        ui::item(
                            &format!("v{}", v.version),
                            &format!("Version {}", v.version),
                        ),
                        json!({
                            "subtitle": format!("As of {}. {}", v.as_of, v.source.label()),
                            "view": self.name("version"),
                            "params": { "version": v.version },
                        }),
                    )
                })
                .collect();
            children.push(ui::section("Open a version", vec![ui::list(open, "None")]));
        }
        children.push(ui::view_button(
            "Update with the interview",
            &self.name("interview"),
            json!({ "restart": true }),
        ));
        children.push(ui::view_button(
            "Edit by hand",
            &self.name("edit"),
            json!({}),
        ));
        children.push(ui::view_button(
            "Import a file",
            &self.name("import"),
            json!({}),
        ));
        Ok(ui::page(&title, children))
    }

    fn version_page(&self, params: &Value) -> Result<Value> {
        let n = params
            .get("version")
            .and_then(Value::as_u64)
            .and_then(|n| u32::try_from(n).ok())
            .ok_or_else(|| Error::invalid("a version number is needed"))?;
        let title = format!("Version {n}");
        let Some(stored) = self.get(n)? else {
            return Ok(ui::page(
                &title,
                vec![
                    ui::empty("That version does not exist", None),
                    ui::view_button("Back", &self.name("versions"), json!({})),
                ],
            ));
        };
        let mut children = vec![ui::section(
            "The file",
            vec![
                ui::stat("As of", stored.file.as_of()),
                ui::stat("Made by", stored.file.source().label()),
            ],
        )];
        let preview = match &stored.file {
            SummaryFile::Financial(f) => f.data.preview(),
            SummaryFile::Health(f) => f.data.preview(),
        };
        for s in preview {
            children.push(ui::section(s.title, vec![s.to_component()]));
        }
        children.push(ui::view_button("Back", &self.name("versions"), json!({})));
        Ok(ui::page(&title, children))
    }

    // ---- actions ----------------------------------------------------------

    /// Runs one of this kind's actions, or returns `None` when `name` is not
    /// one of [`SummaryFiles::action_names`].
    pub fn action(&self, cx: &Ctx, name: &str, payload: &Value) -> Result<Option<Value>> {
        let Some(suffix) = name
            .strip_prefix(self.kind.as_str())
            .and_then(|s| s.strip_prefix('_'))
        else {
            return Ok(None);
        };
        self.require_owner(cx)?;
        let result = match suffix {
            "save_step" => self.save_step(cx, payload)?,
            "finish" => self.finish(cx, payload)?,
            "edit_save" => self.edit_save(cx, payload)?,
            "import_read" => self.import_read(cx, payload)?,
            "import_save" => self.import_save(cx, payload)?,
            "import_cancel" => self.import_cancel(payload)?,
            "discard_draft" => {
                self.host.delete(DRAFTS, self.kind.as_str())?;
                ui::done_then(
                    "Starting again.",
                    &self.name("interview"),
                    json!({ "restart": true }),
                )
            }
            _ => return Ok(None),
        };
        Ok(Some(result))
    }

    fn save_step(&self, cx: &Ctx, payload: &Value) -> Result<Value> {
        let steps = self.steps(cx);
        let step = payload.get("step").and_then(Value::as_str).unwrap_or("");
        let Some(i) = steps.iter().position(|s| s.id == step) else {
            return Err(Error::invalid("unknown step"));
        };
        let values = self.filter_answers(cx, payload.get("values").unwrap_or(&Value::Null));
        let resume = steps.get(i + 1).map_or(step, |s| s.id.as_str());
        self.store_draft(cx, resume, &values)?;
        Ok(ui::done("Saved. You can come back to this later."))
    }

    fn finish(&self, cx: &Ctx, payload: &Value) -> Result<Value> {
        let answers = self.filter_answers(cx, payload);
        match self.build(cx, &answers, Source::Interview) {
            Ok(file) => {
                let n = self.save(cx, &file)?;
                self.host.delete(DRAFTS, self.kind.as_str())?;
                Ok(ui::done_then(
                    &format!("Saved as version {n}."),
                    &self.name("versions"),
                    json!({}),
                ))
            }
            Err(problems) => Ok(self.retry_page(cx, &answers, &problems)),
        }
    }

    fn edit_save(&self, cx: &Ctx, payload: &Value) -> Result<Value> {
        let steps = self.steps(cx);
        let step_id = payload.get("step").and_then(Value::as_str).unwrap_or("");
        let Some(step) = steps.iter().find(|s| s.id == step_id) else {
            return Err(Error::invalid("unknown step"));
        };
        let Some(latest) = self.latest()? else {
            return Err(Error::invalid("there is nothing to edit yet"));
        };
        let (mut answers, fits) = self.answers_of(cx, &latest.file);
        if !fits {
            return Err(Error::invalid("this version cannot be edited by hand"));
        }
        let own = step.field_names();
        answers.retain(|k, _| !own.contains(k));
        let sent = self.filter_answers(cx, payload);
        answers.extend(sent.into_iter().filter(|(k, _)| own.contains(k)));
        match self.build(cx, &answers, Source::Manual) {
            Ok(file) => {
                let n = self.save(cx, &file)?;
                Ok(ui::done_then(
                    &format!("Saved as version {n}."),
                    &self.name("versions"),
                    json!({}),
                ))
            }
            Err(problems) => {
                let mut children: Vec<Value> = problems
                    .iter()
                    .map(|p| ui::callout("warning", p.message))
                    .collect();
                children.push(ui::view_button(
                    "Back to the form",
                    &self.name("edit"),
                    json!({}),
                ));
                Ok(ui::page("Not saved", children))
            }
        }
    }

    fn file_id(payload: &Value) -> Option<String> {
        let id = match payload.get("file")? {
            Value::String(s) => s.as_str(),
            Value::Object(o) => o.get("id")?.as_str()?,
            _ => return None,
        };
        check::is_file_id(id).then(|| id.to_owned())
    }

    /// Reads the uploaded file: the text and what was made of it. A file
    /// that is refused is deleted.
    fn read_upload(&self, cx: &Ctx, id: &str) -> Result<Imported> {
        let imported = match self.host.file_text(id)? {
            Some(text) => import::parse(self.kind, &text, &cx.subject, cx.today()),
            None => Imported {
                file: None,
                sections: Vec::new(),
                refusal: Some(Refusal::Unreadable),
            },
        };
        if imported.file.is_none() {
            self.host.file_delete(id)?;
        }
        Ok(imported)
    }

    fn import_read(&self, cx: &Ctx, payload: &Value) -> Result<Value> {
        let Some(id) = Self::file_id(payload) else {
            return Err(Error::invalid("a file is needed"));
        };
        let imported = self.read_upload(cx, &id)?;
        Ok(match &imported.file {
            Some(file) => import::preview_page(
                self.kind,
                file,
                &imported,
                &id,
                &self.name("import_save"),
                &self.name("import_cancel"),
            ),
            None => import::refusal_page(self.kind, &imported, &self.name("import")),
        })
    }

    fn import_save(&self, cx: &Ctx, payload: &Value) -> Result<Value> {
        let Some(id) = Self::file_id(payload) else {
            return Err(Error::invalid("a file is needed"));
        };
        let imported = self.read_upload(cx, &id)?;
        let Some(file) = imported.file.clone() else {
            return Ok(import::refusal_page(
                self.kind,
                &imported,
                &self.name("import"),
            ));
        };
        let n = self.save(cx, &file)?;
        self.host.file_delete(&id)?;
        Ok(ui::done_then(
            &format!("Saved as version {n}."),
            &self.name("versions"),
            json!({}),
        ))
    }

    fn import_cancel(&self, payload: &Value) -> Result<Value> {
        if let Some(id) = Self::file_id(payload) {
            self.host.file_delete(&id)?;
        }
        Ok(ui::done_then(
            "Nothing was saved.",
            &self.name("versions"),
            json!({}),
        ))
    }
}

/// Answers worth keeping: short text, numbers and booleans.
fn keep(v: &Value) -> bool {
    match v {
        Value::String(s) => s.chars().count() <= 200,
        Value::Number(_) | Value::Bool(_) => true,
        _ => false,
    }
}

fn capital(s: &str) -> String {
    let mut c = s.chars();
    c.next()
        .map(|f| f.to_uppercase().collect::<String>() + c.as_str())
        .unwrap_or_default()
}

fn steps_simple(kind: &Kind) -> String {
    match kind {
        Kind::Financial => "A few questions about money. Totals only.".to_owned(),
        Kind::Health => "A few easy questions. Skip any you like.".to_owned(),
    }
}

fn page_with(title: &str, children: Vec<Value>, simple: &str) -> Value {
    ui::with(ui::page(title, children), json!({ "simple_text": simple }))
}
