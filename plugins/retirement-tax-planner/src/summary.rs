//! The summary card and the review report.
//!
//! Status words only: whether the plan file is up to date. No amount, no
//! account, no age, no date of birth (manifest `safe_fields`: `status`,
//! `plan_state`).

use fa_plugin_sdk::prelude::*;
use fa_plugin_sdk::summary_files::SummaryFiles;

use crate::dates::Date;

/// A file older than this many days "needs an update".
pub const STALE_DAYS: i64 = 365;

/// Where the household's plan stands.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PlanState {
    /// No financial summary yet.
    None,
    /// A summary from the last year.
    UpToDate,
    /// A summary more than a year old.
    NeedsUpdate,
}

impl PlanState {
    /// The state for a file made `as_of` and today's date.
    #[must_use]
    pub fn of(as_of: Option<&str>, today: &str) -> Self {
        let Some(as_of) = as_of else {
            return Self::None;
        };
        match (Date::parse(as_of), Date::parse(today)) {
            (Some(a), Some(t)) if a.days_until(t) > STALE_DAYS => Self::NeedsUpdate,
            _ => Self::UpToDate,
        }
    }

    /// Words for the card.
    #[must_use]
    pub fn words(self) -> &'static str {
        match self {
            Self::None => "no plan yet",
            Self::UpToDate => "plan up to date",
            Self::NeedsUpdate => "file needs an update",
        }
    }
}

/// The `as_of` date of the newest financial file, if any.
pub fn latest_as_of() -> Result<Option<String>> {
    let sf = SummaryFiles::financial(Vec::new());
    Ok(sf.latest_financial()?.map(|s| s.file.as_of))
}

/// The card others see.
pub fn summary(cx: &Ctx) -> Result<Value> {
    let state = PlanState::of(latest_as_of()?.as_deref(), cx.today());
    let (status, headline) = match state {
        PlanState::None => (Status::None, "No plan yet"),
        PlanState::UpToDate => (Status::Ok, "Plan up to date"),
        PlanState::NeedsUpdate => (Status::Attention, "File needs an update"),
    };
    Ok(ui::summary(
        status,
        headline,
        vec![("Plan state", state.words().to_owned())],
    ))
}

/// A report section in words only.
pub fn report(cx: &Ctx, period: &str) -> Result<Value> {
    let state = PlanState::of(latest_as_of()?.as_deref(), cx.today());
    let (highlights, next_steps): (Vec<&str>, Vec<&str>) = match state {
        PlanState::None => (
            vec![],
            vec!["Build the financial summary with the interview or by importing a file."],
        ),
        PlanState::UpToDate => (vec!["The financial summary is up to date."], vec![]),
        PlanState::NeedsUpdate => (
            vec![],
            vec!["Update the financial summary so the projection reflects today."],
        ),
    };
    Ok(json!({
        "period": period,
        "title": "Retirement and tax",
        "highlights": highlights,
        "numbers": [],
        "next_steps": next_steps,
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn plan_state_by_age_of_the_file() {
        // 2026-12-01 to 2027-12-01 is 365 days: still up to date. One more
        // day makes it stale.
        assert_eq!(PlanState::of(None, "2027-01-01"), PlanState::None);
        assert_eq!(
            PlanState::of(Some("2026-12-01"), "2027-12-01"),
            PlanState::UpToDate
        );
        assert_eq!(
            PlanState::of(Some("2026-12-01"), "2027-12-02"),
            PlanState::NeedsUpdate
        );
        assert_eq!(
            PlanState::of(Some("2027-01-01"), "2027-01-01"),
            PlanState::UpToDate
        );
    }

    #[test]
    fn the_words_have_no_digits() {
        for s in [PlanState::None, PlanState::UpToDate, PlanState::NeedsUpdate] {
            assert!(!s.words().chars().any(|c| c.is_ascii_digit()));
        }
    }
}
