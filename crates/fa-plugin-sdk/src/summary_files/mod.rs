//! Summary files: the shared machinery behind `health-coach` and
//! `retirement-tax-planner` (DECISIONS 460).
//!
//! A summary file (DATA_FORMATS section 1) is a compact, versioned,
//! `sensitive` description of one area of a household's or member's life:
//! aggregates and bands only. Contract 0.1 has no host service that reads a
//! core summary table, so the file lives in the store of the plugin that uses
//! it, one record per version, in the collection [`COLLECTION`].
//!
//! This module gives a plugin:
//!
//! - the typed envelope and the two version 1 shapes ([`SummaryFile`],
//!   [`financial::Financial`], [`health::Health`]) with the checks the JSON
//!   Schema cannot make;
//! - an interview, a manual edit form, an import (upload, preview, save) and
//!   a versions timeline, as screens and actions ([`SummaryFiles`]);
//! - helpers to read the newest version or any older one.
//!
//! ```ignore
//! // In the plugin's `render` and `action`:
//! let sf = SummaryFiles::health();                  // or ::financial(people)
//! if let Some(screen) = sf.render(cx, view, params)? { return Ok(screen); }
//! if let Some(result) = sf.action(cx, name, payload)? { return Ok(result); }
//! // ... the plugin's own views and actions ...
//! // Reading the newest file for an analysis:
//! let latest = sf.latest_health()?;                 // Option<Stored<HealthFile>>
//! ```
//!
//! Everything here is `sensitive`: records are `sensitive` and `private`,
//! nothing is published, logged or put into a summary card, and error text
//! never repeats what was typed or uploaded.

mod check;
pub mod financial;
mod flow;
pub mod health;
mod host;
mod import;
mod screens;
#[cfg(test)]
mod tests;

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

pub use check::{Problem, REFUSED_TEXT, contains_forbidden, text_refused};
pub use financial::{Financial, FinancialFile};
pub use flow::{Draft, Person, SummaryFiles};
pub use health::{Health, HealthFile};
pub use host::{Host, Wit};
pub use import::{Imported, Refusal, SectionState, SectionStatus};

/// The store collection holding one record per saved version.
pub const COLLECTION: &str = "summary_files";

/// The store collection holding the paused interview, one record per kind.
pub const DRAFTS: &str = "summary_drafts";

/// The `schema` number of the records written here.
pub const RECORD_SCHEMA: u32 = 1;

/// The `format` string of every summary file.
pub const FORMAT: &str = "family-assistant/summary";

/// The format version of `data` this module reads and writes.
pub const FORMAT_VERSION: u32 = 1;

/// A string-valued enumeration with its value and its plain label.
macro_rules! string_enum {
    ($(#[$m:meta])* $name:ident { $($var:ident => ($text:literal, $label:literal)),+ $(,)? }) => {
        $(#[$m])*
        #[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
        pub enum $name { $(#[serde(rename = $text)] $var),+ }

        impl $name {
            /// Every value, in the order they are offered.
            pub const ALL: &'static [$name] = &[$($name::$var),+];

            /// The value as written in a file.
            #[must_use]
            pub fn as_str(self) -> &'static str {
                match self { $($name::$var => $text),+ }
            }

            /// The wording shown to people.
            #[must_use]
            pub fn label(self) -> &'static str {
                match self { $($name::$var => $label),+ }
            }

            /// The value for `text`, if it is one.
            #[must_use]
            pub fn parse(text: &str) -> Option<Self> {
                match text { $($text => Some($name::$var),)+ _ => None }
            }
        }
    };
}
pub(crate) use string_enum;

string_enum! {
    /// Which area of life a file describes.
    Kind {
        Financial => ("financial", "financial"),
        Health => ("health", "health"),
    }
}

string_enum! {
    /// How a version was made.
    Source {
        Interview => ("interview", "Interview"),
        Manual => ("manual", "Edited by hand"),
        Import => ("import", "Imported file"),
    }
}

string_enum! {
    /// Whose file it is.
    Scope {
        Household => ("household", "household"),
        Member => ("member", "member"),
    }
}

impl Kind {
    /// The scope a file of this kind has.
    #[must_use]
    pub fn scope(self) -> Scope {
        match self {
            Self::Financial => Scope::Household,
            Self::Health => Scope::Member,
        }
    }

    /// Whether `id` may own a file of this kind.
    #[must_use]
    pub fn owns(self, id: &str) -> bool {
        match self {
            Self::Financial => check::is_household_id(id),
            Self::Health => check::is_member_id(id),
        }
    }
}

/// The envelope shared by every kind (DATA_FORMATS section 1), generic over
/// the shape of `data`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Envelope<D> {
    /// Always [`FORMAT`].
    pub format: String,
    /// Which area of life.
    pub kind: Kind,
    /// The format version of `data`, always 1 here.
    pub version: u32,
    /// The date the figures describe, `YYYY-MM-DD`.
    pub as_of: String,
    /// Household or member.
    pub scope: Scope,
    /// The household (`h_`) or member (`m_`) id the file belongs to.
    pub owner: String,
    /// How this version was made.
    pub source: Source,
    /// The members the file talks about, by id.
    pub members: Vec<String>,
    /// The kind's content.
    pub data: D,
}

impl<D> Envelope<D> {
    /// A new envelope for `kind` with the usual constants filled in.
    pub fn new(
        kind: Kind,
        as_of: &str,
        owner: &str,
        source: Source,
        members: Vec<String>,
        data: D,
    ) -> Self {
        Self {
            format: FORMAT.to_owned(),
            kind,
            version: FORMAT_VERSION,
            as_of: as_of.to_owned(),
            scope: kind.scope(),
            owner: owner.to_owned(),
            source,
            members,
            data,
        }
    }

    /// The envelope's own rules: constants, scope and owner matching the
    /// kind, a real date, member ids, no repeats.
    pub fn check_envelope(&self, kind: Kind, out: &mut Vec<Problem>) {
        if self.format != FORMAT {
            out.push(Problem::new("format", "is not a summary file"));
        }
        if self.kind != kind {
            out.push(Problem::new(
                "kind",
                "is not the kind of file expected here",
            ));
        }
        if self.version != FORMAT_VERSION {
            out.push(Problem::new("version", "is not a version this app reads"));
        }
        if !check::is_date(&self.as_of) {
            out.push(Problem::new("as_of", "is not a date (YYYY-MM-DD)"));
        }
        if self.scope != kind.scope() {
            out.push(Problem::new("scope", "does not match the kind of file"));
        }
        if !kind.owns(&self.owner) {
            out.push(Problem::new("owner", "does not match the kind of file"));
        }
        if self.members.is_empty() || self.members.len() > 8 {
            out.push(Problem::new("members", "needs between 1 and 8 members"));
        }
        for (i, m) in self.members.iter().enumerate() {
            if !check::is_member_id(m) {
                out.push(Problem::new(format!("members[{i}]"), "is not a member id"));
            }
        }
        let mut seen = std::collections::BTreeSet::new();
        if !self.members.iter().all(|m| seen.insert(m.as_str())) {
            out.push(Problem::new("members", "lists a member twice"));
        }
    }
}

/// A summary file of either kind.
#[allow(clippy::large_enum_variant)] // one file is held at a time
#[derive(Debug, Clone, PartialEq)]
pub enum SummaryFile {
    /// A household's financial summary.
    Financial(FinancialFile),
    /// A member's health summary.
    Health(HealthFile),
}

impl SummaryFile {
    /// Which kind this is.
    #[must_use]
    pub fn kind(&self) -> Kind {
        match self {
            Self::Financial(_) => Kind::Financial,
            Self::Health(_) => Kind::Health,
        }
    }

    /// The owner id.
    #[must_use]
    pub fn owner(&self) -> &str {
        match self {
            Self::Financial(f) => &f.owner,
            Self::Health(f) => &f.owner,
        }
    }

    /// The `as_of` date.
    #[must_use]
    pub fn as_of(&self) -> &str {
        match self {
            Self::Financial(f) => &f.as_of,
            Self::Health(f) => &f.as_of,
        }
    }

    /// How this version was made.
    #[must_use]
    pub fn source(&self) -> Source {
        match self {
            Self::Financial(f) => f.source,
            Self::Health(f) => f.source,
        }
    }

    /// All the checks the format has: envelope, shape ranges, sums, ids and
    /// free text. An empty list means the file may be stored.
    #[must_use]
    pub fn validate(&self) -> Vec<Problem> {
        let mut out = Vec::new();
        match self {
            Self::Financial(f) => {
                f.check_envelope(Kind::Financial, &mut out);
                f.data.check_with(&f.members, &f.owner, "data", &mut out);
            }
            Self::Health(f) => {
                f.check_envelope(Kind::Health, &mut out);
                f.data.check_with(&f.members, &f.owner, "data", &mut out);
            }
        }
        out
    }

    /// Validates, and also requires `owner` to be `subject`, the plugin
    /// call's subject, and `as_of` not to be after `today`.
    #[must_use]
    pub fn validate_for(&self, subject: &str, today: &str) -> Vec<Problem> {
        let mut out = self.validate();
        if self.owner() != subject {
            out.push(Problem::new("owner", "is not the one this file is for"));
        }
        if self.as_of() > today {
            out.push(Problem::new("as_of", "is in the future"));
        }
        out
    }

    /// The file as JSON, without empty values.
    #[must_use]
    pub fn to_value(&self) -> Value {
        let mut v = match self {
            Self::Financial(f) => serde_json::to_value(f),
            Self::Health(f) => serde_json::to_value(f),
        }
        .unwrap_or(Value::Null);
        strip_nulls(&mut v);
        v
    }

    /// Reads a file of either kind from JSON, strictly (unknown fields are
    /// refused) and without any check beyond the shape. Never reports the
    /// input back.
    #[must_use]
    pub fn from_value(value: &Value) -> Option<Self> {
        match value.get("kind").and_then(Value::as_str) {
            Some("financial") => serde_json::from_value(value.clone())
                .ok()
                .map(Self::Financial),
            Some("health") => serde_json::from_value(value.clone()).ok().map(Self::Health),
            _ => None,
        }
    }

    /// The financial file, if this is one.
    #[must_use]
    pub fn into_financial(self) -> Option<FinancialFile> {
        match self {
            Self::Financial(f) => Some(f),
            Self::Health(_) => None,
        }
    }

    /// The health file, if this is one.
    #[must_use]
    pub fn into_health(self) -> Option<HealthFile> {
        match self {
            Self::Health(f) => Some(f),
            Self::Financial(_) => None,
        }
    }
}

/// One saved version: its number and the file.
#[derive(Debug, Clone, PartialEq)]
pub struct Stored<T> {
    /// 1 for the first save, then 2, 3, ...
    pub version: u32,
    /// The file.
    pub file: T,
}

/// A line of the version list.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VersionInfo {
    /// The version number.
    pub version: u32,
    /// The date the figures describe.
    pub as_of: String,
    /// How the version was made.
    pub source: Source,
}

/// The record id of version `n`: `financial-v3`.
#[must_use]
pub fn record_id(kind: Kind, version: u32) -> String {
    format!("{}-v{version}", kind.as_str())
}

/// The version number in a record id of this kind.
#[must_use]
pub fn version_of(kind: Kind, record_id: &str) -> Option<u32> {
    record_id
        .strip_prefix(kind.as_str())?
        .strip_prefix("-v")?
        .parse()
        .ok()
}

fn strip_nulls(v: &mut Value) {
    match v {
        Value::Object(map) => {
            map.retain(|_, x| !x.is_null());
            map.values_mut().for_each(strip_nulls);
        }
        Value::Array(items) => items.iter_mut().for_each(strip_nulls),
        _ => {}
    }
}

/// Reads a number answer: a JSON number, or text that parses as one.
pub(crate) fn number(answers: &Map<String, Value>, key: &str) -> Option<f64> {
    match answers.get(key)? {
        Value::Number(n) => n.as_f64(),
        Value::String(s) => s.trim().parse().ok(),
        _ => None,
    }
}

/// Reads a text answer, trimmed, if not empty.
pub(crate) fn text<'a>(answers: &'a Map<String, Value>, key: &str) -> Option<&'a str> {
    answers
        .get(key)?
        .as_str()
        .map(str::trim)
        .filter(|s| !s.is_empty())
}
