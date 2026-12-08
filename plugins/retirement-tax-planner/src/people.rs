//! The adults in the plan.
//!
//! Contract 0.1 gives a plugin no list of household members (DECISIONS 477,
//! 610), only `ctx.viewer`. So the plugin remembers each adult who opens it
//! and offers those people to the financial interview. Each has a label
//! they can change ("You", "Partner"). Labels are never put in the summary
//! file, which refers to people by member id only.

use fa_plugin_sdk::prelude::*;
use fa_plugin_sdk::summary_files::Person;

/// The store collection.
pub const COLLECTION: &str = "people";

/// The most people the financial interview takes.
pub const MAX: usize = fa_plugin_sdk::summary_files::financial::PEOPLE_SLOTS;

/// The longest label.
pub const LABEL_MAX: usize = 20;

/// An adult in the plan.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Member {
    pub id: String,
    pub label: String,
}

/// Everyone remembered, oldest first.
pub fn all() -> Result<Vec<Member>> {
    let records = store::query(COLLECTION, &Filter::new().order_by("$created_at").limit(50))?;
    Ok(records
        .iter()
        .map(|r| Member {
            id: r.id.clone(),
            label: r.str("label").to_owned(),
        })
        .collect())
}

/// People as the summary file module wants them.
pub fn for_summary_files() -> Result<Vec<Person>> {
    Ok(all()?
        .into_iter()
        .map(|m| Person::new(m.id, m.label))
        .collect())
}

/// Remembers the viewer if they are an adult not yet remembered and there
/// is room. Does nothing for the core's own calls.
pub fn remember(cx: &Ctx) -> Result<()> {
    if cx.is_system() || !matches!(cx.role.as_str(), "adult" | "admin") {
        return Ok(());
    }
    if store::get(COLLECTION, &cx.viewer)?.is_some() {
        return Ok(());
    }
    let known = all()?;
    if known.len() >= MAX {
        return Ok(());
    }
    let label = format!("Adult {}", known.len() + 1);
    put(&cx.viewer, &label)
}

fn put(id: &str, label: &str) -> Result<()> {
    // Sensitive (encrypted, never leaves the server) but not private: every
    // adult of the household may see who is in the plan.
    store::put(COLLECTION, id, &json!({ "label": label }), Put::sensitive())
}

/// Whether `label` is acceptable: 1 to [`LABEL_MAX`] letters, spaces,
/// hyphens or apostrophes. No digits, so no figure or number can ride in it.
#[must_use]
pub fn label_ok(label: &str) -> bool {
    let n = label.chars().count();
    (1..=LABEL_MAX).contains(&n)
        && label
            .chars()
            .all(|c| c.is_alphabetic() || matches!(c, ' ' | '-' | '\''))
}

/// Changes a remembered person's label.
pub fn set_label(id: &str, label: &str) -> Result<()> {
    let label = label.trim();
    if !label_ok(label) {
        return Err(Error::invalid(
            "a label is 1 to 20 letters, spaces, hyphens or apostrophes",
        ));
    }
    if store::get(COLLECTION, id)?.is_none() {
        return Err(Error::invalid("that person is not in the plan"));
    }
    put(id, label)
}

/// Forgets a person (for example someone who only looked in once).
pub fn forget(id: &str) -> Result<()> {
    if store::delete(COLLECTION, id)? {
        Ok(())
    } else {
        Err(Error::invalid("that person is not in the plan"))
    }
}

/// Who household tasks go to: the first adult remembered.
pub fn assignee() -> Result<Option<String>> {
    Ok(all()?.into_iter().next().map(|m| m.id))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn labels() {
        assert!(label_ok("You"));
        assert!(label_ok("Mum's"));
        assert!(label_ok("Jo-Ann"));
        assert!(!label_ok(""));
        assert!(!label_ok("a@b"));
        assert!(!label_ok("Partner 2"));
        assert!(!label_ok("12345"));
        assert!(!label_ok(&"x".repeat(21)));
    }
}
