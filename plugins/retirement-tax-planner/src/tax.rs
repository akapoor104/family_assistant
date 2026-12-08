//! The federal income tax estimate for one tax year.
//!
//! Plain integer arithmetic in cents (a whole-dollar amount times a
//! whole-percent rate is a whole number of cents, so nothing rounds until
//! it is shown). Every figure comes from the pack; the code holds none.
//!
//! What it does: ordinary income tax on wages and all other income taken
//! as ordinary, after the standard deduction and pre-tax 401(k)
//! contributions. What it does not: state tax, credits, payroll or
//! self-employment tax, alternative minimum tax, preferential rates on
//! gains and dividends, itemizing, the tax on Social Security benefits, the
//! deduction for IRA or HSA contributions. [`NOT_COMPUTED`] says so on
//! screen.

use fa_plugin_sdk::summary_files::financial::{AccountType, FilingStatus, Financial};

use crate::dates::Date;
use crate::pack::{Bracket, Estimated, Pack};

/// What the estimate leaves out, in plain words. Shown with every estimate.
pub const NOT_COMPUTED: [&str; 10] = [
    "State and local income tax.",
    "Credits of any kind, such as the child tax credit.",
    "Payroll tax and self-employment tax.",
    "Alternative minimum tax.",
    "Lower rates on long-term gains and qualified dividends: all income is taxed here as ordinary income.",
    "Itemized deductions: the standard deduction is used.",
    "Tax on Social Security benefits, and deductions for IRA or health savings contributions.",
    "Deductions added by recent law beyond the standard deduction, such as the extra deduction for people 65 or older, so the estimate may be too high for them.",
    "Withholding still to come from paychecks later this year: only what your summary says was paid so far is compared.",
    "Anything not in your financial summary, and any year but the one in the data pack.",
];

/// Why an estimate cannot be made.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Missing {
    /// The file has no income section.
    Income,
    /// The pack has no tax tables or deductions.
    Tables,
}

impl Missing {
    /// A sentence for the screen.
    #[must_use]
    pub fn sentence(self) -> &'static str {
        match self {
            Self::Income => {
                "Your financial summary has no income section, so there is nothing to estimate. Add your yearly income to the summary."
            }
            Self::Tables => {
                "The tax data pack has no income tax tables, so the estimate cannot be made."
            }
        }
    }
}

/// The key of the pack tables a filing status uses. A qualifying surviving
/// spouse uses the married-filing-jointly tables (their own heading in the
/// source).
#[must_use]
pub fn status_key(status: FilingStatus) -> &'static str {
    match status {
        FilingStatus::Single => "single",
        FilingStatus::MarriedJoint | FilingStatus::Widowed => "married_joint",
        FilingStatus::MarriedSeparate => "married_separate",
        FilingStatus::HeadOfHousehold => "head_of_household",
    }
}

/// Tax in cents on `taxable` dollars: each slice of income between two
/// thresholds, times that slice's rate.
#[must_use]
pub fn bracket_tax_cents(brackets: &[Bracket], taxable: u64) -> u64 {
    let mut cents = 0;
    for (i, b) in brackets.iter().enumerate() {
        let top = brackets.get(i + 1).map_or(u64::MAX, |n| n.over);
        let slice = taxable.min(top).saturating_sub(b.over);
        cents += slice * b.rate_percent;
    }
    cents
}

/// The rate on the last dollar of `taxable`.
#[must_use]
pub fn marginal_percent(brackets: &[Bracket], taxable: u64) -> u64 {
    brackets
        .iter()
        .rev()
        .find(|b| taxable > b.over)
        .or(brackets.first())
        .map_or(0, |b| b.rate_percent)
}

/// The result of the estimate, with the steps that led to it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Estimate {
    pub tax_year: i32,
    pub status_key: &'static str,
    pub gross: u64,
    /// Pre-tax 401(k) contributions taken off wages.
    pub pretax: u64,
    pub standard_deduction: u64,
    /// Extra deduction for people 65 or older, and how many.
    pub aged_extra: u64,
    pub aged_people: u64,
    pub taxable: u64,
    pub tax_cents: u64,
    pub marginal_percent: u64,
}

impl Estimate {
    /// Tax as a share of gross income, in tenths of a percent.
    #[must_use]
    pub fn effective_tenths(&self) -> u64 {
        // cents / (dollars * 100) = fraction; times 1000 for tenths of a
        // percent, rounded to nearest.
        (self.tax_cents * 10 + self.gross / 2)
            .checked_div(self.gross)
            .unwrap_or(0)
    }
}

/// Estimates the tax for the pack's tax year.
///
/// Steps: gross income, minus pre-tax 401(k) contributions (capped at
/// wages), minus the standard deduction (plus the extra amount for each
/// person who is 65 or older by the end of the year, from birth year
/// only), floored at zero, then the bracket tax.
pub fn estimate(pack: &Pack, fin: &Financial) -> Result<Estimate, Missing> {
    let income = fin.income.as_ref().ok_or(Missing::Income)?;
    let key = status_key(fin.household.filing_status);
    let tables = pack.income_tax.as_ref().ok_or(Missing::Tables)?;
    let brackets = pack.brackets(key).ok_or(Missing::Tables)?;
    let standard = pack.standard_deduction(key).ok_or(Missing::Tables)?;

    let gross = income.gross_annual;
    let wages = income
        .by_type
        .as_ref()
        .and_then(|t| t.wages)
        .unwrap_or(gross);
    let contributed: u64 = fin
        .accounts
        .iter()
        .flatten()
        .filter(|a| a.kind == AccountType::Trad401k)
        .map(|a| a.annual_contribution.unwrap_or(0))
        .sum();
    let pretax = contributed.min(wages);

    let aged_people = fin
        .people
        .iter()
        .filter(|p| pack.year - i32::from(p.birth_year) >= 65)
        .count() as u64;
    let unmarried = matches!(
        fin.household.filing_status,
        FilingStatus::Single | FilingStatus::HeadOfHousehold
    );
    let each = if unmarried {
        tables.aged_unmarried
    } else {
        tables.aged_married
    };
    let aged_extra = aged_people * each;

    let taxable = gross
        .saturating_sub(pretax)
        .saturating_sub(standard + aged_extra);
    Ok(Estimate {
        tax_year: pack.year,
        status_key: key,
        gross,
        pretax,
        standard_deduction: standard,
        aged_extra,
        aged_people,
        taxable,
        tax_cents: bracket_tax_cents(brackets, taxable),
        marginal_percent: marginal_percent(brackets, taxable),
    })
}

/// How the estimate compares with what was already paid.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Comparison {
    /// Withholding plus estimated payments so far, in cents.
    pub paid_cents: u64,
    /// Estimate minus paid; negative means more than the estimate was paid.
    pub remaining_cents: i64,
    /// The amount that avoids a penalty under the current-year rule, cents.
    pub required_cents: u64,
    /// How much more must be paid to reach it, cents.
    pub needed_more_cents: u64,
    /// Whether the amount still owed is under the pack's no-penalty limit.
    pub owes_under_limit: bool,
    /// Payment dates still ahead (today or later).
    pub dates_ahead: Vec<String>,
    /// An even split of `needed_more_cents` over those dates, rounded up.
    pub per_date_cents: u64,
}

/// Compares `tax_cents` with the dollars paid so far, using the pack's
/// estimated-tax rules and dates.
#[must_use]
pub fn compare(
    est: &Estimated,
    tax_cents: u64,
    withholding: u64,
    estimated_paid: u64,
    today: &str,
) -> Comparison {
    let paid_cents = (withholding + estimated_paid) * 100;
    let remaining_cents = i64::try_from(tax_cents).unwrap_or(i64::MAX)
        - i64::try_from(paid_cents).unwrap_or(i64::MAX);
    let required_cents = (tax_cents * est.current_year_percent).div_ceil(100);
    let needed_more_cents = required_cents.saturating_sub(paid_cents);
    let dates_ahead: Vec<String> = est
        .payments
        .iter()
        .filter(|p| Date::parse(&p.date).is_some() && p.date.as_str() >= today)
        .map(|p| p.date.clone())
        .collect();
    let per_date_cents = if dates_ahead.is_empty() {
        0
    } else {
        needed_more_cents.div_ceil(dates_ahead.len() as u64)
    };
    Comparison {
        paid_cents,
        remaining_cents,
        required_cents,
        needed_more_cents,
        owes_under_limit: remaining_cents
            < i64::try_from(est.no_penalty_if_owed_under * 100).unwrap_or(i64::MAX),
        dates_ahead,
        per_date_cents,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::pack::testing::reviewed;
    use fa_plugin_sdk::{Value, json};

    // All figures below are from the SYNTHETIC test pack (pack::testing):
    //   single           10% to 10,000; 20% to 50,000; 30% above
    //   married_joint    10% to 20,000; 20% to 100,000; 30% above
    //   head_of_household 10% to 15,000; 20% to 70,000; 30% above
    //   standard deduction: single 10,000, joint 20,000, head 15,000
    //   extra for each person 65 or older: married 1,000, unmarried 1,500
    //   pays 90% of the current year's tax; no penalty if under 1,000 owed

    fn fin(status: &str, gross: u64, accounts: Value, people: Value) -> Financial {
        serde_json::from_value(json!({
            "household": { "filing_status": status, "state": "ZZ" },
            "people": people,
            "income": { "gross_annual": gross },
            "accounts": accounts,
        }))
        .unwrap()
    }

    fn person(member: &str, birth_year: u32) -> Value {
        json!({ "member": member, "birth_year": birth_year })
    }

    #[test]
    fn worked_example_single_with_401k() {
        // Single, born 1990 (age 40 in 2030), gross 60,000, puts 5,000 in a
        // traditional 401(k).
        //   taxable = 60,000 - 5,000 - 10,000                  = 45,000
        //   tax     = 10,000 x 10%                              =  1,000
        //           + (45,000 - 10,000) x 20% = 35,000 x 20%    =  7,000
        //                                                      =  8,000.00
        //   marginal rate 20%; effective 8,000 / 60,000 = 13.3%
        let f = fin(
            "single",
            60_000,
            json!([{ "type": "traditional_401k", "owner": "m_a", "balance": 1, "annual_contribution": 5000 }]),
            json!([person("m_a", 1990)]),
        );
        let e = estimate(&reviewed(), &f).unwrap();
        assert_eq!(
            (e.pretax, e.standard_deduction, e.taxable),
            (5_000, 10_000, 45_000)
        );
        assert_eq!(e.tax_cents, 800_000);
        assert_eq!(e.marginal_percent, 20);
        assert_eq!(e.effective_tenths(), 133);
        assert_eq!(e.aged_people, 0);
    }

    #[test]
    fn worked_example_joint_both_65_or_older() {
        // Married filing jointly, both born 1960 (age 70 in 2030), gross
        // 150,000, no 401(k).
        //   deduction = 20,000 + 2 x 1,000                       = 22,000
        //   taxable   = 150,000 - 22,000                         = 128,000
        //   tax       = 20,000 x 10%                              =  2,000
        //             + (100,000 - 20,000) x 20% = 80,000 x 20%   = 16,000
        //             + (128,000 - 100,000) x 30% = 28,000 x 30%  =  8,400
        //                                                         = 26,400.00
        let f = fin(
            "married_joint",
            150_000,
            json!([]),
            json!([person("m_a", 1960), person("m_b", 1960)]),
        );
        let e = estimate(&reviewed(), &f).unwrap();
        assert_eq!(
            (e.aged_people, e.aged_extra, e.taxable),
            (2, 2_000, 128_000)
        );
        assert_eq!(e.tax_cents, 2_640_000);
        assert_eq!(e.marginal_percent, 30);
    }

    #[test]
    fn worked_example_head_of_household_and_surviving_spouse_tables() {
        // Head of household, gross 40,000, nobody 65: taxable = 40,000 -
        // 15,000 = 25,000; tax = 15,000 x 10% + 10,000 x 20% = 1,500 + 2,000
        // = 3,500.00.
        let f = fin(
            "head_of_household",
            40_000,
            json!([]),
            json!([person("m_a", 1990)]),
        );
        assert_eq!(estimate(&reviewed(), &f).unwrap().tax_cents, 350_000);
        // A qualifying surviving spouse uses the joint tables: taxable =
        // 40,000 - 20,000 = 20,000; tax = 20,000 x 10% = 2,000.00, and the
        // 1,000 extra is the married amount for a person born 1950.
        let f = fin(
            "qualifying_surviving_spouse",
            40_000,
            json!([]),
            json!([person("m_a", 1950)]),
        );
        let e = estimate(&reviewed(), &f).unwrap();
        assert_eq!(
            (e.standard_deduction, e.aged_extra, e.taxable),
            (20_000, 1_000, 19_000)
        );
        assert_eq!(e.tax_cents, 190_000);
    }

    #[test]
    fn single_filers_65_or_older_get_the_unmarried_extra_and_tax_never_goes_below_zero() {
        // Born 1960, single: deduction 10,000 + 1,500 = 11,500 > gross 11,000.
        let f = fin("single", 11_000, json!([]), json!([person("m_a", 1960)]));
        let e = estimate(&reviewed(), &f).unwrap();
        assert_eq!((e.aged_extra, e.taxable, e.tax_cents), (1_500, 0, 0));
        assert_eq!(e.marginal_percent, 10);
    }

    #[test]
    fn pretax_contribution_cannot_exceed_wages() {
        // Wages 8,000 but 12,000 contributed: only 8,000 comes off.
        let f: Financial = serde_json::from_value(json!({
            "household": { "filing_status": "single", "state": "ZZ" },
            "people": [person("m_a", 1990)],
            "income": { "gross_annual": 30_000, "by_type": { "wages": 8_000, "other": 22_000 } },
            "accounts": [{ "type": "traditional_401k", "owner": "m_a", "balance": 1, "annual_contribution": 12000 }],
        }))
        .unwrap();
        let e = estimate(&reviewed(), &f).unwrap();
        // taxable = 30,000 - 8,000 - 10,000 = 12,000;
        // tax = 10,000 x 10% + 2,000 x 20% = 1,000 + 400 = 1,400.00
        assert_eq!((e.pretax, e.taxable, e.tax_cents), (8_000, 12_000, 140_000));
    }

    #[test]
    fn bracket_edges() {
        let pack = reviewed();
        let b = pack.brackets("single").unwrap();
        assert_eq!(bracket_tax_cents(b, 0), 0);
        assert_eq!(bracket_tax_cents(b, 10_000), 100_000); // 1,000.00
        assert_eq!(bracket_tax_cents(b, 10_001), 100_020); // + 1 x 20%
        assert_eq!(bracket_tax_cents(b, 50_000), 900_000); // 1,000 + 40,000 x 20%
        assert_eq!(bracket_tax_cents(b, 60_000), 1_200_000); // + 10,000 x 30%
        assert_eq!(marginal_percent(b, 10_000), 10);
        assert_eq!(marginal_percent(b, 10_001), 20);
        assert_eq!(marginal_percent(b, 0), 10);
    }

    #[test]
    fn missing_income_or_tables_say_what_is_missing() {
        let mut f = fin("single", 1, json!([]), json!([person("m_a", 1990)]));
        f.income = None;
        assert_eq!(estimate(&reviewed(), &f), Err(Missing::Income));
        let mut pack = reviewed();
        pack.income_tax = None;
        let f = fin("single", 1, json!([]), json!([person("m_a", 1990)]));
        assert_eq!(estimate(&pack, &f), Err(Missing::Tables));
    }

    #[test]
    fn worked_example_comparison_with_payments() {
        let pack = reviewed();
        let est = pack.estimated.as_ref().unwrap();
        // Tax 8,000.00 (800,000 cents). Withholding 5,000 and estimated
        // payments 500 so far: paid 5,500 = 550,000 cents.
        //   remaining = 8,000 - 5,500                       = 2,500.00
        //   90% of 8,000.00                                  = 7,200.00
        //   still needed to reach it = 7,200 - 5,500         = 1,700.00
        // On 2030-07-01 two dates are ahead (2030-09-15, 2031-01-15), so an
        // even split is 850.00 each.
        let c = compare(est, 800_000, 5_000, 500, "2030-07-01");
        assert_eq!(c.paid_cents, 550_000);
        assert_eq!(c.remaining_cents, 250_000);
        assert_eq!(c.required_cents, 720_000);
        assert_eq!(c.needed_more_cents, 170_000);
        assert_eq!(c.dates_ahead, ["2030-09-15", "2031-01-15"]);
        assert_eq!(c.per_date_cents, 85_000);
        assert!(!c.owes_under_limit);
    }

    #[test]
    fn comparison_overpaid_underlimit_and_rounding() {
        let pack = reviewed();
        let est = pack.estimated.as_ref().unwrap();
        // Paid 9,000 against 8,000.00: remaining -1,000.00, nothing needed.
        let c = compare(est, 800_000, 9_000, 0, "2030-07-01");
        assert_eq!(c.remaining_cents, -100_000);
        assert_eq!((c.needed_more_cents, c.per_date_cents), (0, 0));
        assert!(c.owes_under_limit);
        // Paid 7,500: owes 500.00, under the 1,000 limit.
        assert!(compare(est, 800_000, 7_500, 0, "2030-07-01").owes_under_limit);
        // Exactly 1,000.00 owed is not under the limit.
        assert!(!compare(est, 800_000, 7_000, 0, "2030-07-01").owes_under_limit);
        // Odd cents: 90% of 100,001 cents rounds up to 90,001; two dates
        // split 90,001 into 45,001 each (rounded up).
        let c = compare(est, 100_001, 0, 0, "2030-07-01");
        assert_eq!((c.required_cents, c.per_date_cents), (90_001, 45_001));
        // After the last date nothing is ahead.
        let c = compare(est, 800_000, 0, 0, "2031-02-01");
        assert!(c.dates_ahead.is_empty());
        assert_eq!(c.per_date_cents, 0);
    }
}
