//! Step 1: decision tables the host evaluates (`decide.rules`).
//!
//! Tables are GoRules JDM JSON files (`assets/<name>.json` in a plugin
//! version), the format the open-source GoRules editor writes. This module
//! evaluates the subset the family plugins need (DECISIONS 370 to 372): one
//! `inputNode`, one `decisionTableNode` and one `outputNode`; hit policies
//! `first` and `collect`; unary tests that are literals, comparisons, ranges,
//! lists and "any"; output cells that are literals or field references.
//! Anything else is refused when the table is compiled, never guessed at.
//!
//! The evaluator is pure (no files, clock or network), so it is cheap, free
//! and deterministic; the host reads and caches the files (`fa-host`'s
//! `tables` module) and calls [`Table::compile`] once per
//! (plugin, version, table).

use std::time::{Duration, Instant};

use serde_json::{Map, Number, Value};

/// Largest table file, in bytes.
pub const MAX_TABLE_BYTES: usize = 256 * 1024;
/// Largest input JSON, in bytes.
pub const MAX_INPUT_BYTES: usize = 64 * 1024;
/// Largest output JSON, in bytes.
pub const MAX_OUTPUT_BYTES: usize = 64 * 1024;
/// Most rule rows in one table.
pub const MAX_ROWS: usize = 2000;
/// Most input or output columns in one table.
pub const MAX_COLUMNS: usize = 64;
/// Longest one evaluation may take.
pub const MAX_EVAL_TIME: Duration = Duration::from_millis(100);

/// A table that could not be compiled or evaluated.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum RulesError {
    /// There is no rules engine (kept for callers written before WP-4.4;
    /// nothing returns it now).
    #[error("decision tables are not available")]
    Unavailable,
    /// The table or the input is wrong; the text says how, without echoing
    /// the input.
    #[error("{0}")]
    Invalid(String),
    /// The input or the answer is over its size limit.
    #[error("{0} is too large")]
    TooLarge(&'static str),
    /// Evaluation ran past [`MAX_EVAL_TIME`].
    #[error("the table took too long")]
    TooSlow,
}

fn invalid(text: impl Into<String>) -> RulesError {
    RulesError::Invalid(text.into())
}

/// One test in an input cell. A cell passes when any of its tests does.
#[derive(Debug, Clone, PartialEq)]
enum Test {
    Any,
    Eq(Value),
    Ne(Value),
    Cmp(Cmp, f64),
    Range {
        lo: f64,
        lo_inclusive: bool,
        hi: f64,
        hi_inclusive: bool,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Cmp {
    Lt,
    Le,
    Gt,
    Ge,
}

/// An output cell: a literal, or a path into the input.
#[derive(Debug, Clone, PartialEq)]
enum Out {
    Literal(Value),
    Field(Vec<String>),
}

#[derive(Debug, Clone)]
struct Row {
    /// One list of tests per input column.
    tests: Vec<Vec<Test>>,
    /// One expression per output column.
    outputs: Vec<Out>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Policy {
    First,
    Collect,
}

/// A compiled decision table.
#[derive(Debug, Clone)]
pub struct Table {
    policy: Policy,
    input_fields: Vec<Vec<String>>,
    output_fields: Vec<String>,
    rows: Vec<Row>,
}

impl Table {
    /// Checks and compiles JDM JSON text.
    pub fn compile(text: &str) -> Result<Self, RulesError> {
        if text.len() > MAX_TABLE_BYTES {
            return Err(RulesError::TooLarge("the table"));
        }
        let doc: Value =
            serde_json::from_str(text).map_err(|_| invalid("the table is not valid JSON"))?;
        let nodes = doc
            .get("nodes")
            .and_then(Value::as_array)
            .ok_or_else(|| invalid("the table has no nodes"))?;
        let (mut inputs, mut outputs, mut tables) = (0, 0, Vec::new());
        for node in nodes {
            match node.get("type").and_then(Value::as_str) {
                Some("inputNode") => inputs += 1,
                Some("outputNode") => outputs += 1,
                Some("decisionTableNode") => tables.push(node),
                Some(other) => {
                    return Err(invalid(format!("node type {other} is not supported")));
                }
                None => return Err(invalid("a node has no type")),
            }
        }
        if inputs != 1 || outputs != 1 || tables.len() != 1 {
            return Err(invalid(
                "a table needs one input node, one decision table node and one output node",
            ));
        }
        let content = tables[0]
            .get("content")
            .ok_or_else(|| invalid("the decision table node has no content"))?;
        Self::from_content(content)
    }

    fn from_content(content: &Value) -> Result<Self, RulesError> {
        let policy = match content.get("hitPolicy").and_then(Value::as_str) {
            Some("first") | None => Policy::First,
            Some("collect") => Policy::Collect,
            Some(other) => return Err(invalid(format!("hit policy {other} is not supported"))),
        };
        let columns = |key: &str| -> Result<Vec<(String, String)>, RulesError> {
            let list = content
                .get(key)
                .and_then(Value::as_array)
                .ok_or_else(|| invalid(format!("the table has no {key}")))?;
            if list.is_empty() || list.len() > MAX_COLUMNS {
                return Err(invalid(format!(
                    "{key} must list 1 to {MAX_COLUMNS} columns"
                )));
            }
            list.iter()
                .map(|c| {
                    let id = c.get("id").and_then(Value::as_str);
                    let field = c.get("field").and_then(Value::as_str);
                    match (id, field) {
                        (Some(id), Some(field)) if !field.is_empty() => {
                            Ok((id.to_owned(), field.to_owned()))
                        }
                        _ => Err(invalid(format!("each of {key} needs an id and a field"))),
                    }
                })
                .collect()
        };
        let inputs = columns("inputs")?;
        let outputs = columns("outputs")?;
        let input_fields = inputs
            .iter()
            .map(|(_, f)| path(f))
            .collect::<Result<Vec<_>, _>>()?;
        let output_fields: Vec<String> = outputs.iter().map(|(_, f)| f.clone()).collect();
        let raw_rows = content
            .get("rules")
            .and_then(Value::as_array)
            .ok_or_else(|| invalid("the table has no rules"))?;
        if raw_rows.len() > MAX_ROWS {
            return Err(invalid(format!("a table may have {MAX_ROWS} rows at most")));
        }
        let mut rows = Vec::with_capacity(raw_rows.len());
        for (n, raw) in raw_rows.iter().enumerate() {
            let cell = |id: &str| raw.get(id).and_then(Value::as_str).unwrap_or("");
            let tests = inputs
                .iter()
                .map(|(id, _)| parse_cell(cell(id)))
                .collect::<Result<Vec<_>, _>>()
                .map_err(|e| invalid(format!("row {}: {e}", n + 1)))?;
            let outs = outputs
                .iter()
                .map(|(id, _)| parse_output(cell(id)))
                .collect::<Result<Vec<_>, _>>()
                .map_err(|e| invalid(format!("row {}: {e}", n + 1)))?;
            rows.push(Row {
                tests,
                outputs: outs,
            });
        }
        Ok(Self {
            policy,
            input_fields,
            output_fields,
            rows,
        })
    }

    /// Evaluates the table on `input`. `first` answers the first matching
    /// row's outputs as an object, or `null` when none match; `collect`
    /// answers an array of them (empty when none match).
    pub fn evaluate(&self, input: &Value) -> Result<Value, RulesError> {
        let started = Instant::now();
        let values: Vec<&Value> = self
            .input_fields
            .iter()
            .map(|p| lookup(input, p))
            .collect();
        let mut hits = Vec::new();
        for (n, row) in self.rows.iter().enumerate() {
            if n % 64 == 63 && started.elapsed() > MAX_EVAL_TIME {
                return Err(RulesError::TooSlow);
            }
            let matches = row
                .tests
                .iter()
                .zip(&values)
                .all(|(tests, value)| tests.iter().any(|t| passes(t, value)));
            if !matches {
                continue;
            }
            let mut out = Map::new();
            for (field, expr) in self.output_fields.iter().zip(&row.outputs) {
                out.insert(field.clone(), output_value(expr, input));
            }
            hits.push(Value::Object(out));
            if self.policy == Policy::First {
                break;
            }
        }
        let answer = match self.policy {
            Policy::First => hits.pop().unwrap_or(Value::Null),
            Policy::Collect => Value::Array(hits),
        };
        let size = serde_json::to_string(&answer).map_or(usize::MAX, |s| s.len());
        if size > MAX_OUTPUT_BYTES {
            return Err(RulesError::TooLarge("the answer"));
        }
        Ok(answer)
    }
}

/// Compiles `table` and evaluates it on `input` (JSON text both ways).
/// The host caches compiled tables instead; this is for one-off use.
pub fn evaluate(table: &str, input: &str) -> Result<String, RulesError> {
    let compiled = Table::compile(table)?;
    let answer = compiled.evaluate(&parse_input(input)?)?;
    serde_json::to_string(&answer).map_err(|_| invalid("the answer is not JSON"))
}

/// Parses an input text, checking its size.
pub fn parse_input(input: &str) -> Result<Value, RulesError> {
    if input.len() > MAX_INPUT_BYTES {
        return Err(RulesError::TooLarge("the input"));
    }
    serde_json::from_str(input).map_err(|_| invalid("the input is not valid JSON"))
}

fn path(field: &str) -> Result<Vec<String>, RulesError> {
    let parts: Vec<String> = field.split('.').map(str::to_owned).collect();
    let ok = parts.iter().all(|p| {
        let mut chars = p.chars();
        chars
            .next()
            .is_some_and(|c| c.is_ascii_alphabetic() || c == '_')
            && chars.all(|c| c.is_ascii_alphanumeric() || c == '_')
    });
    if ok {
        Ok(parts)
    } else {
        Err(invalid(format!(
            "field {field} is not a name or a dotted path"
        )))
    }
}

fn lookup<'a>(input: &'a Value, path: &[String]) -> &'a Value {
    path.iter()
        .try_fold(input, |v, key| v.get(key))
        .unwrap_or(&Value::Null)
}

fn passes(test: &Test, value: &Value) -> bool {
    match test {
        Test::Any => true,
        Test::Eq(want) => same(want, value),
        Test::Ne(want) => !same(want, value),
        Test::Cmp(op, bound) => value.as_f64().is_some_and(|n| match op {
            Cmp::Lt => n < *bound,
            Cmp::Le => n <= *bound,
            Cmp::Gt => n > *bound,
            Cmp::Ge => n >= *bound,
        }),
        Test::Range {
            lo,
            lo_inclusive,
            hi,
            hi_inclusive,
        } => value.as_f64().is_some_and(|n| {
            (n > *lo || (*lo_inclusive && n == *lo)) && (n < *hi || (*hi_inclusive && n == *hi))
        }),
    }
}

/// Equality that treats 1 and 1.0 alike.
fn same(a: &Value, b: &Value) -> bool {
    match (a, b) {
        (Value::Number(x), Value::Number(y)) => x.as_f64() == y.as_f64(),
        _ => a == b,
    }
}

/// Splits a cell on commas outside double or single quotes.
fn split_list(cell: &str) -> Vec<&str> {
    let mut parts = Vec::new();
    let (mut start, mut quote) = (0, None);
    for (i, c) in cell.char_indices() {
        match (quote, c) {
            (None, '"' | '\'') => quote = Some(c),
            (Some(q), c) if c == q => quote = None,
            (None, ',') => {
                parts.push(&cell[start..i]);
                start = i + 1;
            }
            _ => {}
        }
    }
    parts.push(&cell[start..]);
    parts
}

fn parse_cell(cell: &str) -> Result<Vec<Test>, String> {
    let cell = cell.trim();
    if cell.is_empty() || cell == "-" {
        return Ok(vec![Test::Any]);
    }
    split_list(cell)
        .into_iter()
        .map(|part| parse_test(part.trim()))
        .collect()
}

fn parse_test(text: &str) -> Result<Test, String> {
    for (prefix, op) in [
        ("<=", Cmp::Le),
        (">=", Cmp::Ge),
        ("<", Cmp::Lt),
        (">", Cmp::Gt),
    ] {
        if let Some(rest) = text.strip_prefix(prefix) {
            return Ok(Test::Cmp(op, number(rest.trim())?));
        }
    }
    if let Some(rest) = text.strip_prefix("!=") {
        return Ok(Test::Ne(literal(rest.trim())?));
    }
    if text.starts_with(['[', '(']) {
        return range(text);
    }
    Ok(Test::Eq(literal(text)?))
}

fn range(text: &str) -> Result<Test, String> {
    let bad = || format!("{text} is not a range like [1..5]");
    let lo_inclusive = match text.chars().next() {
        Some('[') => true,
        Some('(') => false,
        _ => return Err(bad()),
    };
    let hi_inclusive = match text.chars().last() {
        Some(']') => true,
        Some(')') => false,
        _ => return Err(bad()),
    };
    if text.len() < 2 {
        return Err(bad());
    }
    let inner = &text[1..text.len() - 1];
    let (lo, hi) = inner.split_once("..").ok_or_else(bad)?;
    Ok(Test::Range {
        lo: number(lo.trim())?,
        lo_inclusive,
        hi: number(hi.trim())?,
        hi_inclusive,
    })
}

fn number(text: &str) -> Result<f64, String> {
    text.parse::<f64>()
        .ok()
        .filter(|n| n.is_finite())
        .ok_or_else(|| format!("{text} is not a number"))
}

fn literal(text: &str) -> Result<Value, String> {
    match text {
        "true" => return Ok(Value::Bool(true)),
        "false" => return Ok(Value::Bool(false)),
        "null" => return Ok(Value::Null),
        _ => {}
    }
    if text.len() >= 2 && text.starts_with('"') && text.ends_with('"') {
        return serde_json::from_str::<String>(text)
            .map(Value::String)
            .map_err(|_| format!("{text} is not a valid string"));
    }
    if text.len() >= 2 && text.starts_with('\'') && text.ends_with('\'') {
        return Ok(Value::String(text[1..text.len() - 1].to_owned()));
    }
    let n = number(text).map_err(|_| format!("{text} is not a value the rules support"))?;
    Ok(number_value(n))
}

fn number_value(n: f64) -> Value {
    // Whole numbers stay integers so `3` answers 3, not 3.0.
    if n.fract() == 0.0 && n.abs() < 9.0e15 {
        #[allow(clippy::cast_possible_truncation)]
        return Value::Number(Number::from(n as i64));
    }
    Number::from_f64(n).map_or(Value::Null, Value::Number)
}

fn parse_output(cell: &str) -> Result<Out, String> {
    let cell = cell.trim();
    if cell.is_empty() {
        return Ok(Out::Literal(Value::Null));
    }
    if let Ok(v) = literal(cell) {
        return Ok(Out::Literal(v));
    }
    let name = cell.strip_prefix("$.").unwrap_or(cell);
    path(name).map(Out::Field).map_err(|_| {
        format!("{cell} is not a literal or a field name (calculations are not supported)")
    })
}

fn output_value(expr: &Out, input: &Value) -> Value {
    match expr {
        Out::Literal(v) => v.clone(),
        Out::Field(p) => lookup(input, p).clone(),
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    /// A one-input table whose rows are `(test, output)`.
    fn table(policy: &str, rows: &[(&str, &str)]) -> Table {
        let rules: Vec<Value> = rows
            .iter()
            .map(|(t, o)| json!({ "_id": "r", "x": t, "y": o }))
            .collect();
        let doc = json!({
            "nodes": [
                { "id": "in", "type": "inputNode" },
                { "id": "t", "type": "decisionTableNode", "content": {
                    "hitPolicy": policy,
                    "inputs": [{ "id": "x", "field": "x" }],
                    "outputs": [{ "id": "y", "field": "y" }],
                    "rules": rules } },
                { "id": "out", "type": "outputNode" }
            ],
            "edges": []
        });
        Table::compile(&doc.to_string()).unwrap()
    }

    fn first(rows: &[(&str, &str)], x: &Value) -> Value {
        table("first", rows).evaluate(&json!({ "x": x })).unwrap()
    }

    #[test]
    fn literals_and_equality() {
        let rows = [("0", "\"zero\""), ("\"a, b\"", "1"), ("true", "2")];
        assert_eq!(first(&rows, &json!(0)), json!({ "y": "zero" }));
        assert_eq!(first(&rows, &json!(0.0)), json!({ "y": "zero" }));
        assert_eq!(first(&rows, &json!("a, b")), json!({ "y": 1 }));
        assert_eq!(first(&rows, &json!(true)), json!({ "y": 2 }));
        assert_eq!(first(&rows, &json!("0")), Value::Null);
        assert_eq!(first(&[("'x'", "1")], &json!("x")), json!({ "y": 1 }));
        assert_eq!(first(&[("null", "1")], &Value::Null), json!({ "y": 1 }));
    }

    #[test]
    fn comparisons() {
        let rows = [
            ("< 5", "\"lt\""),
            ("<= 7", "\"le\""),
            ("> 20", "\"gt\""),
            (">= 10", "\"ge\""),
        ];
        assert_eq!(first(&rows, &json!(4)), json!({ "y": "lt" }));
        assert_eq!(first(&rows, &json!(5)), json!({ "y": "le" }));
        assert_eq!(first(&rows, &json!(7)), json!({ "y": "le" }));
        assert_eq!(first(&rows, &json!(10)), json!({ "y": "ge" }));
        assert_eq!(first(&rows, &json!(21)), json!({ "y": "gt" }));
        assert_eq!(first(&[("> 20", "1")], &json!(20)), Value::Null);
        assert_eq!(first(&[("> -2.5", "1")], &json!(-2)), json!({ "y": 1 }));
        // A comparison never passes on text or a missing value.
        assert_eq!(first(&[("< 5", "1")], &json!("3")), Value::Null);
        assert_eq!(first(&[("< 5", "1")], &Value::Null), Value::Null);
    }

    #[test]
    fn ranges_lists_not_and_any() {
        let closed = [("[1..5]", "1")];
        assert_eq!(first(&closed, &json!(1)), json!({ "y": 1 }));
        assert_eq!(first(&closed, &json!(5)), json!({ "y": 1 }));
        assert_eq!(first(&closed, &json!(5.1)), Value::Null);
        let open = [("(1..5)", "1")];
        assert_eq!(first(&open, &json!(1)), Value::Null);
        assert_eq!(first(&open, &json!(3)), json!({ "y": 1 }));
        let half = [("[1..5)", "1")];
        assert_eq!(first(&half, &json!(1)), json!({ "y": 1 }));
        assert_eq!(first(&half, &json!(5)), Value::Null);
        let list = [("1, [10..20], > 100, \"a\"", "1")];
        for hit in [json!(1), json!(15), json!(101), json!("a")] {
            assert_eq!(first(&list, &hit), json!({ "y": 1 }), "{hit}");
        }
        assert_eq!(first(&list, &json!(50)), Value::Null);
        assert_eq!(first(&[("!= 3", "1")], &json!(4)), json!({ "y": 1 }));
        assert_eq!(first(&[("!= 3", "1")], &json!(3)), Value::Null);
        for any in ["", "-", "  "] {
            assert_eq!(first(&[(any, "1")], &json!("whatever")), json!({ "y": 1 }));
            assert_eq!(first(&[(any, "1")], &Value::Null), json!({ "y": 1 }));
        }
    }

    #[test]
    fn hit_policies_and_no_match() {
        let rows = [("> 1", "\"a\""), ("> 5", "\"b\""), ("< 0", "\"c\"")];
        let x = json!({ "x": 9 });
        assert_eq!(
            table("first", &rows).evaluate(&x).unwrap(),
            json!({ "y": "a" })
        );
        assert_eq!(
            table("collect", &rows).evaluate(&x).unwrap(),
            json!([{ "y": "a" }, { "y": "b" }])
        );
        let none = json!({ "x": 0 });
        assert_eq!(table("first", &rows).evaluate(&none).unwrap(), Value::Null);
        assert_eq!(table("collect", &rows).evaluate(&none).unwrap(), json!([]));
        // A missing field behaves as null.
        assert_eq!(
            table("first", &rows).evaluate(&json!({})).unwrap(),
            Value::Null
        );
    }

    #[test]
    fn output_field_references_and_two_columns() {
        let doc = json!({
            "nodes": [
                { "id": "in", "type": "inputNode" },
                { "id": "t", "type": "decisionTableNode", "content": {
                    "hitPolicy": "first",
                    "inputs": [
                        { "id": "a", "field": "car.miles" },
                        { "id": "b", "field": "kind" } ],
                    "outputs": [
                        { "id": "o1", "field": "due" },
                        { "id": "o2", "field": "echo" },
                        { "id": "o3", "field": "none" } ],
                    "rules": [
                        { "a": "> 5000", "b": "\"oil\"", "o1": "true", "o2": "car.miles", "o3": "" },
                        { "a": "", "b": "", "o1": "false", "o2": "$.kind", "o3": "null" } ] } },
                { "id": "out", "type": "outputNode" }
            ]
        });
        let t = Table::compile(&doc.to_string()).unwrap();
        assert_eq!(
            t.evaluate(&json!({ "car": { "miles": 6000 }, "kind": "oil" }))
                .unwrap(),
            json!({ "due": true, "echo": 6000, "none": null })
        );
        assert_eq!(
            t.evaluate(&json!({ "car": { "miles": 6000 }, "kind": "tyre" }))
                .unwrap(),
            json!({ "due": false, "echo": "tyre", "none": null })
        );
    }

    #[test]
    fn bad_tables_are_refused_when_compiled() {
        let doc = |content: Value, extra: Option<Value>| {
            let mut nodes = vec![
                json!({ "id": "in", "type": "inputNode" }),
                json!({ "id": "t", "type": "decisionTableNode", "content": content }),
                json!({ "id": "out", "type": "outputNode" }),
            ];
            nodes.extend(extra);
            json!({ "nodes": nodes }).to_string()
        };
        let good = json!({ "inputs": [{ "id": "x", "field": "x" }],
            "outputs": [{ "id": "y", "field": "y" }], "rules": [] });
        assert!(Table::compile(&doc(good.clone(), None)).is_ok());
        assert!(Table::compile("nope").is_err());
        assert!(Table::compile("{}").is_err());
        // Other node types, a second table, a missing node.
        let function = json!({ "id": "f", "type": "functionNode" });
        assert!(Table::compile(&doc(good.clone(), Some(function))).is_err());
        let second = json!({ "id": "t2", "type": "decisionTableNode", "content": good });
        assert!(Table::compile(&doc(good.clone(), Some(second))).is_err());
        assert!(Table::compile(r#"{"nodes":[]}"#).is_err());
        // Hit policies, calculations, bad tests.
        let with = |patch: Value| {
            let mut c = good.clone();
            for (k, v) in patch.as_object().unwrap() {
                c[k] = v.clone();
            }
            doc(c, None)
        };
        assert!(Table::compile(&with(json!({ "hitPolicy": "priority" }))).is_err());
        assert!(Table::compile(&with(json!({ "hitPolicy": "collect" }))).is_ok());
        assert!(Table::compile(&with(json!({ "rules": [{ "x": "1", "y": "x + 1" }] }))).is_err());
        assert!(
            Table::compile(&with(json!({ "rules": [{ "x": "abc def", "y": "1" }] }))).is_err()
        );
        assert!(Table::compile(&with(json!({ "rules": [{ "x": "[1..", "y": "1" }] }))).is_err());
        assert!(Table::compile(&with(json!({ "rules": [{ "x": "< ", "y": "1" }] }))).is_err());
        assert!(
            Table::compile(&with(json!({ "inputs": [{ "id": "x", "field": "a b" }] }))).is_err()
        );
        assert!(Table::compile(&with(json!({ "inputs": [{ "id": "x" }] }))).is_err());
        assert!(Table::compile(&with(json!({ "inputs": [] }))).is_err());
    }

    #[test]
    fn size_limits() {
        let big = "x".repeat(MAX_INPUT_BYTES + 1);
        assert_eq!(
            parse_input(&format!("\"{big}\"")),
            Err(RulesError::TooLarge("the input"))
        );
        assert!(parse_input("{").is_err());
        assert!(Table::compile(&" ".repeat(MAX_TABLE_BYTES + 1)).is_err());
        // A collect table that answers more than the limit.
        let rows: Vec<(&str, &str)> =
            vec![("", "\"0123456789012345678901234567890123456789\""); 1900];
        assert_eq!(
            table("collect", &rows).evaluate(&json!({})),
            Err(RulesError::TooLarge("the answer"))
        );
    }

    #[test]
    fn the_templates_table() {
        let text = include_str!("../../../plugins/_template/assets/summary-status.json");
        for (open, status) in [(0, "ok"), (1, "attention"), (20, "attention"), (21, "urgent")] {
            let out = evaluate(text, &json!({ "open": open }).to_string()).unwrap();
            let out: Value = serde_json::from_str(&out).unwrap();
            assert_eq!(out, json!({ "status": status }), "open={open}");
        }
    }
}
