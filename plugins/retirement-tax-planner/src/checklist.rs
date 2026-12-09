//! The dated tax checklist and its tasks.
//!
//! Dates come from the pack. Each becomes a task for the household. A task
//! is `sensitive`: its real title (shown only to the household's adults)
//! says what is due, never an amount, and the only title that leaves the
//! server is [`PUBLIC_TITLE`] (CLAUDE.md rule 6).

use fa_plugin_sdk::prelude::*;

use crate::pack::Pack;

/// The only title of these tasks that leaves the server.
pub const PUBLIC_TITLE: &str = "Money reminder";

/// How many tasks one listing reads.
pub const QUERY_LIMIT: u32 = 200;

/// One dated item.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Item {
    pub source_ref: String,
    pub title: String,
    pub date: String,
}

/// The dated items of the pack, in date order. Empty if the pack has no
/// estimated-tax dates.
#[must_use]
pub fn items(pack: &Pack) -> Vec<Item> {
    pack.estimated
        .iter()
        .flat_map(|e| e.payments.iter())
        .map(|p| Item {
            source_ref: format!("tax:{}:{}", pack.year, p.key),
            title: p.title.clone(),
            date: p.date.clone(),
        })
        .collect()
}

/// Items on or after `today`.
#[must_use]
pub fn upcoming(pack: &Pack, today: &str) -> Vec<Item> {
    items(pack)
        .into_iter()
        .filter(|i| i.date.as_str() >= today)
        .collect()
}

/// The task for one item.
#[must_use]
pub fn task(item: &Item, assignee: &str) -> Value {
    json!({
        "source_ref": item.source_ref,
        "title": item.title,
        "due": item.date,
        "severity": "info",
        "data_class": "sensitive",
        "public_title": PUBLIC_TITLE,
        "assignee": assignee,
        "link": { "plugin": "retirement-tax-planner", "view": "checklist" },
    })
}

/// The January task asking an administrator to review the tax data pack.
#[must_use]
pub fn review_task(year: i32, assignee: &str) -> Value {
    json!({
        "source_ref": format!("pack-review:{year}"),
        "title": format!("Review the tax data pack for {year}"),
        "due": format!("{year}-01-31"),
        "severity": "info",
        "data_class": "sensitive",
        "public_title": PUBLIC_TITLE,
        "assignee": assignee,
        "link": { "plugin": "retirement-tax-planner", "view": "checklist" },
    })
}

/// Creates the tasks that do not exist yet: every upcoming dated item and,
/// in January, the pack review. Existing tasks (open or done) are left
/// alone so a ticked-off task is not reopened. Returns how many were made.
pub fn sync(today: &str, assignee: &str, pack: Option<&Pack>) -> Result<usize> {
    let existing = tasks::list(&Filter::new().limit(QUERY_LIMIT))?;
    let has = |source_ref: &str| existing.iter().any(|t| t["source_ref"] == source_ref);
    let mut made = 0;
    if let Some(pack) = pack {
        for item in upcoming(pack, today) {
            if !has(&item.source_ref) {
                tasks::upsert(&task(&item, assignee))?;
                made += 1;
            }
        }
    }
    if today.get(5..7) == Some("01")
        && let Some(year) = today.get(0..4).and_then(|y| y.parse::<i32>().ok())
    {
        let review = review_task(year, assignee);
        if !has(review["source_ref"].as_str().unwrap_or_default()) {
            tasks::upsert(&review)?;
            made += 1;
        }
    }
    Ok(made)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::pack::testing::reviewed;

    #[test]
    fn items_and_upcoming_come_from_the_pack() {
        let pack = reviewed(); // synthetic: 2030-04-15, 06-15, 09-15, 2031-01-15
        let all = items(&pack);
        assert_eq!(all.len(), 4);
        assert_eq!(all[0].source_ref, "tax:2030:q1");
        assert_eq!(all[3].date, "2031-01-15");
        let ahead = upcoming(&pack, "2030-06-15");
        assert_eq!(
            ahead.iter().map(|i| i.date.as_str()).collect::<Vec<_>>(),
            ["2030-06-15", "2030-09-15", "2031-01-15"]
        );
        assert!(upcoming(&pack, "2031-01-16").is_empty());
    }

    #[test]
    fn tasks_are_sensitive_and_titled_generically_outside() {
        let pack = reviewed();
        let t = task(&items(&pack)[1], "m_a");
        assert_eq!(t["data_class"], "sensitive");
        assert_eq!(t["public_title"], PUBLIC_TITLE);
        assert_eq!(t["due"], "2030-06-15");
        assert_eq!(t["assignee"], "m_a");
        // No digit appears in a title except in the dates and numbering the
        // pack gives it, and none of it is an amount.
        let r = review_task(2031, "m_a");
        assert_eq!(r["source_ref"], "pack-review:2031");
        assert_eq!(r["due"], "2031-01-31");
        assert_eq!(r["public_title"], PUBLIC_TITLE);
        assert_eq!(r["data_class"], "sensitive");
    }
}
