//! A builder for store and task filters (`schemas/store-filter.schema.json`).

use serde_json::{Map, Value, json};

/// Conditions (all must hold), ordering and a limit. `Filter::new()` matches
/// everything (up to 100 results).
///
/// Fields are body paths (`status`, `next.due`) or `$id`, `$created_at`,
/// `$updated_at`.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Filter {
    conditions: Vec<Value>,
    order: Vec<Value>,
    limit: Option<u32>,
}

impl Filter {
    /// Matches everything.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    fn cond(mut self, field: &str, op: &str, value: Value) -> Self {
        self.conditions
            .push(json!({ "field": field, "op": op, "value": value }));
        self
    }

    /// `field == value`.
    #[must_use]
    pub fn eq(self, field: &str, value: impl Into<Value>) -> Self {
        self.cond(field, "eq", value.into())
    }

    /// `field != value` (also matches when the field is missing).
    #[must_use]
    pub fn ne(self, field: &str, value: impl Into<Value>) -> Self {
        self.cond(field, "ne", value.into())
    }

    /// `field < value` (two numbers or two strings).
    #[must_use]
    pub fn lt(self, field: &str, value: impl Into<Value>) -> Self {
        self.cond(field, "lt", value.into())
    }

    /// `field <= value`.
    #[must_use]
    pub fn le(self, field: &str, value: impl Into<Value>) -> Self {
        self.cond(field, "le", value.into())
    }

    /// `field > value`.
    #[must_use]
    pub fn gt(self, field: &str, value: impl Into<Value>) -> Self {
        self.cond(field, "gt", value.into())
    }

    /// `field >= value`.
    #[must_use]
    pub fn ge(self, field: &str, value: impl Into<Value>) -> Self {
        self.cond(field, "ge", value.into())
    }

    /// `field` equals one of `values`.
    #[must_use]
    pub fn is_in(self, field: &str, values: Vec<Value>) -> Self {
        self.cond(field, "in", Value::Array(values))
    }

    /// `field` is present (`true`) or absent (`false`).
    #[must_use]
    pub fn exists(self, field: &str, present: bool) -> Self {
        self.cond(field, "exists", Value::Bool(present))
    }

    /// Sort ascending by `field` (after any earlier sort keys).
    #[must_use]
    pub fn order_by(mut self, field: &str) -> Self {
        self.order.push(json!({ "field": field, "dir": "asc" }));
        self
    }

    /// Sort descending by `field`.
    #[must_use]
    pub fn order_by_desc(mut self, field: &str) -> Self {
        self.order.push(json!({ "field": field, "dir": "desc" }));
        self
    }

    /// At most `n` results (1 to 1000).
    #[must_use]
    pub fn limit(mut self, n: u32) -> Self {
        self.limit = Some(n);
        self
    }

    /// The filter as JSON.
    #[must_use]
    pub fn to_json(&self) -> Value {
        let mut map = Map::new();
        if !self.conditions.is_empty() {
            map.insert("where".into(), Value::Array(self.conditions.clone()));
        }
        if !self.order.is_empty() {
            map.insert("order_by".into(), Value::Array(self.order.clone()));
        }
        if let Some(n) = self.limit {
            map.insert("limit".into(), json!(n));
        }
        Value::Object(map)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn builds_the_documented_shape() {
        assert_eq!(Filter::new().to_json(), json!({}));
        assert_eq!(
            Filter::new()
                .eq("status", "open")
                .lt("next.due", "2027-04-01")
                .exists("tags", true)
                .order_by("next.due")
                .order_by_desc("$updated_at")
                .limit(20)
                .to_json(),
            json!({
                "where": [
                    { "field": "status", "op": "eq", "value": "open" },
                    { "field": "next.due", "op": "lt", "value": "2027-04-01" },
                    { "field": "tags", "op": "exists", "value": true }
                ],
                "order_by": [ { "field": "next.due", "dir": "asc" }, { "field": "$updated_at", "dir": "desc" } ],
                "limit": 20
            })
        );
    }
}
