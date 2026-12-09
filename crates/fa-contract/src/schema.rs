//! The embedded JSON Schemas and validation against them.

use std::sync::LazyLock;

use jsonschema::{Retrieve, Uri, Validator};
use serde_json::Value;

use crate::ContractError;

/// Base URI of every schema's `$id`. The `.invalid` domain is reserved and
/// never resolves; references are served from the embedded copies.
const BASE: &str = "https://family-assistant.invalid/schemas/";

/// Most errors reported for one document.
const MAX_ERRORS: usize = 20;

macro_rules! schemas {
    ($($variant:ident => $file:literal, $doc:literal;)*) => {
        /// A schema in `schemas/`.
        #[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
        pub enum Schema {
            $(#[doc = $doc] $variant,)*
        }

        impl Schema {
            /// Every schema that describes a document.
            pub const ALL: &'static [Schema] = &[$(Schema::$variant,)*];

            /// The schema's file name in `schemas/`.
            #[must_use]
            pub fn file(self) -> &'static str {
                match self { $(Schema::$variant => $file,)* }
            }

            fn text(self) -> &'static str {
                match self { $(Schema::$variant => include_str!(concat!("../../../schemas/", $file)),)* }
            }
        }

        fn text_by_file(file: &str) -> Option<&'static str> {
            match file {
                "common.schema.json" => Some(include_str!("../../../schemas/common.schema.json")),
                $($file => Some(include_str!(concat!("../../../schemas/", $file))),)*
                _ => None,
            }
        }
    };
}

schemas! {
    Manifest => "manifest.schema.json", "A plugin manifest, read from TOML.";
    View => "view.schema.json", "A screen description returned by `render`.";
    Event => "event.schema.json", "The event envelope.";
    Record => "record.schema.json", "A stored record as `store.get` returns it.";
    Task => "task.schema.json", "A stored task.";
    TaskInput => "task-input.schema.json", "What a plugin passes to `tasks.upsert`.";
    SummaryCard => "summary-card.schema.json", "What `summary` returns.";
    ReportSection => "report-section.schema.json", "What `report` returns.";
    FileRef => "file-ref.schema.json", "An attachment reference.";
    DataPack => "data-pack.schema.json", "A data pack with its source and reviewer header.";
    FeedItem => "feed-item.schema.json", "A family feed item.";
    Feedback => "feedback.schema.json", "A comment or cheer on a shared screen.";
    DecideResult => "decide-result.schema.json", "The payload of `decide.result`.";
    DecideOptions => "decide-options.schema.json", "The options of `generate` and `research`.";
    StoreFilter => "store-filter.schema.json", "A `store.query` or `tasks.list` filter.";
    ActionResult => "action-result.schema.json", "What `action` returns.";
    IntakeResult => "intake-result.schema.json", "What `intake` returns.";
    Scenario => "scenario.schema.json", "A plugin scenario test file.";
    SummaryFile => "summary-file.schema.json", "A financial or health summary file.";
}

/// Serves `$ref`s from the embedded schemas only.
struct Embedded;

impl Retrieve for Embedded {
    fn retrieve(
        &self,
        uri: &Uri<String>,
    ) -> Result<Value, Box<dyn std::error::Error + Send + Sync>> {
        let file = uri
            .as_str()
            .strip_prefix(BASE)
            .ok_or_else(|| format!("not a contract schema: {}", uri.as_str()))?;
        let text = text_by_file(file).ok_or_else(|| format!("no such schema: {file}"))?;
        Ok(serde_json::from_str(text)?)
    }
}

fn compile(schema: Schema) -> Validator {
    let value: Value = serde_json::from_str(schema.text())
        .unwrap_or_else(|e| panic!("embedded {} is not JSON: {e}", schema.file()));
    jsonschema::options()
        .with_retriever(Embedded)
        .build(&value)
        .unwrap_or_else(|e| panic!("embedded {} does not compile: {e}", schema.file()))
}

macro_rules! validators {
    ($($variant:ident),*) => {
        fn validator(schema: Schema) -> &'static Validator {
            $(
                #[allow(non_upper_case_globals)]
                static $variant: LazyLock<Validator> = LazyLock::new(|| compile(Schema::$variant));
            )*
            match schema { $(Schema::$variant => &$variant,)* }
        }
    };
}

validators!(
    Manifest,
    View,
    Event,
    Record,
    Task,
    TaskInput,
    SummaryCard,
    ReportSection,
    FileRef,
    DataPack,
    FeedItem,
    Feedback,
    DecideResult,
    DecideOptions,
    StoreFilter,
    ActionResult,
    IntakeResult,
    Scenario,
    SummaryFile
);

/// Checks `value` against `schema`.
///
/// Error messages name the failing location and rule, and quote at most a
/// short part of the value; they may still contain document text, so callers
/// that log them must not pass sensitive documents.
pub fn validate(schema: Schema, value: &Value) -> Result<(), ContractError> {
    let validator = validator(schema);
    if validator.is_valid(value) {
        return Ok(());
    }
    let errors: Vec<String> = validator
        .iter_errors(value)
        .take(MAX_ERRORS)
        .map(|e| {
            let path = e.instance_path().to_string();
            let path = if path.is_empty() {
                "/".to_owned()
            } else {
                path
            };
            let mut message = e.to_string();
            if message.len() > 200 {
                let cut = (0..=200)
                    .rev()
                    .find(|&i| message.is_char_boundary(i))
                    .unwrap_or(0);
                message.truncate(cut);
                message.push('…');
            }
            format!("{path}: {message}")
        })
        .collect();
    Err(ContractError::Schema {
        schema: schema.file(),
        errors,
    })
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn every_schema_compiles() {
        for &schema in Schema::ALL {
            let _ = validator(schema);
        }
    }

    #[test]
    fn errors_name_the_location() {
        let err = validate(
            Schema::SummaryCard,
            &json!({ "status": "fine", "headline": "x" }),
        )
        .unwrap_err();
        let ContractError::Schema { schema, errors } = err else {
            panic!("wrong error")
        };
        assert_eq!(schema, "summary-card.schema.json");
        assert!(
            errors.iter().any(|e| e.starts_with("/status:")),
            "{errors:?}"
        );
    }

    #[test]
    fn foreign_references_are_not_fetched() {
        let schema = json!({ "$ref": "https://example.com/schema.json" });
        assert!(
            jsonschema::options()
                .with_retriever(Embedded)
                .build(&schema)
                .is_err()
        );
    }
}
