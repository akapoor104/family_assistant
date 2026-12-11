//! The adults in the plan.
//!
//! The first time the plugin runs for a household it adds the household's
//! adults from `members.list` (when an admin granted the `members`
//! service), labelled with their names. It also remembers each adult who
//! opens it, as it did before the service existed (DECISIONS 611), and
//! offers those people to the financial interview. Each has a label they
//! can change ("You", "Partner"). Labels are never put in the summary file,
//! which refers to people by member id only.

use fa_plugin_sdk::prelude::*;
use fa_plugin_sdk::summary_files::Person;

/// The store collection.
pub const COLLECTION: &str = "people";

/// The most people the financial interview takes.
pub const MAX: usize = fa_plugin_sdk::summary_files::financial::PEOPLE_SLOTS;

/// The longest label.
pub const LABEL_MAX: usize = 20;

/// Where the plugin notes that the household's adults were added once, so
/// someone taken out is not added back.
const META: &str = "meta";
const SEEDED: &str = "people_seeded";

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

/// Adds the household's adults once, then remembers the viewer if they are
/// an adult not yet remembered and there is room.
pub fn remember(cx: &Ctx) -> Result<()> {
    seed()?;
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

/// The first time only: adds the household's adults from `members.list`,
/// labelled with their names when a name is a valid label. Without the
/// `members` grant the list is refused and nothing changes.
pub fn seed() -> Result<()> {
    if store::get(META, SEEDED)?.is_some() {
        return Ok(());
    }
    let Ok(list) = members::list() else {
        return Ok(());
    };
    let mut known = all()?;
    for m in adults(&list) {
        if known.len() >= MAX {
            break;
        }
        if known.iter().any(|k| k.id == m.id) {
            continue;
        }
        let label = if label_ok(m.name.trim()) {
            m.name.trim().to_owned()
        } else {
            format!("Adult {}", known.len() + 1)
        };
        put(&m.id, &label)?;
        known.push(Member {
            id: m.id.clone(),
            label,
        });
    }
    store::put(META, SEEDED, &json!({ "done": true }), Put::personal())?;
    Ok(())
}

/// The adults in a member list, in its order.
fn adults(list: &[members::Member]) -> Vec<&members::Member> {
    list.iter()
        .filter(|m| matches!(m.role.as_str(), "adult" | "admin"))
        .collect()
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
    fn only_adults_are_added() {
        let m = |id: &str, role: &str| members::Member {
            id: id.into(),
            name: "Sam".into(),
            role: role.into(),
            generation: None,
            guardians: vec![],
        };
        let list = [m("m_a", "admin"), m("m_k", "child"), m("m_b", "adult")];
        let ids: Vec<&str> = adults(&list).iter().map(|m| m.id.as_str()).collect();
        assert_eq!(ids, ["m_a", "m_b"]);
    }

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
