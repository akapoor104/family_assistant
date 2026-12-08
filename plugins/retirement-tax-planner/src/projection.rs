//! The retirement projection: year-by-year balances under three return
//! scenarios.
//!
//! All arithmetic is plain `f64` dollars, done here and nowhere else, and
//! rounded only when shown. No yearly tax figure is used, so this works
//! whatever the state of the tax data pack.
//!
//! The model, stated on screen with its results ([`MODEL_NOTES`]):
//!
//! - The file's balances are taken as the balance at the end of the year of
//!   `as_of` (`Y0`). The first projected year is `Y0 + 1`; year `Y0 + k` has
//!   `k` years of growth and inflation behind it.
//! - Each year, in this order: every account grows by its return; each
//!   account whose owner is still working gets one year of its contribution
//!   and employer match (flat in dollars, so they do not grow with pay); if
//!   everyone in the plan has retired, spending is withdrawn.
//! - A person is working in year `y` while `y < birth_year + retirement
//!   age`. Someone marked retired in the file is already retired. The
//!   household's retirement starts in the last of those years.
//! - Spending in retirement is the file's retirement spending (or, if
//!   missing, today's essential plus discretionary spending), in today's
//!   dollars, raised by inflation each year.
//! - Social Security is each person's monthly amount times 12, from the year
//!   they reach their claim age, raised by inflation (benefits follow
//!   prices). It is counted only in years the household is retired.
//! - The need is drawn from accounts in [`crate::order::rank`] order, in
//!   whole, with no allowance for tax on the withdrawals.
//! - The plan runs until the youngest person would be [`PLAN_TO_AGE`], at
//!   most [`MAX_YEARS`] years.

use fa_plugin_sdk::summary_files::financial::{AccountType, Financial};

use crate::order;

/// Used when the file gives no inflation figure.
pub const DEFAULT_INFLATION: f64 = 2.5;
/// Used when the file gives no stock return.
pub const DEFAULT_STOCKS: f64 = 6.5;
/// Used when the file gives no bond return.
pub const DEFAULT_BONDS: f64 = 3.5;
/// Return on the cash share of an account. Fixed, and shown on screen.
pub const CASH_RETURN: f64 = 0.0;
/// Mix assumed for an account with no allocation: stocks, bonds (percent).
pub const DEFAULT_MIX: (f64, f64) = (60.0, 40.0);
/// How far the lower and higher scenarios move the stock and bond returns.
pub const SPREAD: f64 = 2.0;
/// The age of the youngest person the plan runs to.
pub const PLAN_TO_AGE: i32 = 95;
/// The longest a plan runs, in years from `as_of`.
pub const MAX_YEARS: i32 = 70;

/// The model's rules in words, shown with every projection.
pub const MODEL_NOTES: [&str; 7] = [
    "Balances are taken as of the end of the year of your summary, and each projected year adds one year of growth and inflation.",
    "Contributions and employer match stay the same in dollars until their owner retires. Contributions to a joint account stop when the last person retires.",
    "Spending starts when everyone in the plan has retired, in today's dollars raised by inflation each year. Taxes on withdrawals are not added to it.",
    "Social Security starts in the year each person reaches their claim age and rises with inflation. Without an amount and a claim age for a person, none is counted for them.",
    "Withdrawals come from cash first, then taxable investments, then traditional accounts, then Roth, then the health savings account.",
    "The cash part of an account earns nothing. An account with no mix is treated as 60 percent stocks and 40 percent bonds.",
    "529 plans, pensions, annuities and other accounts, property and debts are not part of the projection.",
];

/// What the file lacked that the projection needs.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Missing {
    /// No account that holds savings for retirement.
    Accounts,
    /// Someone who is still working has no retirement age.
    RetirementAge,
    /// No spending section to size the need.
    Spending,
}

impl Missing {
    /// A sentence for the screen.
    #[must_use]
    pub fn sentence(self) -> &'static str {
        match self {
            Self::Accounts => {
                "Your financial summary has no savings or investment accounts yet, so there is nothing to project. Add them in the summary."
            }
            Self::RetirementAge => {
                "Someone who still works has no target retirement age in the summary. Add it to see when saving stops and spending starts."
            }
            Self::Spending => {
                "Your financial summary has no spending section, so the plan cannot tell how much you will need. Add your yearly spending."
            }
        }
    }
}

/// The assumptions in force, and which of them were filled in because the
/// file did not give them.
#[derive(Debug, Clone, PartialEq)]
pub struct Assumptions {
    pub inflation: f64,
    pub stocks: f64,
    pub bonds: f64,
    /// Names of the figures that fell back to the defaults.
    pub defaulted: Vec<&'static str>,
}

impl Assumptions {
    /// The file's assumptions, with the defaults for any it lacks.
    #[must_use]
    pub fn from_file(fin: &Financial) -> Self {
        let given = fin.assumptions.clone().unwrap_or_default();
        let mut defaulted = Vec::new();
        let mut pick = |value: Option<f64>, default: f64, name: &'static str| {
            value.unwrap_or_else(|| {
                defaulted.push(name);
                default
            })
        };
        let inflation = pick(given.inflation_percent, DEFAULT_INFLATION, "inflation");
        let stocks = pick(given.return_stocks_percent, DEFAULT_STOCKS, "stock return");
        let bonds = pick(given.return_bonds_percent, DEFAULT_BONDS, "bond return");
        Self {
            inflation,
            stocks,
            bonds,
            defaulted,
        }
    }
}

/// One projected year.
#[derive(Debug, Clone, PartialEq)]
pub struct Row {
    pub year: i32,
    /// Age of the oldest person in the plan this year.
    pub age: i32,
    /// Contributions and match added this year.
    pub added: f64,
    /// Spending need this year (0 before retirement).
    pub need: f64,
    /// Social Security counted this year.
    pub social_security: f64,
    /// Taken out of savings.
    pub withdrawal: f64,
    /// Need that savings could not cover.
    pub shortfall: f64,
    /// Total balance at the end of the year.
    pub balance: f64,
    /// What each account type gave this year.
    pub draws: Vec<(AccountType, f64)>,
}

/// A scenario's whole projection.
#[derive(Debug, Clone, PartialEq)]
pub struct Outcome {
    pub name: &'static str,
    /// Percentage points added to the stock and bond returns.
    pub delta: f64,
    pub rows: Vec<Row>,
    /// First year the whole household is retired.
    pub retired_from: i32,
    /// Balance at the start of that year.
    pub balance_at_retirement: f64,
    /// First year savings could not cover the need.
    pub depleted_year: Option<i32>,
    /// Last year projected.
    pub end_year: i32,
}

impl Outcome {
    /// Whole years of retirement the savings covered before running out, or
    /// `None` if they last to the end of the plan.
    #[must_use]
    pub fn years_covered(&self) -> Option<i32> {
        self.depleted_year.map(|d| d - self.retired_from)
    }
}

/// The three scenarios: name and the percentage-point shift to returns.
pub const SCENARIOS: [(&str, f64); 3] = [
    ("Lower returns", -SPREAD),
    ("Base", 0.0),
    ("Higher returns", SPREAD),
];

struct Acct {
    kind: AccountType,
    /// The year the owner stops working (the household's if unknown).
    stops: i32,
    balance: f64,
    yearly_add: f64,
    rate: f64,
    rank: u8,
}

/// Runs every scenario for the file, `as_of_year` being the year of its
/// `as_of` date.
pub fn scenarios(fin: &Financial, as_of_year: i32) -> Result<Vec<Outcome>, Missing> {
    let a = Assumptions::from_file(fin);
    SCENARIOS
        .iter()
        .map(|(name, delta)| project(fin, &a, as_of_year, *delta, name))
        .collect()
}

/// Runs one scenario.
pub fn project(
    fin: &Financial,
    a: &Assumptions,
    as_of_year: i32,
    delta: f64,
    name: &'static str,
) -> Result<Outcome, Missing> {
    let first = as_of_year + 1;

    // Who retires when.
    let mut retire_years: Vec<i32> = Vec::new();
    for p in &fin.people {
        let retired_already = matches!(
            p.employment,
            Some(fa_plugin_sdk::summary_files::financial::Employment::Retired)
        );
        let y = match (p.target_retirement_age, retired_already) {
            (_, true) => as_of_year,
            (Some(age), false) => i32::from(p.birth_year) + i32::from(age),
            (None, false) => return Err(Missing::RetirementAge),
        };
        retire_years.push(y);
    }
    let household_retires = retire_years
        .iter()
        .copied()
        .max()
        .unwrap_or(as_of_year)
        .max(first);

    // Spending in today's dollars.
    let spending = fin.spending.as_ref().ok_or(Missing::Spending)?;
    let today_spend = match spending.expected_retirement_annual {
        Some(v) => v,
        None => match (spending.annual_essential, spending.annual_discretionary) {
            (None, None) => return Err(Missing::Spending),
            (e, d) => e.unwrap_or(0) + d.unwrap_or(0),
        },
    } as f64;

    // Accounts that hold savings.
    let mut accts: Vec<Acct> = Vec::new();
    for acc in fin.accounts.iter().flatten() {
        let Some(rank) = order::rank(acc.kind) else {
            continue;
        };
        let (s, b, c) = match &acc.allocation {
            Some(m) => (f64::from(m.stocks), f64::from(m.bonds), f64::from(m.cash)),
            None => (DEFAULT_MIX.0, DEFAULT_MIX.1, 0.0),
        };
        let rate = (s * (a.stocks + delta) + b * (a.bonds + delta) + c * CASH_RETURN) / 100.0;
        let stops = fin
            .people
            .iter()
            .position(|p| p.member == acc.owner)
            .map_or(household_retires, |i| retire_years[i]);
        accts.push(Acct {
            kind: acc.kind,
            stops,
            balance: acc.balance as f64,
            yearly_add: (acc.annual_contribution.unwrap_or(0)
                + acc.employer_match_annual.unwrap_or(0)) as f64,
            rate,
            rank,
        });
    }
    if accts.is_empty() {
        return Err(Missing::Accounts);
    }
    // Stable sort: equal ranks keep the file's order.
    let draw_order: Vec<usize> = {
        let mut idx: Vec<usize> = (0..accts.len()).collect();
        idx.sort_by_key(|&i| accts[i].rank);
        idx
    };

    let youngest_birth = fin
        .people
        .iter()
        .map(|p| i32::from(p.birth_year))
        .max()
        .unwrap_or(as_of_year);
    let oldest_birth = fin
        .people
        .iter()
        .map(|p| i32::from(p.birth_year))
        .min()
        .unwrap_or(as_of_year);
    let end_year = (youngest_birth + PLAN_TO_AGE).clamp(first, as_of_year + MAX_YEARS);

    let balance_at_retirement_start = |accts: &[Acct]| accts.iter().map(|a| a.balance).sum::<f64>();
    let mut at_retirement = balance_at_retirement_start(&accts);
    let mut rows = Vec::new();
    let mut depleted_year = None;

    for y in first..=end_year {
        let k = i32::try_from(y - as_of_year).unwrap_or(0);
        let infl = (1.0 + a.inflation / 100.0).powi(k);
        if y == household_retires {
            at_retirement = balance_at_retirement_start(&accts);
        }
        for ac in &mut accts {
            ac.balance *= 1.0 + ac.rate / 100.0;
        }
        let mut added = 0.0;
        for ac in &mut accts {
            if y < ac.stops {
                ac.balance += ac.yearly_add;
                added += ac.yearly_add;
            }
        }
        let retired = y >= household_retires;
        let need = if retired { today_spend * infl } else { 0.0 };
        let ss: f64 = if retired {
            fin.people
                .iter()
                .filter_map(|p| {
                    let (monthly, claim) = (p.expected_social_security_monthly?, p.claim_age?);
                    (y - i32::from(p.birth_year) >= i32::from(claim))
                        .then_some(monthly as f64 * 12.0 * infl)
                })
                .sum()
        } else {
            0.0
        };
        let want = (need - ss).max(0.0);
        let mut left = want;
        let mut draws: Vec<(AccountType, f64)> = Vec::new();
        for &i in &draw_order {
            if left <= 0.0 {
                break;
            }
            let take = accts[i].balance.min(left);
            if take > 0.0 {
                accts[i].balance -= take;
                left -= take;
                draws.push((accts[i].kind, take));
            }
        }
        let shortfall = left.max(0.0);
        if shortfall > 0.005 && depleted_year.is_none() {
            depleted_year = Some(y);
        }
        rows.push(Row {
            year: y,
            age: y - oldest_birth,
            added,
            need,
            social_security: ss,
            withdrawal: want - shortfall,
            shortfall,
            balance: accts.iter().map(|a| a.balance).sum(),
            draws,
        });
    }

    Ok(Outcome {
        name,
        delta,
        rows,
        retired_from: household_retires,
        balance_at_retirement: at_retirement,
        depleted_year,
        end_year,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use fa_plugin_sdk::{Value, json};

    // as_of 2026, so the first projected year is 2027 and year 2027 + n has
    // n + 1 years of growth. Each example gives the inputs, then every year.

    fn fin(people: Value, accounts: Value, spending: u64, assumptions: Value) -> Financial {
        serde_json::from_value(json!({
            "household": { "filing_status": "single", "state": "ZZ" },
            "people": people,
            "spending": { "expected_retirement_annual": spending },
            "accounts": accounts,
            "assumptions": assumptions,
        }))
        .unwrap()
    }

    fn close(a: f64, b: f64) {
        assert!((a - b).abs() < 0.01, "{a} != {b}");
    }

    fn run(f: &Financial, delta: f64) -> Outcome {
        let a = Assumptions::from_file(f);
        project(f, &a, 2026, delta, "test").unwrap()
    }

    #[test]
    fn worked_example_saving_then_retiring_with_three_scenarios() {
        // One person born 1964, retires at 64, so still works in 2027
        // (age 63) and is retired from 2028. Traditional 401(k): balance
        // 100,000, contributes 10,000 a year, all stocks. Stocks return 10%,
        // inflation 0%. Retirement spending 20,000 a year.
        let f = fin(
            json!([{ "member": "m_a", "birth_year": 1964, "target_retirement_age": 64 }]),
            json!([{ "type": "traditional_401k", "owner": "m_a", "balance": 100000, "annual_contribution": 10000,
                     "allocation": { "stocks": 100, "bonds": 0, "cash": 0 } }]),
            20_000,
            json!({ "inflation_percent": 0.0, "return_stocks_percent": 10.0, "return_bonds_percent": 10.0 }),
        );
        // Base (10%):
        //  2027: 100,000 x 1.10 = 110,000; + 10,000 saved           = 120,000
        //  2028: 120,000 x 1.10 = 132,000; retired: - 20,000        = 112,000
        //  2029: 112,000 x 1.10 = 123,200; - 20,000                 = 103,200
        //  2030: 103,200 x 1.10 = 113,520; - 20,000                 =  93,520
        let base = run(&f, 0.0);
        assert_eq!(base.retired_from, 2028);
        close(base.balance_at_retirement, 120_000.0);
        let b: Vec<f64> = base.rows.iter().take(4).map(|r| r.balance).collect();
        for (got, want) in b.iter().zip([120_000.0, 112_000.0, 103_200.0, 93_520.0]) {
            close(*got, want);
        }
        close(base.rows[0].added, 10_000.0);
        close(base.rows[1].added, 0.0);
        close(base.rows[1].need, 20_000.0);
        close(base.rows[1].withdrawal, 20_000.0);
        assert_eq!(base.rows[0].age, 63);
        // Lower (8%):  2027: 108,000 + 10,000 = 118,000;
        //              2028: 118,000 x 1.08 = 127,440; - 20,000 = 107,440
        let low = run(&f, -2.0);
        close(low.rows[0].balance, 118_000.0);
        close(low.rows[1].balance, 107_440.0);
        // Higher (12%): 2027: 112,000 + 10,000 = 122,000;
        //               2028: 122,000 x 1.12 = 136,640; - 20,000 = 116,640
        let high = run(&f, 2.0);
        close(high.rows[0].balance, 122_000.0);
        close(high.rows[1].balance, 116_640.0);
        //  2031: 93,520 x 1.1 = 102,872; - 20,000                  =  82,872
        //  2032: 91,159.2 - 20,000                                  =  71,159.2
        //  2033: 78,275.12 - 20,000                                 =  58,275.12
        //  2034: 64,102.632 - 20,000                                =  44,102.632
        //  2035: 48,512.8952 - 20,000                               =  28,512.8952
        //  2036: 31,364.18472 - 20,000                              =  11,364.18472
        //  2037: 12,500.603192 < 20,000: runs out, 9 years after 2028.
        close(base.rows[9].balance, 11_364.18472);
        assert_eq!(base.depleted_year, Some(2037));
        assert_eq!(base.years_covered(), Some(9));
    }

    #[test]
    fn worked_example_inflation_runs_the_money_out() {
        // One person born 1966, already retired. 100,000 in cash, no
        // return, no contributions. Spending 10,000 today, inflation 10%.
        //   year  need                     balance after
        //   2027  10,000 x 1.1   = 11,000     89,000
        //   2028  10,000 x 1.21  = 12,100     76,900
        //   2029  x 1.331        = 13,310     63,590
        //   2030  x 1.4641       = 14,641     48,949
        //   2031  x 1.61051      = 16,105.10  32,843.90
        //   2032  x 1.771561     = 17,715.61  15,128.29
        //   2033  x 1.9487171    = 19,487.171 -> only 15,128.29 is left:
        //         the shortfall is 19,487.171 - 15,128.29 = 4,358.881
        let f = fin(
            json!([{ "member": "m_a", "birth_year": 1966, "employment": "retired" }]),
            json!([{ "type": "cash", "owner": "m_a", "balance": 100000 }]),
            10_000,
            json!({ "inflation_percent": 10.0, "return_stocks_percent": 0.0, "return_bonds_percent": 0.0 }),
        );
        let o = run(&f, 0.0);
        assert_eq!(o.retired_from, 2027);
        close(o.balance_at_retirement, 100_000.0);
        let want = [
            89_000.0, 76_900.0, 63_590.0, 48_949.0, 32_843.9, 15_128.29, 0.0,
        ];
        for (row, w) in o.rows.iter().zip(want) {
            close(row.balance, w);
        }
        assert_eq!(o.depleted_year, Some(2033));
        assert_eq!(o.years_covered(), Some(6));
        close(o.rows[6].shortfall, 4_358.881);
        close(o.rows[6].withdrawal, 15_128.29);
        // After running out the shortfall is the whole need.
        close(o.rows[7].shortfall, o.rows[7].need);
        // The plan ends when the youngest person would be 95: 1966 + 95.
        assert_eq!(o.end_year, 2061);
        assert_eq!(o.rows.len(), 2061 - 2026);
    }

    #[test]
    fn worked_example_social_security_reduces_what_is_drawn() {
        // As above but no inflation or return, savings 100,000, spending
        // 12,000, and Social Security of 1,000 a month claimed at 67 (born
        // 1966, so from 2033).
        //  2027 to 2032 (6 years): draw 12,000 each = 72,000, leaving 28,000.
        //  From 2033: need 12,000 - Social Security 12,000 = 0 to draw, so the
        //  balance stays 28,000 to the end and never runs out.
        let f = fin(
            json!([{ "member": "m_a", "birth_year": 1966, "employment": "retired",
                     "expected_social_security_monthly": 1000, "claim_age": 67 }]),
            json!([{ "type": "cash", "owner": "m_a", "balance": 100000 }]),
            12_000,
            json!({ "inflation_percent": 0.0, "return_stocks_percent": 0.0, "return_bonds_percent": 0.0 }),
        );
        let o = run(&f, 0.0);
        close(o.rows[5].balance, 28_000.0);
        close(o.rows[5].social_security, 0.0);
        close(o.rows[6].social_security, 12_000.0);
        close(o.rows[6].withdrawal, 0.0);
        close(o.rows.last().unwrap().balance, 28_000.0);
        assert_eq!(o.depleted_year, None);
        // With 30,000 of spending instead: 2027 70,000; 2028 40,000; 2029
        // 10,000; 2030 needs 30,000 and has 10,000, so it runs out in 2030.
        let f2 = fin(
            json!([{ "member": "m_a", "birth_year": 1966, "employment": "retired",
                     "expected_social_security_monthly": 1000, "claim_age": 67 }]),
            json!([{ "type": "cash", "owner": "m_a", "balance": 100000 }]),
            30_000,
            json!({ "inflation_percent": 0.0, "return_stocks_percent": 0.0, "return_bonds_percent": 0.0 }),
        );
        let o2 = run(&f2, 0.0);
        assert_eq!(o2.depleted_year, Some(2030));
        close(o2.rows[3].shortfall, 20_000.0);
    }

    #[test]
    fn worked_example_withdrawals_follow_the_order() {
        // 10,000 cash, 20,000 traditional IRA, 50,000 Roth IRA; no returns;
        // retired; spending 25,000.
        //  2027: cash 10,000, then traditional 15,000; Roth untouched.
        //        left: cash 0, traditional 5,000, Roth 50,000 = 55,000
        //  2028: traditional 5,000, then Roth 20,000. left: Roth 30,000.
        let f = fin(
            json!([{ "member": "m_a", "birth_year": 1966, "employment": "retired" }]),
            json!([
                { "type": "roth_ira", "owner": "m_a", "balance": 50000 },
                { "type": "traditional_ira", "owner": "m_a", "balance": 20000 },
                { "type": "cash", "owner": "m_a", "balance": 10000 }
            ]),
            25_000,
            json!({ "inflation_percent": 0.0, "return_stocks_percent": 0.0, "return_bonds_percent": 0.0 }),
        );
        let o = run(&f, 0.0);
        assert_eq!(o.rows[0].draws.len(), 2);
        assert_eq!(o.rows[0].draws[0].0, AccountType::Cash);
        close(o.rows[0].draws[0].1, 10_000.0);
        assert_eq!(o.rows[0].draws[1].0, AccountType::TradIra);
        close(o.rows[0].draws[1].1, 15_000.0);
        close(o.rows[0].balance, 55_000.0);
        assert_eq!(o.rows[1].draws[0].0, AccountType::TradIra);
        close(o.rows[1].draws[0].1, 5_000.0);
        assert_eq!(o.rows[1].draws[1].0, AccountType::RothIra);
        close(o.rows[1].draws[1].1, 20_000.0);
        close(o.rows[1].balance, 30_000.0);
    }

    #[test]
    fn two_people_retire_in_different_years_and_each_stops_saving_then() {
        // m_a (born 1964, retires at 62 -> 2026, already) keeps no
        // contribution; m_b (born 1970, retires at 60 -> 2030) saves 1,000 a
        // year in 2027, 2028 and 2029 only. No returns, no inflation. Each
        // has an account; spending 0 would be odd, so it is 1,000.
        //  household retires 2030. 2027: m_b account 5,000 -> 6,000; 2028
        //  7,000; 2029 8,000; 2030: retired, draws 1,000 (cash first).
        let f = fin(
            json!([
                { "member": "m_a", "birth_year": 1964, "target_retirement_age": 62 },
                { "member": "m_b", "birth_year": 1970, "target_retirement_age": 60 }
            ]),
            json!([
                { "type": "taxable_brokerage", "owner": "m_b", "balance": 5000, "annual_contribution": 1000 },
                { "type": "taxable_brokerage", "owner": "m_a", "balance": 0, "annual_contribution": 500 }
            ]),
            1_000,
            json!({ "inflation_percent": 0.0, "return_stocks_percent": 0.0, "return_bonds_percent": 0.0 }),
        );
        let o = run(&f, 0.0);
        assert_eq!(o.retired_from, 2030);
        // m_a stopped saving in 2026, so only m_b's 1,000 is added in 2027.
        close(o.rows[0].added, 1_000.0);
        close(o.rows[2].balance, 8_000.0);
        close(o.balance_at_retirement, 8_000.0);
        close(o.rows[3].added, 0.0);
        close(o.rows[3].balance, 7_000.0);
    }

    #[test]
    fn defaults_are_named_and_the_stated_figures_win() {
        let f = fin(
            json!([{ "member": "m_a", "birth_year": 1966, "employment": "retired" }]),
            json!([{ "type": "cash", "owner": "m_a", "balance": 1 }]),
            1,
            Value::Null,
        );
        let a = Assumptions::from_file(&f);
        assert_eq!(a.defaulted, ["inflation", "stock return", "bond return"]);
        assert_eq!(
            (a.inflation, a.stocks, a.bonds),
            (DEFAULT_INFLATION, DEFAULT_STOCKS, DEFAULT_BONDS)
        );
        let f = fin(
            json!([{ "member": "m_a", "birth_year": 1966, "employment": "retired" }]),
            json!([{ "type": "cash", "owner": "m_a", "balance": 1 }]),
            1,
            json!({ "inflation_percent": 3.0 }),
        );
        let a = Assumptions::from_file(&f);
        assert_eq!(a.inflation, 3.0);
        assert_eq!(a.defaulted, ["stock return", "bond return"]);
    }

    #[test]
    fn account_mix_sets_the_return_and_a_missing_mix_is_sixty_forty() {
        // Stocks 10%, bonds 4%, cash 0%. Mix 50/30/20: (50 x 10 + 30 x 4 +
        // 20 x 0) / 100 = 6.2%. No mix: (60 x 10 + 40 x 4) / 100 = 7.6%.
        // Both retired and spending 0 would draw nothing; use spending 1 and
        // look at year 1 of a 1,000 balance: 1,062 - 1 and 1,076 - 1.
        let people = json!([{ "member": "m_a", "birth_year": 1966, "employment": "retired" }]);
        let ass = json!({ "inflation_percent": 0.0, "return_stocks_percent": 10.0, "return_bonds_percent": 4.0 });
        let f = fin(
            people.clone(),
            json!([{ "type": "taxable_brokerage", "owner": "m_a", "balance": 1000,
                     "allocation": { "stocks": 50, "bonds": 30, "cash": 20 } }]),
            1,
            ass.clone(),
        );
        close(run(&f, 0.0).rows[0].balance, 1_061.0);
        let f = fin(
            people,
            json!([{ "type": "taxable_brokerage", "owner": "m_a", "balance": 1000 }]),
            1,
            ass,
        );
        close(run(&f, 0.0).rows[0].balance, 1_075.0);
    }

    #[test]
    fn missing_sections_are_named() {
        let a = Assumptions {
            inflation: 0.0,
            stocks: 0.0,
            bonds: 0.0,
            defaulted: vec![],
        };
        let working = json!([{ "member": "m_a", "birth_year": 1980 }]);
        let acct = json!([{ "type": "cash", "owner": "m_a", "balance": 1 }]);
        // Someone working with no retirement age.
        let f = fin(working.clone(), acct.clone(), 1, Value::Null);
        assert_eq!(
            project(&f, &a, 2026, 0.0, "t").unwrap_err(),
            Missing::RetirementAge
        );
        // No accounts, or only accounts that are not savings.
        let people = json!([{ "member": "m_a", "birth_year": 1980, "target_retirement_age": 65 }]);
        let f = fin(people.clone(), json!([]), 1, Value::Null);
        assert_eq!(
            project(&f, &a, 2026, 0.0, "t").unwrap_err(),
            Missing::Accounts
        );
        let f = fin(
            people.clone(),
            json!([{ "type": "pension", "owner": "m_a", "balance": 9 }]),
            1,
            Value::Null,
        );
        assert_eq!(
            project(&f, &a, 2026, 0.0, "t").unwrap_err(),
            Missing::Accounts
        );
        // No spending.
        let mut f = fin(people, acct, 1, Value::Null);
        f.spending = None;
        assert_eq!(
            project(&f, &a, 2026, 0.0, "t").unwrap_err(),
            Missing::Spending
        );
        // Essential and discretionary stand in for retirement spending.
        f.spending = Some(
            serde_json::from_value(json!({ "annual_essential": 400, "annual_discretionary": 100 }))
                .unwrap(),
        );
        let o = project(&f, &a, 2026, 0.0, "t").unwrap();
        // Born 1980, retires 2045: need 500 from then on.
        let r = o.rows.iter().find(|r| r.year == 2045).unwrap();
        close(r.need, 500.0);
    }

    #[test]
    fn scenarios_are_ordered_lower_base_higher() {
        let f = fin(
            json!([{ "member": "m_a", "birth_year": 1966, "employment": "retired" }]),
            json!([{ "type": "cash", "owner": "m_a", "balance": 1000,
                     "allocation": { "stocks": 100, "bonds": 0, "cash": 0 } }]),
            1,
            json!({ "inflation_percent": 0.0, "return_stocks_percent": 5.0, "return_bonds_percent": 5.0 }),
        );
        let all = scenarios(&f, 2026).unwrap();
        let names: Vec<_> = all.iter().map(|o| o.name).collect();
        assert_eq!(names, ["Lower returns", "Base", "Higher returns"]);
        // 1,000 x 1.03 - 1 = 1,029; x 1.05 - 1 = 1,049; x 1.07 - 1 = 1,069.
        close(all[0].rows[0].balance, 1_029.0);
        close(all[1].rows[0].balance, 1_049.0);
        close(all[2].rows[0].balance, 1_069.0);
    }
}
