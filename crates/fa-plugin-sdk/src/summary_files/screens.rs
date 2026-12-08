//! Shared pieces of the screens: step and field builders, the preview of a
//! file, and number formatting.

use serde_json::{Map, Value, json};

use super::check::Problem;
use crate::ui;

/// One step of an interview, before it becomes JSON.
#[derive(Debug, Clone)]
pub(crate) struct Step {
    pub id: String,
    pub title: String,
    pub text: String,
    pub simple_text: Option<String>,
    pub fields: Vec<Value>,
}

impl Step {
    pub fn new(id: &str, title: &str, text: &str) -> Self {
        Self {
            id: id.to_owned(),
            title: title.to_owned(),
            text: text.to_owned(),
            simple_text: None,
            fields: Vec::new(),
        }
    }

    pub fn simple(mut self, text: &str) -> Self {
        self.simple_text = Some(text.to_owned());
        self
    }

    pub fn field(mut self, field: Value) -> Self {
        self.fields.push(field);
        self
    }

    pub fn fields(mut self, fields: Vec<Value>) -> Self {
        self.fields.extend(fields);
        self
    }

    /// The step as the `interview` component wants it.
    pub fn to_json(&self) -> Value {
        let mut v = json!({
            "id": self.id, "title": self.title, "text": self.text, "fields": self.fields
        });
        if let Some(s) = &self.simple_text {
            v["simple_text"] = json!(s);
        }
        v
    }

    /// The names of this step's fields.
    pub fn field_names(&self) -> Vec<String> {
        self.fields
            .iter()
            .filter_map(|f| f.get("name").and_then(Value::as_str).map(str::to_owned))
            .collect()
    }
}

/// A problem found while turning answers into a file, with the step to go
/// back to.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct StepProblem {
    pub step: String,
    pub message: &'static str,
}

impl StepProblem {
    pub fn new(step: impl Into<String>, message: &'static str) -> Self {
        Self {
            step: step.into(),
            message,
        }
    }
}

/// Which step a problem at `path` belongs to, given a section-to-step map.
pub(crate) fn step_for(problem: &Problem, map: &dyn Fn(&str) -> String) -> StepProblem {
    let p = problem.path.strip_prefix("data.").unwrap_or(&problem.path);
    let root: &str = p.split(['.', '[']).next().unwrap_or(p);
    StepProblem::new(map(root), problem.message)
}

// ---- field builders -------------------------------------------------------

fn base(name: &str, label: &str, kind: &str) -> Value {
    ui::field(name, label, kind)
}

/// Whole dollars, not negative.
pub(crate) fn money(name: &str, label: &str) -> Value {
    ui::with(
        base(name, label, "money"),
        json!({ "min": 0, "step": 1, "placeholder": "0" }),
    )
}

/// A whole number between `min` and `max`.
pub(crate) fn whole(name: &str, label: &str, min: i64, max: i64) -> Value {
    ui::with(
        base(name, label, "number"),
        json!({ "min": min, "max": max, "step": 1 }),
    )
}

/// A number with decimals between `min` and `max`.
pub(crate) fn decimal(name: &str, label: &str, min: f64, max: f64, step: f64) -> Value {
    ui::with(
        base(name, label, "number"),
        json!({ "min": min, "max": max, "step": step }),
    )
}

pub(crate) fn text_field(name: &str, label: &str, max_length: u32) -> Value {
    ui::with(
        base(name, label, "text"),
        json!({ "max_length": max_length }),
    )
}

/// A select; `options` are `(value, label)`.
pub(crate) fn select(name: &str, label: &str, options: &[(String, String)]) -> Value {
    let options: Vec<Value> = options
        .iter()
        .map(|(value, label)| json!({ "value": value, "label": label }))
        .collect();
    ui::with(base(name, label, "select"), json!({ "options": options }))
}

pub(crate) fn required(field: Value) -> Value {
    ui::with(field, json!({ "required": true }))
}

pub(crate) fn help(field: Value, text: &str) -> Value {
    ui::with(field, json!({ "help": text }))
}

pub(crate) fn simple(field: Value, text: &str) -> Value {
    ui::with(field, json!({ "simple_text": text }))
}

pub(crate) fn placeholder(field: Value, text: &str) -> Value {
    ui::with(field, json!({ "placeholder": text }))
}

/// Gives each field of `steps` its saved value, for the manual edit form.
pub(crate) fn with_values(fields: &[Value], values: &Map<String, Value>) -> Vec<Value> {
    fields
        .iter()
        .map(|f| {
            let name = f.get("name").and_then(Value::as_str).unwrap_or("");
            match values.get(name) {
                Some(v) if v.is_string() || v.is_number() || v.is_boolean() => {
                    ui::with(f.clone(), json!({ "value": v }))
                }
                _ => f.clone(),
            }
        })
        .collect()
}

// ---- preview --------------------------------------------------------------

/// One section of a file as rows of label and value, for the preview and the
/// version screen.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct PreviewSection {
    pub key: &'static str,
    pub title: &'static str,
    /// Each entry is one row group: a heading and its `(label, value)` lines.
    pub entries: Vec<(String, Vec<(String, String)>)>,
}

impl PreviewSection {
    pub fn new(key: &'static str, title: &'static str) -> Self {
        Self {
            key,
            title,
            entries: Vec::new(),
        }
    }

    pub fn entry(mut self, heading: &str, rows: Vec<(String, String)>) -> Self {
        if !rows.is_empty() {
            self.entries.push((heading.to_owned(), rows));
        }
        self
    }

    /// The section as a list, one item per entry, lines in the subtitle.
    pub fn to_component(&self) -> Value {
        let items: Vec<Value> = self
            .entries
            .iter()
            .enumerate()
            .map(|(i, (heading, rows))| {
                let mut item = ui::item(&format!("{}-{i}", self.key), heading);
                let lines: Vec<String> = rows.iter().map(|(l, v)| format!("{l}: {v}")).collect();
                item["subtitle"] = json!(lines.join("; "));
                item
            })
            .collect();
        ui::list(items, "Nothing here.")
    }
}

pub(crate) fn row(label: &str, value: impl Into<String>) -> (String, String) {
    (label.to_owned(), value.into())
}

/// `$1,234,567`.
pub(crate) fn dollars(n: u64) -> String {
    let digits = n.to_string();
    let mut out = String::new();
    for (i, c) in digits.chars().enumerate() {
        if i > 0 && (digits.len() - i).is_multiple_of(3) {
            out.push(',');
        }
        out.push(c);
    }
    format!("${out}")
}

/// A number without a trailing `.0`.
pub(crate) fn plain(n: f64) -> String {
    if (n.fract()).abs() < f64::EPSILON {
        format!("{n:.0}")
    } else {
        format!("{n}")
    }
}

/// Whole dollars from a typed amount: rounded, refused when negative or too
/// large.
pub(crate) fn to_dollars(n: f64) -> Option<u64> {
    if n.is_finite() && (0.0..=1.0e10).contains(&n) {
        // Rounding to whole dollars is the point of the conversion.
        #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
        Some(n.round() as u64)
    } else {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn formats_amounts() {
        assert_eq!(dollars(0), "$0");
        assert_eq!(dollars(999), "$999");
        assert_eq!(dollars(1000), "$1,000");
        assert_eq!(dollars(210_000), "$210,000");
        assert_eq!(dollars(1_234_567), "$1,234,567");
        assert_eq!(plain(3.0), "3");
        assert_eq!(plain(3.4), "3.4");
        assert_eq!(to_dollars(1.6), Some(2));
        assert_eq!(to_dollars(-1.0), None);
    }
}
