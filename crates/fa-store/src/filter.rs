//! Record filters (`schemas/store-filter.schema.json`, DECISIONS 74).
//!
//! Evaluated in Rust over decrypted bodies, so sensitive records filter the
//! same way as others.

use std::cmp::Ordering;

use serde::Deserialize;
use serde_json::Value;

use crate::StoreError;

/// Default and largest number of results.
pub const DEFAULT_LIMIT: usize = 100;
/// Largest `limit` a filter may ask for.
pub const MAX_LIMIT: usize = 1000;

/// A comparison.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Op {
    /// Equal JSON values.
    Eq,
    /// Not equal (a missing field counts as not equal).
    Ne,
    /// Less than.
    Lt,
    /// Less than or equal.
    Le,
    /// Greater than.
    Gt,
    /// Greater than or equal.
    Ge,
    /// Equal to one of an array.
    In,
    /// Present (`true`) or absent (`false`).
    Exists,
}

/// One condition.
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Condition {
    /// Body path or `$id`, `$created_at`, `$updated_at`.
    pub field: String,
    /// Comparison.
    pub op: Op,
    /// Value to compare with.
    #[serde(default)]
    pub value: Value,
}

/// Sort direction.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Dir {
    /// Smallest first.
    #[default]
    Asc,
    /// Largest first.
    Desc,
}

/// One sort key.
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct OrderBy {
    /// Field to sort on.
    pub field: String,
    /// Direction.
    #[serde(default)]
    pub dir: Dir,
}

/// A parsed filter. `Filter::default()` matches everything.
#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Filter {
    /// All must hold.
    #[serde(default, rename = "where")]
    pub conditions: Vec<Condition>,
    /// Sort keys, applied in order. Without any, results come in id order.
    #[serde(default)]
    pub order_by: Vec<OrderBy>,
    /// Most results.
    #[serde(default)]
    pub limit: Option<usize>,
}

/// Something a filter can look at: a body plus the record's own fields.
pub(crate) trait Fields {
    fn special(&self, name: &str) -> Option<Value>;
    fn body(&self) -> &Value;
}

impl Filter {
    /// Parses and checks a filter from JSON.
    pub fn from_json(value: &Value) -> Result<Self, StoreError> {
        if !value.is_object() {
            return Err(StoreError::Invalid("filter must be a JSON object"));
        }
        let filter: Self = serde_json::from_value(value.clone())
            .map_err(|_| StoreError::Invalid("filter is not of the documented form"))?;
        for field in filter
            .conditions
            .iter()
            .map(|c| &c.field)
            .chain(filter.order_by.iter().map(|o| &o.field))
        {
            check_field(field)?;
        }
        for c in &filter.conditions {
            match c.op {
                Op::In if !c.value.is_array() => {
                    return Err(StoreError::Invalid("`in` needs an array"));
                }
                Op::Exists if !(c.value.is_boolean() || c.value.is_null()) => {
                    return Err(StoreError::Invalid("`exists` takes true or false"));
                }
                _ => {}
            }
        }
        if filter.limit.is_some_and(|l| l == 0 || l > MAX_LIMIT) {
            return Err(StoreError::Invalid("limit must be 1 to 1000"));
        }
        Ok(filter)
    }

    /// The effective limit.
    #[must_use]
    pub fn limit(&self) -> usize {
        self.limit.unwrap_or(DEFAULT_LIMIT)
    }

    pub(crate) fn matches(&self, item: &impl Fields) -> bool {
        self.conditions.iter().all(|c| {
            let actual = lookup(item, &c.field);
            match c.op {
                Op::Eq => actual.as_ref() == Some(&c.value),
                Op::Ne => actual.as_ref() != Some(&c.value),
                Op::Lt => compare(actual.as_ref(), &c.value) == Some(Ordering::Less),
                Op::Le => matches!(
                    compare(actual.as_ref(), &c.value),
                    Some(Ordering::Less | Ordering::Equal)
                ),
                Op::Gt => compare(actual.as_ref(), &c.value) == Some(Ordering::Greater),
                Op::Ge => matches!(
                    compare(actual.as_ref(), &c.value),
                    Some(Ordering::Greater | Ordering::Equal)
                ),
                Op::In => c
                    .value
                    .as_array()
                    .is_some_and(|options| actual.as_ref().is_some_and(|a| options.contains(a))),
                Op::Exists => actual.is_some() == c.value.as_bool().unwrap_or(true),
            }
        })
    }

    /// Sorts and truncates in place.
    pub(crate) fn finish<T: Fields>(&self, items: &mut Vec<T>) {
        if !self.order_by.is_empty() {
            items.sort_by(|a, b| {
                for key in &self.order_by {
                    let order = sort_order(
                        lookup(a, &key.field).as_ref(),
                        lookup(b, &key.field).as_ref(),
                    );
                    let order = if key.dir == Dir::Desc {
                        order.reverse()
                    } else {
                        order
                    };
                    if order != Ordering::Equal {
                        return order;
                    }
                }
                Ordering::Equal
            });
        }
        items.truncate(self.limit());
    }
}

fn check_field(field: &str) -> Result<(), StoreError> {
    if matches!(field, "$id" | "$created_at" | "$updated_at") {
        return Ok(());
    }
    let parts: Vec<&str> = field.split('.').collect();
    let ok = parts.len() <= 4
        && parts.iter().all(|p| {
            !p.is_empty()
                && p.len() <= 64
                && p.starts_with(|c: char| c.is_ascii_alphabetic() || c == '_')
                && p.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_')
        });
    if ok {
        Ok(())
    } else {
        Err(StoreError::Invalid("filter field is not a body path"))
    }
}

fn lookup(item: &impl Fields, field: &str) -> Option<Value> {
    if let Some(name) = field.strip_prefix('$') {
        return item.special(name);
    }
    let mut value = item.body();
    for part in field.split('.') {
        value = value.as_object()?.get(part)?;
    }
    Some(value.clone())
}

/// Ordered comparison: two numbers or two strings; anything else does not compare.
fn compare(actual: Option<&Value>, expected: &Value) -> Option<Ordering> {
    match (actual?, expected) {
        (Value::Number(a), Value::Number(b)) => a.as_f64()?.partial_cmp(&b.as_f64()?),
        (Value::String(a), Value::String(b)) => Some(a.cmp(b)),
        _ => None,
    }
}

/// Total order for sorting: missing, null, booleans, numbers, strings, then
/// arrays and objects (equal to each other).
fn sort_order(a: Option<&Value>, b: Option<&Value>) -> Ordering {
    fn rank(v: Option<&Value>) -> u8 {
        match v {
            None => 0,
            Some(Value::Null) => 1,
            Some(Value::Bool(_)) => 2,
            Some(Value::Number(_)) => 3,
            Some(Value::String(_)) => 4,
            Some(_) => 5,
        }
    }
    match (a, b) {
        (Some(Value::Bool(x)), Some(Value::Bool(y))) => x.cmp(y),
        (Some(Value::Number(x)), Some(Value::Number(y))) => x
            .as_f64()
            .zip(y.as_f64())
            .and_then(|(x, y)| x.partial_cmp(&y))
            .unwrap_or(Ordering::Equal),
        (Some(Value::String(x)), Some(Value::String(y))) => x.cmp(y),
        _ => rank(a).cmp(&rank(b)),
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    struct Item(&'static str, Value);
    impl Fields for Item {
        fn special(&self, name: &str) -> Option<Value> {
            (name == "id").then(|| json!(self.0))
        }
        fn body(&self) -> &Value {
            &self.1
        }
    }

    fn items() -> Vec<Item> {
        vec![
            Item(
                "a",
                json!({ "status": "open", "n": 3, "due": "2027-03-01", "next": { "km": 10 } }),
            ),
            Item(
                "b",
                json!({ "status": "done", "n": 1, "due": "2027-01-01" }),
            ),
            Item("c", json!({ "status": "open", "n": 2, "tags": ["x"] })),
        ]
    }

    fn run(filter: Value) -> Vec<&'static str> {
        let filter = Filter::from_json(&filter).unwrap();
        let mut found: Vec<Item> = items().into_iter().filter(|i| filter.matches(i)).collect();
        filter.finish(&mut found);
        found.iter().map(|i| i.0).collect()
    }

    #[test]
    fn conditions() {
        assert_eq!(run(json!({})), ["a", "b", "c"]);
        assert_eq!(
            run(json!({ "where": [{ "field": "status", "op": "eq", "value": "open" }] })),
            ["a", "c"]
        );
        assert_eq!(
            run(json!({ "where": [{ "field": "status", "op": "ne", "value": "open" }] })),
            ["b"]
        );
        assert_eq!(
            run(json!({ "where": [{ "field": "n", "op": "ge", "value": 2 }] })),
            ["a", "c"]
        );
        assert_eq!(
            run(json!({ "where": [{ "field": "n", "op": "lt", "value": 2.5 }] })),
            ["b", "c"]
        );
        assert_eq!(
            run(json!({ "where": [{ "field": "due", "op": "le", "value": "2027-02-01" }] })),
            ["b"]
        );
        // A number never compares with a string.
        assert!(run(json!({ "where": [{ "field": "due", "op": "gt", "value": 5 }] })).is_empty());
        assert_eq!(
            run(json!({ "where": [{ "field": "n", "op": "in", "value": [1, 3] }] })),
            ["a", "b"]
        );
        assert_eq!(
            run(json!({ "where": [{ "field": "tags", "op": "exists", "value": true }] })),
            ["c"]
        );
        assert_eq!(
            run(json!({ "where": [{ "field": "tags", "op": "exists", "value": false }] })),
            ["a", "b"]
        );
        assert_eq!(
            run(json!({ "where": [{ "field": "next.km", "op": "gt", "value": 5 }] })),
            ["a"]
        );
        assert_eq!(
            run(json!({ "where": [{ "field": "$id", "op": "eq", "value": "b" }] })),
            ["b"]
        );
    }

    #[test]
    fn ordering_and_limit() {
        assert_eq!(
            run(json!({ "order_by": [{ "field": "n" }] })),
            ["b", "c", "a"]
        );
        assert_eq!(
            run(json!({ "order_by": [{ "field": "n", "dir": "desc" }], "limit": 2 })),
            ["a", "c"]
        );
        // Missing sorts first.
        assert_eq!(
            run(json!({ "order_by": [{ "field": "due" }] })),
            ["c", "b", "a"]
        );
        assert_eq!(
            run(json!({ "order_by": [{ "field": "status" }, { "field": "n", "dir": "desc" }] })),
            ["b", "a", "c"]
        );
    }

    #[test]
    fn refuses_bad_filters() {
        for bad in [
            json!({ "where": [{ "field": "a; drop", "op": "eq", "value": 1 }] }),
            json!({ "where": [{ "field": "a", "op": "like", "value": 1 }] }),
            json!({ "where": [{ "field": "a", "op": "in", "value": 1 }] }),
            json!({ "where": [{ "field": "a.b.c.d.e", "op": "eq", "value": 1 }] }),
            json!({ "where": [{ "field": "$secret", "op": "eq", "value": 1 }] }),
            json!({ "limit": 0 }),
            json!({ "limit": 1001 }),
            json!({ "sort": [] }),
            json!([]),
        ] {
            assert!(Filter::from_json(&bad).is_err(), "{bad} accepted");
        }
    }
}
