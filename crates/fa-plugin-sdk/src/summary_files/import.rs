//! Import: reading an uploaded summary file safely and showing exactly what
//! was read.
//!
//! The text is parsed, scanned for content that must never be stored, and
//! read one section at a time, so the preview can say what was read, what
//! was missing and what was refused. Nothing from the file is ever put into
//! a message: every reason is a fixed sentence.

use serde_json::{Value, json};

use super::{
    Envelope, Kind, Source, SummaryFile, check, financial, health, screens::PreviewSection,
};
use crate::ui;

/// Most text an import reads, in bytes.
pub const MAX_IMPORT_BYTES: usize = 256 * 1024;

/// Why a whole file is refused. Each has a fixed message.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Refusal {
    /// The file could not be read as text.
    Unreadable,
    /// More than [`MAX_IMPORT_BYTES`].
    TooBig,
    /// Not JSON.
    NotJson,
    /// Something that must never be stored: an e-mail address, a link, a long
    /// number, a full date in free text, or a number too large to be an amount.
    Forbidden,
    /// Not a summary file of this format (unknown or missing header fields).
    WrongFormat,
    /// A summary file of another kind.
    WrongKind,
    /// A version of the format this app does not read.
    WrongVersion,
    /// Belongs to another person or household.
    WrongOwner,
    /// Dated after today.
    FutureDate,
    /// A section this format does not have.
    UnknownSection,
    /// A required section is missing or not accepted.
    RequiredMissing,
    /// Failed the final checks.
    Invalid,
}

impl Refusal {
    /// The sentence shown to the member. It names no value from the file.
    #[must_use]
    pub fn message(self) -> &'static str {
        match self {
            Self::Unreadable => "The file could not be read as text. Upload a .json file.",
            Self::TooBig => "The file is too large for a summary file.",
            Self::NotJson => "The file is not valid JSON.",
            Self::Forbidden => {
                "The file holds something a summary file must not hold: an e-mail address, a link, a long number such as an account number, a full date, or an amount that is too large. Summary files hold totals and bands only."
            }
            Self::WrongFormat => {
                "The file is not a summary file in the format this app reads, or it has fields the format does not have, such as names or account details."
            }
            Self::WrongKind => "This is a summary file of a different kind.",
            Self::WrongVersion => "This version of the summary format is not supported.",
            Self::WrongOwner => "This file is for a different person or household.",
            Self::FutureDate => "The file's date is in the future.",
            Self::UnknownSection => "The file has a section this format does not have.",
            Self::RequiredMissing => "A part the format needs is missing or could not be read.",
            Self::Invalid => "The file did not pass the final checks.",
        }
    }
}

/// What reading one section gave.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SectionState {
    /// Read and accepted.
    Read,
    /// Not in the file.
    Missing,
    /// In the file but not accepted; the reason is a fixed sentence.
    NotRead(&'static str),
}

/// A section of the file and what happened to it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SectionStatus {
    /// The section's key in `data`.
    pub key: &'static str,
    /// Its plain title.
    pub title: &'static str,
    /// What happened.
    pub state: SectionState,
}

/// The result of reading an import.
#[derive(Debug, Clone, PartialEq)]
pub struct Imported {
    /// The file as it would be saved (sections that were not accepted are
    /// left out). `None` when the whole file is refused.
    pub file: Option<SummaryFile>,
    /// Every section and what happened to it.
    pub sections: Vec<SectionStatus>,
    /// Why the whole file is refused.
    pub refusal: Option<Refusal>,
}

impl Imported {
    fn refused(refusal: Refusal) -> Self {
        Self {
            file: None,
            sections: Vec::new(),
            refusal: Some(refusal),
        }
    }

    /// Whether anything was left out of the file as it would be saved.
    #[must_use]
    pub fn has_gaps(&self) -> bool {
        self.sections
            .iter()
            .any(|s| matches!(s.state, SectionState::NotRead(_)))
    }
}

/// Reads an uploaded file's text. `subject` is the plugin call's subject and
/// `today` is `ctx.today()`.
#[must_use]
pub fn parse(kind: Kind, text: &str, subject: &str, today: &str) -> Imported {
    if text.len() > MAX_IMPORT_BYTES {
        return Imported::refused(Refusal::TooBig);
    }
    let Ok(value) = serde_json::from_str::<Value>(text) else {
        return Imported::refused(Refusal::NotJson);
    };
    if check::contains_forbidden(&value) {
        return Imported::refused(Refusal::Forbidden);
    }
    let Ok(envelope) = serde_json::from_value::<Envelope<Value>>(value) else {
        return Imported::refused(Refusal::WrongFormat);
    };
    if envelope.kind != kind {
        return Imported::refused(Refusal::WrongKind);
    }
    if envelope.version != super::FORMAT_VERSION {
        return Imported::refused(Refusal::WrongVersion);
    }
    if envelope.owner != subject {
        return Imported::refused(Refusal::WrongOwner);
    }
    if check::is_date(&envelope.as_of) && envelope.as_of.as_str() > today {
        return Imported::refused(Refusal::FutureDate);
    }
    let mut header = Vec::new();
    envelope.check_envelope(kind, &mut header);
    if !header.is_empty() {
        return Imported::refused(Refusal::WrongFormat);
    }

    let (file, sections, unknown) = match kind {
        Kind::Financial => {
            let (data, sections, unknown) =
                financial::import(envelope.data.clone(), &envelope.members, &envelope.owner);
            (
                data.map(|d| SummaryFile::Financial(with_data(&envelope, d))),
                sections,
                unknown,
            )
        }
        Kind::Health => {
            let (data, sections, unknown) =
                health::import(envelope.data.clone(), &envelope.members, &envelope.owner);
            (
                data.map(|d| SummaryFile::Health(with_data(&envelope, d))),
                sections,
                unknown,
            )
        }
    };
    let refusal = if unknown {
        Some(Refusal::UnknownSection)
    } else if file.is_none() {
        Some(Refusal::RequiredMissing)
    } else if file
        .as_ref()
        .is_some_and(|f| !f.validate_for(subject, today).is_empty())
    {
        Some(Refusal::Invalid)
    } else {
        None
    };
    Imported {
        file: if refusal.is_some() { None } else { file },
        sections,
        refusal,
    }
}

fn with_data<D>(envelope: &Envelope<Value>, data: D) -> Envelope<D> {
    Envelope::new(
        envelope.kind,
        &envelope.as_of,
        &envelope.owner,
        Source::Import,
        envelope.members.clone(),
        data,
    )
}

// ---- screens --------------------------------------------------------------

/// The upload screen.
pub(crate) fn upload_page(kind: Kind, action: &str) -> Value {
    let upload = ui::with(
        ui::field("file", "Summary file (.json)", "upload"),
        json!({
            "required": true,
            "accept": ["application/json", "text/plain"],
            "data_class": "sensitive",
            "help": "A file in the family summary format, made by this app or by another tool. Nothing is saved until you have seen what was read."
        }),
    );
    ui::page(
        &format!("Import a {} summary", kind.label()),
        vec![
            ui::callout(
                "info",
                "The file is read on this server only. After you save or cancel it is deleted.",
            ),
            ui::form(action, "Read the file", vec![upload]),
        ],
    )
}

/// The screen shown when the whole file is refused.
pub(crate) fn refusal_page(kind: Kind, imported: &Imported, again: &str) -> Value {
    let reason = imported
        .refusal
        .map_or("The file was not saved.", Refusal::message);
    let mut children = vec![ui::with(
        ui::callout("warning", reason),
        json!({ "title": "Nothing was saved" }),
    )];
    let unread: Vec<&str> = imported
        .sections
        .iter()
        .filter(|s| matches!(s.state, SectionState::NotRead(_)))
        .map(|s| s.title)
        .collect();
    if !unread.is_empty() {
        children.push(ui::callout(
            "info",
            &format!("Parts that could not be read: {}.", unread.join(", ")),
        ));
    }
    children.push(ui::view_button("Choose another file", again, json!({})));
    ui::page(&format!("Import a {} summary", kind.label()), children)
}

/// The preview: every section as read, what was missing or refused, and the
/// Save and Cancel buttons (`file_id` goes back to the actions).
pub(crate) fn preview_page(
    kind: Kind,
    file: &SummaryFile,
    imported: &Imported,
    file_id: &str,
    save: &str,
    cancel: &str,
) -> Value {
    let mut children = vec![
        ui::callout(
            "info",
            "This is exactly what was read from the file. Nothing is saved until you choose Save.",
        ),
        ui::section(
            "The file",
            vec![
                ui::stat("As of", file.as_of()),
                ui::stat("Belongs to", file.owner()),
            ],
        ),
    ];
    let preview: Vec<PreviewSection> = match file {
        SummaryFile::Financial(f) => f.data.preview(),
        SummaryFile::Health(f) => f.data.preview(),
    };
    for section in &preview {
        children.push(ui::section(section.title, vec![section.to_component()]));
    }
    for s in &imported.sections {
        if let SectionState::NotRead(why) = s.state {
            children.push(ui::card(
                Some(s.title),
                ui::Status::Attention,
                vec![ui::callout(
                    "warning",
                    &format!("Not read, and left out of what will be saved: it {why}."),
                )],
            ));
        }
    }
    let missing: Vec<&str> = imported
        .sections
        .iter()
        .filter(|s| s.state == SectionState::Missing)
        .map(|s| s.title)
        .collect();
    if !missing.is_empty() {
        children.push(ui::callout(
            "tip",
            &format!(
                "Not in the file, so left empty: {}. Plans that need them will say so.",
                missing.join(", ")
            ),
        ));
    }
    let payload = json!({ "file": file_id });
    children.push(ui::with(
        ui::action_button("Save", save, payload.clone()),
        json!({ "style": "primary" }),
    ));
    children.push(ui::with(
        ui::action_button("Cancel", cancel, payload),
        json!({ "style": "secondary" }),
    ));
    ui::page(&format!("Check the {} summary", kind.label()), children)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn example(name: &str) -> String {
        let path = format!(
            "{}/../../schemas/examples/summary-file/{name}",
            env!("CARGO_MANIFEST_DIR")
        );
        std::fs::read_to_string(path).unwrap()
    }

    #[test]
    fn reads_the_examples() {
        let ok = parse(
            Kind::Financial,
            &example("valid-financial.json"),
            "h_home1",
            "2026-12-08",
        );
        assert_eq!(ok.refusal, None);
        assert!(ok.file.is_some());
        assert!(!ok.has_gaps());
        let ok = parse(
            Kind::Health,
            &example("valid-health.json"),
            "m_grandparent1",
            "2026-12-08",
        );
        assert_eq!(ok.refusal, None);
    }

    #[test]
    fn refuses_what_must_not_be_stored() {
        let t = "2026-12-08";
        let bad = |name: &str, kind, subject| parse(kind, &example(name), subject, t).refusal;
        assert_eq!(
            bad(
                "invalid-financial-name-field.json",
                Kind::Financial,
                "h_home1"
            ),
            Some(Refusal::RequiredMissing)
        );
        assert_eq!(
            bad(
                "invalid-financial-account-number.json",
                Kind::Financial,
                "h_home1"
            ),
            Some(Refusal::Forbidden)
        );
        assert_eq!(
            bad(
                "invalid-health-full-birth-date.json",
                Kind::Health,
                "m_grandparent1"
            ),
            Some(Refusal::Forbidden)
        );
        assert_eq!(
            bad("valid-health.json", Kind::Financial, "m_grandparent1"),
            Some(Refusal::WrongKind)
        );
        assert_eq!(
            bad("valid-health.json", Kind::Health, "m_other"),
            Some(Refusal::WrongOwner)
        );
        assert_eq!(
            parse(Kind::Health, "not json", "m_a", t).refusal,
            Some(Refusal::NotJson)
        );
        assert_eq!(
            parse(Kind::Health, &"x".repeat(MAX_IMPORT_BYTES + 1), "m_a", t).refusal,
            Some(Refusal::TooBig)
        );
        assert_eq!(
            parse(
                Kind::Health,
                &example("valid-health.json"),
                "m_grandparent1",
                "2026-01-01"
            )
            .refusal,
            Some(Refusal::FutureDate)
        );
    }
}
