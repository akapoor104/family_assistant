//! Contribution room for the pack's tax year.
//!
//! For each person in the file: how much of the employer plan limit and of
//! the IRA limit is already planned, and how much is left. The limits and
//! the age rules come from the pack. The "planned" amounts are the yearly
//! contributions in the financial summary (the person's own, not the
//! employer's match), not what has been paid in so far.
//!
//! The Roth IRA income phase-out is not applied: the summary has gross
//! income, not the modified adjusted gross income the rule uses, so the
//! plugin only says when income is near or past the range.

use fa_plugin_sdk::summary_files::financial::{AccountType, FilingStatus, Financial};

use crate::pack::{Limits, Pack};

/// Which limit a line is about.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Plan {
    /// 401(k) and Roth 401(k) together (also 403(b), 457 and TSP).
    Employer,
    /// Traditional and Roth IRA together.
    Ira,
}

impl Plan {
    /// A name for screens.
    #[must_use]
    pub fn title(self) -> &'static str {
        match self {
            Self::Employer => "Employer plan (401(k))",
            Self::Ira => "IRA (traditional and Roth together)",
        }
    }
}

/// One person's room in one kind of plan.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Line {
    pub member: String,
    pub plan: Plan,
    /// Age at the end of the tax year, from the birth year.
    pub age: i32,
    /// The base limit.
    pub limit: u64,
    /// The age-based catch-up that applies (0 if none).
    pub catch_up: u64,
    /// What the summary plans to put in this year.
    pub planned: u64,
}

impl Line {
    /// Limit plus catch-up.
    #[must_use]
    pub fn total_limit(&self) -> u64 {
        self.limit + self.catch_up
    }

    /// What is left under the limit.
    #[must_use]
    pub fn room(&self) -> u64 {
        self.total_limit().saturating_sub(self.planned)
    }

    /// How far over the limit the plan is.
    #[must_use]
    pub fn over_by(&self) -> u64 {
        self.planned.saturating_sub(self.total_limit())
    }
}

/// Where income stands against the Roth IRA range.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RothIncome {
    /// Below the range.
    Below,
    /// Inside it: the allowed amount may be reduced.
    Within,
    /// At or above the top of it.
    Above,
    /// The pack has no range for this filing status.
    Unknown,
}

/// The age-based catch-up for an employer plan: 60 to 63 first, then 50 and up.
#[must_use]
pub fn employer_catch_up(limits: &Limits, age: i32) -> u64 {
    match age {
        60..=63 => limits.catch_up_60_to_63,
        a if a >= 50 => limits.catch_up_50,
        _ => 0,
    }
}

/// The catch-up for an IRA: 50 and up.
#[must_use]
pub fn ira_catch_up(limits: &Limits, age: i32) -> u64 {
    if age >= 50 { limits.ira_catch_up_50 } else { 0 }
}

/// Where gross income stands against the Roth IRA range for the status.
#[must_use]
pub fn roth_income(limits: &Limits, status: FilingStatus, income: u64) -> RothIncome {
    let key = match status {
        FilingStatus::Single | FilingStatus::HeadOfHousehold => "single_or_head_of_household",
        FilingStatus::MarriedJoint => "married_joint",
        FilingStatus::MarriedSeparate => "married_separate",
        // The pack does not cover a surviving spouse (it says so).
        FilingStatus::Widowed => return RothIncome::Unknown,
    };
    match limits.roth_ranges.iter().find(|(k, _)| k == key) {
        None => RothIncome::Unknown,
        Some((_, r)) if income < r.from => RothIncome::Below,
        Some((_, r)) if income < r.to => RothIncome::Within,
        Some(_) => RothIncome::Above,
    }
}

/// The room lines for everyone in the file, or `None` if the pack has no
/// limits. A person gets an employer plan line when they have a 401(k)
/// account or work for an employer, and always an IRA line.
#[must_use]
pub fn lines(pack: &Pack, fin: &Financial) -> Option<Vec<Line>> {
    let limits = pack.limits.as_ref()?;
    let mut out = Vec::new();
    for p in &fin.people {
        let age = pack.year - i32::from(p.birth_year);
        let planned = |kinds: &[AccountType]| -> u64 {
            fin.accounts
                .iter()
                .flatten()
                .filter(|a| a.owner == p.member && kinds.contains(&a.kind))
                .map(|a| a.annual_contribution.unwrap_or(0))
                .sum()
        };
        let has_401k = fin.accounts.iter().flatten().any(|a| {
            a.owner == p.member && matches!(a.kind, AccountType::Trad401k | AccountType::Roth401k)
        });
        let employed = matches!(
            p.employment,
            Some(fa_plugin_sdk::summary_files::financial::Employment::Employed)
        );
        if has_401k || employed {
            out.push(Line {
                member: p.member.clone(),
                plan: Plan::Employer,
                age,
                limit: limits.deferral,
                catch_up: employer_catch_up(limits, age),
                planned: planned(&[AccountType::Trad401k, AccountType::Roth401k]),
            });
        }
        out.push(Line {
            member: p.member.clone(),
            plan: Plan::Ira,
            age,
            limit: limits.ira,
            catch_up: ira_catch_up(limits, age),
            planned: planned(&[AccountType::TradIra, AccountType::RothIra]),
        });
    }
    Some(out)
}

/// What the room screen does not cover, in words.
pub const NOT_COMPUTED: [&str; 5] = [
    "The reduction of a Roth IRA limit for higher income (only a warning is given).",
    "Whether a traditional IRA contribution can be deducted.",
    "That IRA contributions cannot exceed pay from work: someone with no earned income this year has no IRA room, whatever is shown.",
    "Health savings account and self-employed plan limits.",
    "Employer contributions, the plan's own rules, and contributions already made this year.",
];

#[cfg(test)]
mod tests {
    use super::*;
    use crate::pack::testing::reviewed;
    use fa_plugin_sdk::{Value, json};

    // SYNTHETIC test pack (pack::testing): employer plan 20,000, catch-up
    // 5,000 from age 50 and 10,000 at ages 60 to 63; IRA 6,000 with 1,000
    // from age 50. Roth range: single 100,000-120,000, joint 200,000-220,000.
    // The pack year is 2030, so age = 2030 - birth year.

    fn fin(status: &str, people: Value, accounts: Value) -> Financial {
        serde_json::from_value(json!({
            "household": { "filing_status": status, "state": "ZZ" },
            "people": people,
            "accounts": accounts,
        }))
        .unwrap()
    }

    #[test]
    fn worked_example_catch_up_by_age() {
        let pack = reviewed();
        let l = pack.limits.as_ref().unwrap();
        // Age 49: no catch-up. 50: 5,000 / 1,000. 59: still 5,000. 60 to 63:
        // 10,000 (employer only; the IRA stays 1,000). 64: back to 5,000.
        for (age, employer, ira) in [
            (49, 0, 0),
            (50, 5_000, 1_000),
            (59, 5_000, 1_000),
            (60, 10_000, 1_000),
            (63, 10_000, 1_000),
            (64, 5_000, 1_000),
        ] {
            assert_eq!(employer_catch_up(l, age), employer, "employer at {age}");
            assert_eq!(ira_catch_up(l, age), ira, "ira at {age}");
        }
    }

    #[test]
    fn worked_example_room_for_two_people() {
        // m_a born 1970 (age 60 in 2030), employed, 401(k) planned 18,000
        // and Roth IRA 4,000. m_b born 1995 (age 35), no employer plan,
        // traditional IRA 6,500.
        //   m_a employer: limit 20,000 + 10,000 catch-up (age 60) = 30,000;
        //                 planned 18,000; room 12,000.
        //   m_a IRA:      6,000 + 1,000 = 7,000; planned 4,000; room 3,000.
        //   m_b IRA:      6,000 + 0 = 6,000; planned 6,500; room 0, over by 500.
        let f = fin(
            "married_joint",
            json!([
                { "member": "m_a", "birth_year": 1970, "employment": "employed" },
                { "member": "m_b", "birth_year": 1995 }
            ]),
            json!([
                { "type": "traditional_401k", "owner": "m_a", "balance": 1, "annual_contribution": 18000, "employer_match_annual": 9999 },
                { "type": "roth_ira", "owner": "m_a", "balance": 1, "annual_contribution": 4000 },
                { "type": "traditional_ira", "owner": "m_b", "balance": 1, "annual_contribution": 6500 }
            ]),
        );
        let l = lines(&reviewed(), &f).unwrap();
        assert_eq!(l.len(), 3);
        assert_eq!(
            (
                l[0].plan,
                l[0].age,
                l[0].total_limit(),
                l[0].planned,
                l[0].room()
            ),
            (Plan::Employer, 60, 30_000, 18_000, 12_000)
        );
        assert_eq!(
            (l[1].plan, l[1].total_limit(), l[1].planned, l[1].room()),
            (Plan::Ira, 7_000, 4_000, 3_000)
        );
        assert_eq!(
            (
                l[2].member.as_str(),
                l[2].total_limit(),
                l[2].room(),
                l[2].over_by()
            ),
            ("m_b", 6_000, 0, 500)
        );
        // The employer's match is not counted as the person's own planned
        // amount (9,999 never appears above).
    }

    #[test]
    fn roth_two_401k_accounts_add_together_and_no_limits_means_no_lines() {
        // Traditional 7,000 + Roth 401(k) 8,000 count together: 15,000.
        let f = fin(
            "single",
            json!([{ "member": "m_a", "birth_year": 1990 }]),
            json!([
                { "type": "traditional_401k", "owner": "m_a", "balance": 1, "annual_contribution": 7000 },
                { "type": "roth_401k", "owner": "m_a", "balance": 1, "annual_contribution": 8000 }
            ]),
        );
        let l = lines(&reviewed(), &f).unwrap();
        assert_eq!((l[0].planned, l[0].room()), (15_000, 5_000));
        let mut pack = reviewed();
        pack.limits = None;
        assert!(lines(&pack, &f).is_none());
    }

    #[test]
    fn roth_income_bands() {
        let pack = reviewed();
        let l = pack.limits.as_ref().unwrap();
        let s = FilingStatus::Single;
        assert_eq!(roth_income(l, s, 99_999), RothIncome::Below);
        assert_eq!(roth_income(l, s, 100_000), RothIncome::Within);
        assert_eq!(roth_income(l, s, 119_999), RothIncome::Within);
        assert_eq!(roth_income(l, s, 120_000), RothIncome::Above);
        assert_eq!(
            roth_income(l, FilingStatus::MarriedJoint, 210_000),
            RothIncome::Within
        );
        assert_eq!(
            roth_income(l, FilingStatus::HeadOfHousehold, 130_000),
            RothIncome::Above
        );
        assert_eq!(
            roth_income(l, FilingStatus::MarriedSeparate, 5_000),
            RothIncome::Within
        );
        assert_eq!(
            roth_income(l, FilingStatus::Widowed, 1),
            RothIncome::Unknown
        );
    }
}
