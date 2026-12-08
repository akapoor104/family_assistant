//! The financial summary, version 1 (DATA_FORMATS section 1.1): types,
//! checks, interview steps and the conversion between answers and the file.
//!
//! Amounts are whole US dollars, never negative. Everything here is
//! aggregates: no account numbers, institutions, transactions or names.

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};

use super::check::{Problem, check_label, is_member_id};
use super::screens::{
    PreviewSection, Step, StepProblem, decimal, dollars, help, money, placeholder, plain, required,
    row, select, simple, step_for, to_dollars, whole,
};
use super::{Envelope, Person, string_enum};

/// A financial summary file.
pub type FinancialFile = Envelope<Financial>;

/// Largest amount accepted, in dollars.
pub const MAX_DOLLARS: u64 = 10_000_000_000;

/// Interview slots: how many of each entry the interview and the manual form
/// hold. A file with more can still be imported and read.
pub const PEOPLE_SLOTS: usize = 4;
/// Accounts in the interview.
pub const ACCOUNT_SLOTS: usize = 6;
/// Debts in the interview.
pub const DEBT_SLOTS: usize = 3;
/// Properties in the interview.
pub const PROPERTY_SLOTS: usize = 2;
/// Goals in the interview.
pub const GOAL_SLOTS: usize = 3;

string_enum! {
    /// Tax filing status.
    FilingStatus {
        Single => ("single", "Single"),
        MarriedJoint => ("married_joint", "Married, filing together"),
        MarriedSeparate => ("married_separate", "Married, filing separately"),
        HeadOfHousehold => ("head_of_household", "Head of household"),
        Widowed => ("qualifying_surviving_spouse", "Surviving spouse with a dependent child"),
    }
}

string_enum! {
    /// How a person earns.
    Employment {
        Employed => ("employed", "Works for an employer"),
        SelfEmployed => ("self_employed", "Self-employed"),
        Retired => ("retired", "Retired"),
        NotWorking => ("not_working", "Not working"),
    }
}

string_enum! {
    /// Kinds of account.
    AccountType {
        Cash => ("cash", "Cash or savings"),
        Taxable => ("taxable_brokerage", "Investment account (taxable)"),
        Trad401k => ("traditional_401k", "Traditional 401(k)"),
        Roth401k => ("roth_401k", "Roth 401(k)"),
        TradIra => ("traditional_ira", "Traditional IRA"),
        RothIra => ("roth_ira", "Roth IRA"),
        Hsa => ("hsa", "Health savings account"),
        Edu529 => ("education_529", "529 college savings"),
        Pension => ("pension", "Pension"),
        Annuity => ("annuity", "Annuity"),
        Other => ("other", "Other"),
    }
}

string_enum! {
    /// Kinds of debt.
    DebtType {
        Mortgage => ("mortgage", "Mortgage"),
        Auto => ("auto", "Car loan"),
        Student => ("student", "Student loan"),
        CreditCard => ("credit_card", "Credit card"),
        Other => ("other", "Other"),
    }
}

string_enum! {
    /// Kinds of property.
    PropertyType {
        PrimaryHome => ("primary_home", "Home you live in"),
        SecondHome => ("second_home", "Second home"),
        Rental => ("rental", "Rental property"),
        Land => ("land", "Land"),
        Other => ("other", "Other"),
    }
}

string_enum! {
    /// Which deduction last year's return used.
    Deduction {
        Standard => ("standard", "Standard deduction"),
        Itemized => ("itemized", "Itemized deductions"),
    }
}

/// The household's basic facts.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Household {
    /// Tax filing status.
    pub filing_status: FilingStatus,
    /// Two-letter state code.
    pub state: String,
    /// Number of dependents.
    pub dependents: Option<u8>,
}

/// One person in the plan, by member id.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PersonEntry {
    /// Member id.
    pub member: String,
    /// Year of birth (never a full date).
    pub birth_year: u16,
    /// Age they want to stop working.
    pub target_retirement_age: Option<u8>,
    /// How they earn.
    pub employment: Option<Employment>,
    /// Expected Social Security benefit per month, in dollars.
    pub expected_social_security_monthly: Option<u64>,
    /// Age they plan to claim it.
    pub claim_age: Option<u8>,
}

/// Income by type, in dollars a year.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct IncomeByType {
    /// Wages and salary.
    pub wages: Option<u64>,
    /// Self-employment.
    pub self_employment: Option<u64>,
    /// Interest and dividends.
    pub interest_dividends: Option<u64>,
    /// Pension.
    pub pension: Option<u64>,
    /// Social Security.
    pub social_security: Option<u64>,
    /// Rental.
    pub rental: Option<u64>,
    /// Anything else.
    pub other: Option<u64>,
}

/// Yearly income.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Income {
    /// Gross income for the year.
    pub gross_annual: u64,
    /// Split by type.
    pub by_type: Option<IncomeByType>,
}

/// Yearly spending.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Spending {
    /// Must-pay spending.
    pub annual_essential: Option<u64>,
    /// Spending that could be cut.
    pub annual_discretionary: Option<u64>,
    /// Expected yearly spending in retirement.
    pub expected_retirement_annual: Option<u64>,
}

/// How an account is invested, in percent.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Allocation {
    /// Percent in stocks.
    pub stocks: u8,
    /// Percent in bonds.
    pub bonds: u8,
    /// Percent in cash.
    pub cash: u8,
}

/// One account: a total, never a number or a statement.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Account {
    /// Kind of account.
    #[serde(rename = "type")]
    pub kind: AccountType,
    /// Member id of the owner, or the household id for a joint account.
    pub owner: String,
    /// Balance in dollars.
    pub balance: u64,
    /// Yearly contribution in dollars.
    pub annual_contribution: Option<u64>,
    /// Yearly employer match in dollars.
    pub employer_match_annual: Option<u64>,
    /// Mix of investments; adds up to 100.
    pub allocation: Option<Allocation>,
}

/// One debt.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Debt {
    /// Kind of debt.
    #[serde(rename = "type")]
    pub kind: DebtType,
    /// Balance in dollars.
    pub balance: u64,
    /// Interest rate in percent.
    pub rate_percent: Option<f64>,
    /// Years left to pay.
    pub years_left: Option<f64>,
}

/// One property.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Property {
    /// Kind of property.
    #[serde(rename = "type")]
    pub kind: PropertyType,
    /// Estimated value in dollars.
    pub estimated_value: u64,
}

/// The tax return of the year before.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LastYearTax {
    /// The tax year.
    pub tax_year: u16,
    /// Adjusted gross income.
    pub agi: u64,
    /// Federal tax paid.
    pub federal_tax: Option<u64>,
    /// State tax paid.
    pub state_tax: Option<u64>,
    /// Deduction used.
    pub deduction: Option<Deduction>,
}

/// Tax facts.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Tax {
    /// Last year's return.
    pub last_year: Option<LastYearTax>,
    /// Tax withheld so far this year.
    pub withholding_ytd: Option<u64>,
    /// Estimated payments so far this year.
    pub estimated_payments_ytd: Option<u64>,
}

/// One goal.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Goal {
    /// A short label with no names or numbers.
    pub label: String,
    /// The year to reach it.
    pub target_year: u16,
    /// How much it takes, in dollars.
    pub target_amount: Option<u64>,
}

/// Assumptions the plan may use, in percent a year.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Assumptions {
    /// Inflation.
    pub inflation_percent: Option<f64>,
    /// Return on stocks.
    pub return_stocks_percent: Option<f64>,
    /// Return on bonds.
    pub return_bonds_percent: Option<f64>,
}

/// The `data` of a financial summary, version 1. Only `household` and
/// `people` are required.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Financial {
    /// Basic facts.
    pub household: Household,
    /// The people in the plan.
    pub people: Vec<PersonEntry>,
    /// Yearly income.
    pub income: Option<Income>,
    /// Yearly spending.
    pub spending: Option<Spending>,
    /// Accounts.
    pub accounts: Option<Vec<Account>>,
    /// Debts.
    pub debts: Option<Vec<Debt>>,
    /// Property.
    pub property: Option<Vec<Property>>,
    /// Tax facts.
    pub tax: Option<Tax>,
    /// Goals.
    pub goals: Option<Vec<Goal>>,
    /// Assumptions.
    pub assumptions: Option<Assumptions>,
}

/// Who a file is about, for checks.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Env<'a> {
    pub members: &'a [String],
    pub owner: &'a str,
}

/// Section keys in the order the file and the preview use them, with whether
/// the format requires them.
pub(crate) const SECTIONS: &[(&str, &str, bool)] = &[
    ("household", "Household", true),
    ("people", "People", true),
    ("income", "Income", false),
    ("spending", "Spending", false),
    ("accounts", "Accounts", false),
    ("debts", "Debts", false),
    ("property", "Property", false),
    ("tax", "Tax", false),
    ("goals", "Goals", false),
    ("assumptions", "Assumptions", false),
];

const STATES: &[(&str, &str)] = &[
    ("AL", "Alabama"),
    ("AK", "Alaska"),
    ("AZ", "Arizona"),
    ("AR", "Arkansas"),
    ("CA", "California"),
    ("CO", "Colorado"),
    ("CT", "Connecticut"),
    ("DE", "Delaware"),
    ("DC", "District of Columbia"),
    ("FL", "Florida"),
    ("GA", "Georgia"),
    ("HI", "Hawaii"),
    ("ID", "Idaho"),
    ("IL", "Illinois"),
    ("IN", "Indiana"),
    ("IA", "Iowa"),
    ("KS", "Kansas"),
    ("KY", "Kentucky"),
    ("LA", "Louisiana"),
    ("ME", "Maine"),
    ("MD", "Maryland"),
    ("MA", "Massachusetts"),
    ("MI", "Michigan"),
    ("MN", "Minnesota"),
    ("MS", "Mississippi"),
    ("MO", "Missouri"),
    ("MT", "Montana"),
    ("NE", "Nebraska"),
    ("NV", "Nevada"),
    ("NH", "New Hampshire"),
    ("NJ", "New Jersey"),
    ("NM", "New Mexico"),
    ("NY", "New York"),
    ("NC", "North Carolina"),
    ("ND", "North Dakota"),
    ("OH", "Ohio"),
    ("OK", "Oklahoma"),
    ("OR", "Oregon"),
    ("PA", "Pennsylvania"),
    ("RI", "Rhode Island"),
    ("SC", "South Carolina"),
    ("SD", "South Dakota"),
    ("TN", "Tennessee"),
    ("TX", "Texas"),
    ("UT", "Utah"),
    ("VT", "Vermont"),
    ("VA", "Virginia"),
    ("WA", "Washington"),
    ("WV", "West Virginia"),
    ("WI", "Wisconsin"),
    ("WY", "Wyoming"),
];

// ---- checks ---------------------------------------------------------------

fn amount(path: &str, n: Option<u64>, out: &mut Vec<Problem>) {
    if n.is_some_and(|n| n > MAX_DOLLARS) {
        out.push(Problem::new(
            path,
            "is too large to be a yearly or total amount",
        ));
    }
}

fn percent(path: &str, n: Option<f64>, out: &mut Vec<Problem>) {
    if n.is_some_and(|n| !n.is_finite() || !(0.0..=100.0).contains(&n)) {
        out.push(Problem::new(path, "must be a percentage from 0 to 100"));
    }
}

fn in_range(path: &str, n: Option<u64>, lo: u64, hi: u64, out: &mut Vec<Problem>) {
    if n.is_some_and(|n| n < lo || n > hi) {
        out.push(Problem::new(
            path,
            "is outside the range this format allows",
        ));
    }
}

impl Financial {
    /// Every check of the format, for a file whose envelope names `members`
    /// and `owner` (the household id).
    pub fn check_with(&self, members: &[String], owner: &str, path: &str, out: &mut Vec<Problem>) {
        let env = Env { members, owner };
        let p = |s: &str| format!("{path}.{s}");
        check_household(&self.household, &p("household"), out);
        check_people(&self.people, &env, &p("people"), out);
        if let Some(v) = &self.income {
            check_income(v, &p("income"), out);
        }
        if let Some(v) = &self.spending {
            check_spending(v, &p("spending"), out);
        }
        if let Some(v) = &self.accounts {
            check_accounts(v, &env, &p("accounts"), out);
        }
        if let Some(v) = &self.debts {
            check_debts(v, &p("debts"), out);
        }
        if let Some(v) = &self.property {
            check_property(v, &p("property"), out);
        }
        if let Some(v) = &self.tax {
            check_tax(v, &p("tax"), out);
        }
        if let Some(v) = &self.goals {
            check_goals(v, &p("goals"), out);
        }
        if let Some(v) = &self.assumptions {
            check_assumptions(v, &p("assumptions"), out);
        }
    }

    /// Whether the interview and the manual form can hold every entry, so
    /// that revising does not drop any.
    #[must_use]
    pub fn fits_interview(&self, people: &[Person]) -> bool {
        self.people.len() <= people.len().min(PEOPLE_SLOTS)
            && self
                .people
                .iter()
                .all(|e| people.iter().any(|p| p.member == e.member))
            && self
                .accounts
                .as_ref()
                .is_none_or(|v| v.len() <= ACCOUNT_SLOTS)
            && self.debts.as_ref().is_none_or(|v| v.len() <= DEBT_SLOTS)
            && self
                .property
                .as_ref()
                .is_none_or(|v| v.len() <= PROPERTY_SLOTS)
            && self.goals.as_ref().is_none_or(|v| v.len() <= GOAL_SLOTS)
    }
}

pub(crate) fn check_household(v: &Household, path: &str, out: &mut Vec<Problem>) {
    if !STATES.iter().any(|(code, _)| *code == v.state) {
        out.push(Problem::new(format!("{path}.state"), "is not a state code"));
    }
    in_range(
        &format!("{path}.dependents"),
        v.dependents.map(u64::from),
        0,
        20,
        out,
    );
}

pub(crate) fn check_people(v: &[PersonEntry], env: &Env, path: &str, out: &mut Vec<Problem>) {
    if v.is_empty() || v.len() > 6 {
        out.push(Problem::new(path, "needs between 1 and 6 people"));
    }
    let mut seen = std::collections::BTreeSet::new();
    for (i, e) in v.iter().enumerate() {
        let at = format!("{path}[{i}]");
        if !is_member_id(&e.member) || !env.members.contains(&e.member) {
            out.push(Problem::new(
                format!("{at}.member"),
                "must be a member id listed in members",
            ));
        }
        if !seen.insert(e.member.as_str()) {
            out.push(Problem::new(format!("{at}.member"), "appears twice"));
        }
        in_range(
            &format!("{at}.birth_year"),
            Some(u64::from(e.birth_year)),
            1900,
            2200,
            out,
        );
        in_range(
            &format!("{at}.target_retirement_age"),
            e.target_retirement_age.map(u64::from),
            40,
            90,
            out,
        );
        in_range(
            &format!("{at}.claim_age"),
            e.claim_age.map(u64::from),
            62,
            70,
            out,
        );
        in_range(
            &format!("{at}.expected_social_security_monthly"),
            e.expected_social_security_monthly,
            0,
            20_000,
            out,
        );
    }
}

pub(crate) fn check_income(v: &Income, path: &str, out: &mut Vec<Problem>) {
    amount(&format!("{path}.gross_annual"), Some(v.gross_annual), out);
    if let Some(b) = &v.by_type {
        for (name, n) in [
            ("wages", b.wages),
            ("self_employment", b.self_employment),
            ("interest_dividends", b.interest_dividends),
            ("pension", b.pension),
            ("social_security", b.social_security),
            ("rental", b.rental),
            ("other", b.other),
        ] {
            amount(&format!("{path}.by_type.{name}"), n, out);
        }
    }
}

pub(crate) fn check_spending(v: &Spending, path: &str, out: &mut Vec<Problem>) {
    amount(&format!("{path}.annual_essential"), v.annual_essential, out);
    amount(
        &format!("{path}.annual_discretionary"),
        v.annual_discretionary,
        out,
    );
    amount(
        &format!("{path}.expected_retirement_annual"),
        v.expected_retirement_annual,
        out,
    );
}

pub(crate) fn check_accounts(v: &[Account], env: &Env, path: &str, out: &mut Vec<Problem>) {
    if v.len() > 30 {
        out.push(Problem::new(
            path,
            "has more accounts than this format allows",
        ));
    }
    for (i, a) in v.iter().enumerate() {
        let at = format!("{path}[{i}]");
        if !(env.members.contains(&a.owner) || a.owner == env.owner) {
            out.push(Problem::new(
                format!("{at}.owner"),
                "must be a listed member or the household",
            ));
        }
        amount(&format!("{at}.balance"), Some(a.balance), out);
        amount(
            &format!("{at}.annual_contribution"),
            a.annual_contribution,
            out,
        );
        amount(
            &format!("{at}.employer_match_annual"),
            a.employer_match_annual,
            out,
        );
        if let Some(m) = &a.allocation {
            let sum = u32::from(m.stocks) + u32::from(m.bonds) + u32::from(m.cash);
            if m.stocks > 100 || m.bonds > 100 || m.cash > 100 || sum != 100 {
                out.push(Problem::new(
                    format!("{at}.allocation"),
                    "must add up to 100 percent",
                ));
            }
        }
    }
}

pub(crate) fn check_debts(v: &[Debt], path: &str, out: &mut Vec<Problem>) {
    if v.len() > 20 {
        out.push(Problem::new(path, "has more debts than this format allows"));
    }
    for (i, d) in v.iter().enumerate() {
        let at = format!("{path}[{i}]");
        amount(&format!("{at}.balance"), Some(d.balance), out);
        percent(&format!("{at}.rate_percent"), d.rate_percent, out);
        if d.years_left
            .is_some_and(|y| !y.is_finite() || !(0.0..=60.0).contains(&y))
        {
            out.push(Problem::new(
                format!("{at}.years_left"),
                "must be from 0 to 60",
            ));
        }
    }
}

pub(crate) fn check_property(v: &[Property], path: &str, out: &mut Vec<Problem>) {
    if v.len() > 10 {
        out.push(Problem::new(
            path,
            "has more entries than this format allows",
        ));
    }
    for (i, p) in v.iter().enumerate() {
        amount(
            &format!("{path}[{i}].estimated_value"),
            Some(p.estimated_value),
            out,
        );
    }
}

pub(crate) fn check_tax(v: &Tax, path: &str, out: &mut Vec<Problem>) {
    if let Some(t) = &v.last_year {
        let at = format!("{path}.last_year");
        in_range(
            &format!("{at}.tax_year"),
            Some(u64::from(t.tax_year)),
            1900,
            2200,
            out,
        );
        amount(&format!("{at}.agi"), Some(t.agi), out);
        amount(&format!("{at}.federal_tax"), t.federal_tax, out);
        amount(&format!("{at}.state_tax"), t.state_tax, out);
    }
    amount(&format!("{path}.withholding_ytd"), v.withholding_ytd, out);
    amount(
        &format!("{path}.estimated_payments_ytd"),
        v.estimated_payments_ytd,
        out,
    );
}

pub(crate) fn check_goals(v: &[Goal], path: &str, out: &mut Vec<Problem>) {
    if v.len() > 12 {
        out.push(Problem::new(path, "has more goals than this format allows"));
    }
    for (i, g) in v.iter().enumerate() {
        let at = format!("{path}[{i}]");
        check_label(&g.label, &format!("{at}.label"), out);
        in_range(
            &format!("{at}.target_year"),
            Some(u64::from(g.target_year)),
            1900,
            2200,
            out,
        );
        amount(&format!("{at}.target_amount"), g.target_amount, out);
    }
}

pub(crate) fn check_assumptions(v: &Assumptions, path: &str, out: &mut Vec<Problem>) {
    percent(
        &format!("{path}.inflation_percent"),
        v.inflation_percent,
        out,
    );
    percent(
        &format!("{path}.return_stocks_percent"),
        v.return_stocks_percent,
        out,
    );
    percent(
        &format!("{path}.return_bonds_percent"),
        v.return_bonds_percent,
        out,
    );
}

// ---- import ---------------------------------------------------------------

/// What reading one section of an imported file gave.
pub(crate) enum Taken<T> {
    Missing,
    Read(T),
    /// Present but not accepted: the reason is a fixed sentence.
    Refused(&'static str),
}

/// Reads and checks one section. `check` pushes problems for the typed value.
pub(crate) fn take<T: serde::de::DeserializeOwned>(
    map: &mut Map<String, Value>,
    key: &str,
    check: impl FnOnce(&T, &mut Vec<Problem>),
) -> Taken<T> {
    let Some(value) = map.remove(key) else {
        return Taken::Missing;
    };
    if value.is_null() {
        return Taken::Missing;
    }
    let Ok(typed) = serde_json::from_value::<T>(value) else {
        return Taken::Refused(
            "does not match the format (a wrong type, a missing or unknown field)",
        );
    };
    let mut problems = Vec::new();
    check(&typed, &mut problems);
    match problems.first() {
        Some(p) => Taken::Refused(p.message),
        None => Taken::Read(typed),
    }
}

/// Reads the `data` object of an imported financial file one section at a
/// time. Returns the data (when `household` and `people` were read), the
/// state of every section, and whether anything unknown was in the file.
pub(crate) fn import(
    data: Value,
    members: &[String],
    owner: &str,
) -> (Option<Financial>, Vec<super::SectionStatus>, bool) {
    use super::{SectionState, SectionStatus};
    let Value::Object(mut map) = data else {
        return (None, Vec::new(), true);
    };
    let env = Env { members, owner };
    let household = take::<Household>(&mut map, "household", |v, o| {
        check_household(v, "household", o)
    });
    let people = take::<Vec<PersonEntry>>(&mut map, "people", |v, o| {
        check_people(v, &env, "people", o)
    });
    let income = take::<Income>(&mut map, "income", |v, o| check_income(v, "income", o));
    let spending = take::<Spending>(&mut map, "spending", |v, o| {
        check_spending(v, "spending", o)
    });
    let accounts = take::<Vec<Account>>(&mut map, "accounts", |v, o| {
        check_accounts(v, &env, "accounts", o)
    });
    let debts = take::<Vec<Debt>>(&mut map, "debts", |v, o| check_debts(v, "debts", o));
    let property = take::<Vec<Property>>(&mut map, "property", |v, o| {
        check_property(v, "property", o)
    });
    let tax = take::<Tax>(&mut map, "tax", |v, o| check_tax(v, "tax", o));
    let goals = take::<Vec<Goal>>(&mut map, "goals", |v, o| check_goals(v, "goals", o));
    let assumptions = take::<Assumptions>(&mut map, "assumptions", |v, o| {
        check_assumptions(v, "assumptions", o)
    });
    let unknown = !map.is_empty();

    fn state<T>(t: &Taken<T>) -> SectionState {
        match t {
            Taken::Missing => SectionState::Missing,
            Taken::Read(_) => SectionState::Read,
            Taken::Refused(why) => SectionState::NotRead(why),
        }
    }
    let statuses = SECTIONS
        .iter()
        .map(|(key, title, _)| SectionStatus {
            key,
            title,
            state: match *key {
                "household" => state(&household),
                "people" => state(&people),
                "income" => state(&income),
                "spending" => state(&spending),
                "accounts" => state(&accounts),
                "debts" => state(&debts),
                "property" => state(&property),
                "tax" => state(&tax),
                "goals" => state(&goals),
                _ => state(&assumptions),
            },
        })
        .collect();

    fn read<T>(t: Taken<T>) -> Option<T> {
        match t {
            Taken::Read(v) => Some(v),
            _ => None,
        }
    }
    let data = match (read(household), read(people)) {
        (Some(household), Some(people)) => Some(Financial {
            household,
            people,
            income: read(income),
            spending: read(spending),
            accounts: read(accounts),
            debts: read(debts),
            property: read(property),
            tax: read(tax),
            goals: read(goals),
            assumptions: read(assumptions),
        }),
        _ => None,
    };
    (data, statuses, unknown)
}

// ---- preview --------------------------------------------------------------

fn opt_dollars(label: &str, n: Option<u64>) -> Option<(String, String)> {
    n.map(|n| row(label, dollars(n)))
}

fn rows(items: Vec<Option<(String, String)>>) -> Vec<(String, String)> {
    items.into_iter().flatten().collect()
}

impl Financial {
    /// Every section that is present, as rows to show.
    pub(crate) fn preview(&self) -> Vec<PreviewSection> {
        let mut out = Vec::new();
        let h = &self.household;
        out.push(PreviewSection::new("household", "Household").entry(
            "Household",
            rows(vec![
                Some(row("Filing status", h.filing_status.label())),
                Some(row("State", h.state.clone())),
                h.dependents.map(|d| row("Dependents", d.to_string())),
            ]),
        ));
        let mut people = PreviewSection::new("people", "People");
        for (i, p) in self.people.iter().enumerate() {
            people = people.entry(
                &format!("Person {} ({})", i + 1, p.member),
                rows(vec![
                    Some(row("Born in", p.birth_year.to_string())),
                    p.target_retirement_age
                        .map(|a| row("Retire at age", a.to_string())),
                    p.employment.map(|e| row("Work", e.label())),
                    opt_dollars(
                        "Expected Social Security a month",
                        p.expected_social_security_monthly,
                    ),
                    p.claim_age
                        .map(|a| row("Claim Social Security at", a.to_string())),
                ]),
            );
        }
        out.push(people);
        if let Some(i) = &self.income {
            let mut lines = vec![Some(row("Gross a year", dollars(i.gross_annual)))];
            if let Some(b) = &i.by_type {
                lines.extend([
                    opt_dollars("Wages", b.wages),
                    opt_dollars("Self-employment", b.self_employment),
                    opt_dollars("Interest and dividends", b.interest_dividends),
                    opt_dollars("Pension", b.pension),
                    opt_dollars("Social Security", b.social_security),
                    opt_dollars("Rental", b.rental),
                    opt_dollars("Other", b.other),
                ]);
            }
            out.push(PreviewSection::new("income", "Income").entry("Income", rows(lines)));
        }
        if let Some(s) = &self.spending {
            out.push(PreviewSection::new("spending", "Spending").entry(
                "Spending a year",
                rows(vec![
                    opt_dollars("Essential", s.annual_essential),
                    opt_dollars("Flexible", s.annual_discretionary),
                    opt_dollars("Expected in retirement", s.expected_retirement_annual),
                ]),
            ));
        }
        if let Some(list) = &self.accounts {
            let mut sec = PreviewSection::new("accounts", "Accounts");
            for (i, a) in list.iter().enumerate() {
                sec = sec.entry(
                    &format!("Account {}: {}", i + 1, a.kind.label()),
                    rows(vec![
                        Some(row("Owner", a.owner.clone())),
                        Some(row("Balance", dollars(a.balance))),
                        opt_dollars("Added a year", a.annual_contribution),
                        opt_dollars("Employer adds a year", a.employer_match_annual),
                        a.allocation.map(|m| {
                            row(
                                "Mix",
                                format!(
                                    "{}% stocks, {}% bonds, {}% cash",
                                    m.stocks, m.bonds, m.cash
                                ),
                            )
                        }),
                    ]),
                );
            }
            out.push(sec);
        }
        if let Some(list) = &self.debts {
            let mut sec = PreviewSection::new("debts", "Debts");
            for (i, d) in list.iter().enumerate() {
                sec = sec.entry(
                    &format!("Debt {}: {}", i + 1, d.kind.label()),
                    rows(vec![
                        Some(row("Balance", dollars(d.balance))),
                        d.rate_percent
                            .map(|r| row("Interest rate", format!("{}%", plain(r)))),
                        d.years_left.map(|y| row("Years left", plain(y))),
                    ]),
                );
            }
            out.push(sec);
        }
        if let Some(list) = &self.property {
            let mut sec = PreviewSection::new("property", "Property");
            for (i, p) in list.iter().enumerate() {
                sec = sec.entry(
                    &format!("Property {}: {}", i + 1, p.kind.label()),
                    rows(vec![Some(row(
                        "Estimated value",
                        dollars(p.estimated_value),
                    ))]),
                );
            }
            out.push(sec);
        }
        if let Some(t) = &self.tax {
            let mut lines = Vec::new();
            if let Some(l) = &t.last_year {
                lines.extend([
                    Some(row("Tax year", l.tax_year.to_string())),
                    opt_dollars("Adjusted gross income", Some(l.agi)),
                    opt_dollars("Federal tax", l.federal_tax),
                    opt_dollars("State tax", l.state_tax),
                    l.deduction.map(|d| row("Deduction", d.label())),
                ]);
            }
            lines.extend([
                opt_dollars("Withheld so far this year", t.withholding_ytd),
                opt_dollars(
                    "Estimated payments so far this year",
                    t.estimated_payments_ytd,
                ),
            ]);
            out.push(PreviewSection::new("tax", "Tax").entry("Tax", rows(lines)));
        }
        if let Some(list) = &self.goals {
            let mut sec = PreviewSection::new("goals", "Goals");
            for (i, g) in list.iter().enumerate() {
                sec = sec.entry(
                    &format!("Goal {}: {}", i + 1, g.label),
                    rows(vec![
                        Some(row("Year", g.target_year.to_string())),
                        opt_dollars("Amount", g.target_amount),
                    ]),
                );
            }
            out.push(sec);
        }
        if let Some(a) = &self.assumptions {
            let pct = |label: &str, v: Option<f64>| v.map(|v| row(label, format!("{}%", plain(v))));
            out.push(PreviewSection::new("assumptions", "Assumptions").entry(
                "Assumptions a year",
                rows(vec![
                    pct("Inflation", a.inflation_percent),
                    pct("Stocks return", a.return_stocks_percent),
                    pct("Bonds return", a.return_bonds_percent),
                ]),
            ));
        }
        out
    }
}

// ---- interview ------------------------------------------------------------

fn state_options() -> Vec<(String, String)> {
    STATES
        .iter()
        .map(|(c, n)| ((*c).to_owned(), format!("{n} ({c})")))
        .collect()
}

fn options<T: Copy>(
    all: &[T],
    value: fn(T) -> &'static str,
    label: fn(T) -> &'static str,
) -> Vec<(String, String)> {
    all.iter()
        .map(|t| (value(*t).to_owned(), label(*t).to_owned()))
        .collect()
}

macro_rules! opts {
    ($ty:ty) => {
        options(<$ty>::ALL, <$ty>::as_str, <$ty>::label)
    };
}

/// The interview steps, in order. `people` are the household members the
/// file talks about (at most [`PEOPLE_SLOTS`] are asked about); `household` is
/// the household id, offered as the owner of joint accounts.
pub(crate) fn steps(people: &[Person], household: &str) -> Vec<Step> {
    let mut steps = Vec::new();
    steps.push(
        Step::new(
            "household",
            "Your household",
            "A few basic facts. They set the tax rules the plan uses.",
        )
        .simple("A few basic facts about your family.")
        .fields(vec![
            required(select(
                "filing_status",
                "How do you file taxes?",
                &opts!(FilingStatus),
            )),
            required(select(
                "state",
                "Which state do you live in?",
                &state_options(),
            )),
            help(
                whole(
                    "dependents",
                    "How many children or others do you support?",
                    0,
                    20,
                ),
                "Count people you claim as dependents.",
            ),
        ]),
    );
    for (i, person) in people.iter().take(PEOPLE_SLOTS).enumerate() {
        let n = i + 1;
        steps.push(
            Step::new(
                &format!("person_{n}"),
                &format!("About {}", person.label),
                "Only the year of birth, not the full date.",
            )
            .simple("Tell us about this person.")
            .fields(vec![
                required(whole(
                    &format!("p{n}_birth_year"),
                    "Year of birth",
                    1900,
                    2200,
                )),
                select(&format!("p{n}_employment"), "Work", &opts!(Employment)),
                whole(&format!("p{n}_retire_age"), "Age to stop working", 40, 90),
                help(
                    money(
                        &format!("p{n}_ss_monthly"),
                        "Expected Social Security a month (dollars)",
                    ),
                    "From the statement at ssa.gov, or your best guess. Leave empty if unknown.",
                ),
                whole(
                    &format!("p{n}_claim_age"),
                    "Age to start Social Security",
                    62,
                    70,
                ),
            ]),
        );
    }
    steps.push(
        Step::new(
            "income",
            "Income",
            "Yearly amounts before tax, in whole dollars. Leave out what does not apply.",
        )
        .simple("How much does your family earn in a year, before tax?")
        .fields(vec![
            required(money("gross_annual", "Total income a year")),
            money("inc_wages", "of which wages and salary"),
            money("inc_self_employment", "of which self-employment"),
            money("inc_interest_dividends", "of which interest and dividends"),
            money("inc_pension", "of which pension"),
            money("inc_social_security", "of which Social Security"),
            money("inc_rental", "of which rent received"),
            money("inc_other", "of which anything else"),
        ]),
    );
    steps.push(
        Step::new("spending", "Spending", "Yearly amounts, in whole dollars.")
            .simple("About how much does your family spend in a year?")
            .fields(vec![
                help(
                    money("sp_essential", "Must-pay spending a year"),
                    "Housing, food, insurance, bills.",
                ),
                help(
                    money("sp_discretionary", "Flexible spending a year"),
                    "Eating out, trips, hobbies.",
                ),
                help(
                    money("sp_retirement", "Expected spending a year in retirement"),
                    "Your best guess, in today's dollars.",
                ),
            ]),
    );
    let mut owners: Vec<(String, String)> = people
        .iter()
        .take(PEOPLE_SLOTS)
        .map(|p| (p.member.clone(), p.label.clone()))
        .collect();
    owners.push((household.to_owned(), "Joint or household".to_owned()));
    for n in 1..=ACCOUNT_SLOTS {
        steps.push(
            Step::new(
                &format!("account_{n}"),
                &format!("Account {n}"),
                "Give the total only, never an account number. Leave the type empty if you have no more accounts.",
            )
            .simple("Totals only. Skip this if you have no more accounts.")
            .fields(vec![
                select(&format!("a{n}_type"), "Kind of account", &opts!(AccountType)),
                select(&format!("a{n}_owner"), "Whose is it?", &owners),
                money(&format!("a{n}_balance"), "Balance (dollars)"),
                money(&format!("a{n}_contribution"), "Added each year (dollars)"),
                money(&format!("a{n}_match"), "Employer adds each year (dollars)"),
                help(
                    whole(&format!("a{n}_stocks"), "Percent in stocks", 0, 100),
                    "If you give the mix, stocks, bonds and cash must add up to 100.",
                ),
                whole(&format!("a{n}_bonds"), "Percent in bonds", 0, 100),
                whole(&format!("a{n}_cash"), "Percent in cash", 0, 100),
            ]),
        );
    }
    let mut debts = Step::new(
        "debts",
        "Debts",
        "Up to three. Leave the type empty if you have none.",
    )
    .simple("Do you owe money on a home, car, cards or loans?");
    for n in 1..=DEBT_SLOTS {
        debts = debts.fields(vec![
            select(
                &format!("d{n}_type"),
                &format!("Debt {n}: kind"),
                &opts!(DebtType),
            ),
            money(
                &format!("d{n}_balance"),
                &format!("Debt {n}: amount owed (dollars)"),
            ),
            decimal(
                &format!("d{n}_rate"),
                &format!("Debt {n}: interest rate (percent)"),
                0.0,
                100.0,
                0.1,
            ),
            decimal(
                &format!("d{n}_years"),
                &format!("Debt {n}: years left"),
                0.0,
                60.0,
                0.5,
            ),
        ]);
    }
    steps.push(debts);
    let mut property = Step::new(
        "property",
        "Property",
        "Up to two. Leave the type empty if you have none.",
    )
    .simple("Do you own a home or other property?");
    for n in 1..=PROPERTY_SLOTS {
        property = property.fields(vec![
            select(
                &format!("pr{n}_type"),
                &format!("Property {n}: kind"),
                &opts!(PropertyType),
            ),
            money(
                &format!("pr{n}_value"),
                &format!("Property {n}: what it is worth (dollars)"),
            ),
        ]);
    }
    steps.push(property);
    steps.push(
        Step::new(
            "tax",
            "Last year's taxes",
            "From last year's return. Leave the year empty to skip.",
        )
        .simple("Numbers from last year's tax return, if you have them.")
        .fields(vec![
            whole("tax_year", "Tax year", 1900, 2200),
            money("tax_agi", "Adjusted gross income (dollars)"),
            money("tax_federal", "Federal tax (dollars)"),
            money("tax_state", "State tax (dollars)"),
            select("tax_deduction", "Deduction used", &opts!(Deduction)),
            money("tax_withholding", "Tax withheld so far this year (dollars)"),
            money(
                "tax_estimated",
                "Estimated payments so far this year (dollars)",
            ),
        ]),
    );
    let mut goals = Step::new(
        "goals",
        "Goals",
        "Short labels only: no names, no long numbers, no dates. Leave a label empty to skip it.",
    )
    .simple("What do you want to be able to do, and by when?");
    for n in 1..=GOAL_SLOTS {
        goals = goals.fields(vec![
            placeholder(
                text_label(&format!("g{n}_label"), &format!("Goal {n}")),
                "For example: Retire",
            ),
            whole(
                &format!("g{n}_year"),
                &format!("Goal {n}: year"),
                1900,
                2200,
            ),
            money(
                &format!("g{n}_amount"),
                &format!("Goal {n}: amount needed (dollars)"),
            ),
        ]);
    }
    steps.push(goals);
    steps.push(
        Step::new(
            "assumptions",
            "Assumptions",
            "Leave these empty to use the planner's own. They are yearly percentages.",
        )
        .simple("You can skip this.")
        .fields(vec![
            simple(
                decimal(
                    "as_inflation",
                    "Inflation (percent a year)",
                    0.0,
                    100.0,
                    0.1,
                ),
                "How fast prices rise",
            ),
            decimal(
                "as_stocks",
                "Stock return (percent a year)",
                0.0,
                100.0,
                0.1,
            ),
            decimal("as_bonds", "Bond return (percent a year)", 0.0, 100.0, 0.1),
        ]),
    );
    steps
}

fn text_label(name: &str, label: &str) -> Value {
    super::screens::text_field(name, label, 80)
}

/// Where a problem's section belongs in the interview.
fn step_of_section(root: &str) -> String {
    match root {
        "people" => "person_1",
        "accounts" => "account_1",
        other => other,
    }
    .to_owned()
}

/// Turns the answers into the file's data. Problems name the step to return
/// to, with a fixed sentence.
pub(crate) fn build(
    answers: &Map<String, Value>,
    people: &[Person],
    household: &str,
) -> Result<Financial, Vec<StepProblem>> {
    use super::{number, text};
    let mut bad: Vec<StepProblem> = Vec::new();
    let people: Vec<&Person> = people.iter().take(PEOPLE_SLOTS).collect();

    let whole_dollars = |key: &str, step: &str, bad: &mut Vec<StepProblem>| -> Option<u64> {
        let v = answers.get(key)?;
        if v.is_null() || v.as_str().is_some_and(|s| s.trim().is_empty()) {
            return None;
        }
        match number(answers, key).and_then(to_dollars) {
            Some(n) => Some(n),
            None => {
                bad.push(StepProblem::new(
                    step,
                    "Amounts must be whole dollars and not negative.",
                ));
                None
            }
        }
    };
    let int_in =
        |key: &str, step: &str, lo: f64, hi: f64, bad: &mut Vec<StepProblem>| -> Option<u16> {
            let v = answers.get(key)?;
            if v.as_str().is_some_and(|s| s.trim().is_empty()) {
                return None;
            }
            match number(answers, key) {
                Some(n) if n.is_finite() && n >= lo && n <= hi => {
                    // Range checked just above.
                    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
                    Some(n.round() as u16)
                }
                _ => {
                    bad.push(StepProblem::new(
                        step,
                        "A number is outside what is allowed.",
                    ));
                    None
                }
            }
        };
    let pct = |key: &str, step: &str, bad: &mut Vec<StepProblem>| -> Option<f64> {
        let v = answers.get(key)?;
        if v.as_str().is_some_and(|s| s.trim().is_empty()) {
            return None;
        }
        match number(answers, key) {
            Some(n) if n.is_finite() && (0.0..=100.0).contains(&n) => Some(n),
            _ => {
                bad.push(StepProblem::new(
                    step,
                    "A percentage must be from 0 to 100.",
                ));
                None
            }
        }
    };

    // Household.
    let filing = text(answers, "filing_status").and_then(FilingStatus::parse);
    if filing.is_none() {
        bad.push(StepProblem::new(
            "household",
            "Please choose how you file taxes.",
        ));
    }
    let state = text(answers, "state")
        .map(str::to_ascii_uppercase)
        .filter(|s| STATES.iter().any(|(c, _)| c == s));
    if state.is_none() {
        bad.push(StepProblem::new("household", "Please choose your state."));
    }
    let dependents =
        int_in("dependents", "household", 0.0, 20.0, &mut bad).and_then(|n| u8::try_from(n).ok());

    // People.
    let mut entries = Vec::new();
    for (i, person) in people.iter().enumerate() {
        let n = i + 1;
        let step = format!("person_{n}");
        let Some(birth_year) = int_in(&format!("p{n}_birth_year"), &step, 1900.0, 2200.0, &mut bad)
        else {
            if answers.get(&format!("p{n}_birth_year")).is_none() {
                bad.push(StepProblem::new(&step, "Please give the year of birth."));
            }
            continue;
        };
        entries.push(PersonEntry {
            member: person.member.clone(),
            birth_year,
            target_retirement_age: int_in(&format!("p{n}_retire_age"), &step, 40.0, 90.0, &mut bad)
                .and_then(|v| u8::try_from(v).ok()),
            employment: text(answers, &format!("p{n}_employment")).and_then(Employment::parse),
            expected_social_security_monthly: whole_dollars(
                &format!("p{n}_ss_monthly"),
                &step,
                &mut bad,
            ),
            claim_age: int_in(&format!("p{n}_claim_age"), &step, 62.0, 70.0, &mut bad)
                .and_then(|v| u8::try_from(v).ok()),
        });
    }

    // Income and spending.
    let income = whole_dollars("gross_annual", "income", &mut bad).map(|gross| {
        let by = IncomeByType {
            wages: whole_dollars("inc_wages", "income", &mut bad),
            self_employment: whole_dollars("inc_self_employment", "income", &mut bad),
            interest_dividends: whole_dollars("inc_interest_dividends", "income", &mut bad),
            pension: whole_dollars("inc_pension", "income", &mut bad),
            social_security: whole_dollars("inc_social_security", "income", &mut bad),
            rental: whole_dollars("inc_rental", "income", &mut bad),
            other: whole_dollars("inc_other", "income", &mut bad),
        };
        Income {
            gross_annual: gross,
            by_type: (by != IncomeByType::default()).then_some(by),
        }
    });
    if income.is_none() && answers.get("gross_annual").is_none() {
        bad.push(StepProblem::new("income", "Please give the yearly income."));
    }
    let spending = Spending {
        annual_essential: whole_dollars("sp_essential", "spending", &mut bad),
        annual_discretionary: whole_dollars("sp_discretionary", "spending", &mut bad),
        expected_retirement_annual: whole_dollars("sp_retirement", "spending", &mut bad),
    };

    // Accounts.
    let mut accounts = Vec::new();
    for n in 1..=ACCOUNT_SLOTS {
        let step = format!("account_{n}");
        let kind = text(answers, &format!("a{n}_type")).and_then(AccountType::parse);
        let keys = [
            "owner",
            "balance",
            "contribution",
            "match",
            "stocks",
            "bonds",
            "cash",
        ];
        let used = keys
            .iter()
            .any(|k| answers.contains_key(&format!("a{n}_{k}")));
        let Some(kind) = kind else {
            if used {
                bad.push(StepProblem::new(
                    &step,
                    "Choose the kind of account, or clear this one.",
                ));
            }
            continue;
        };
        let owner = text(answers, &format!("a{n}_owner"))
            .map(str::to_owned)
            .or_else(|| (people.len() == 1).then(|| people[0].member.clone()));
        let Some(owner) = owner else {
            bad.push(StepProblem::new(&step, "Choose whose account it is."));
            continue;
        };
        let Some(balance) = whole_dollars(&format!("a{n}_balance"), &step, &mut bad) else {
            if answers.get(&format!("a{n}_balance")).is_none() {
                bad.push(StepProblem::new(&step, "Please give the balance."));
            }
            continue;
        };
        let mix = ["stocks", "bonds", "cash"]
            .map(|k| int_in(&format!("a{n}_{k}"), &step, 0.0, 100.0, &mut bad));
        let allocation = if mix.iter().any(Option::is_some) {
            let [s, b, c] = mix.map(|v| v.unwrap_or(0));
            if s + b + c == 100 {
                Some(Allocation {
                    stocks: u8::try_from(s).unwrap_or(0),
                    bonds: u8::try_from(b).unwrap_or(0),
                    cash: u8::try_from(c).unwrap_or(0),
                })
            } else {
                bad.push(StepProblem::new(
                    &step,
                    "Stocks, bonds and cash must add up to 100.",
                ));
                None
            }
        } else {
            None
        };
        accounts.push(Account {
            kind,
            owner,
            balance,
            annual_contribution: whole_dollars(&format!("a{n}_contribution"), &step, &mut bad),
            employer_match_annual: whole_dollars(&format!("a{n}_match"), &step, &mut bad),
            allocation,
        });
    }

    // Debts.
    let mut debts = Vec::new();
    for n in 1..=DEBT_SLOTS {
        let Some(kind) = text(answers, &format!("d{n}_type")).and_then(DebtType::parse) else {
            continue;
        };
        let Some(balance) = whole_dollars(&format!("d{n}_balance"), "debts", &mut bad) else {
            bad.push(StepProblem::new(
                "debts",
                "Please give the amount owed for each debt.",
            ));
            continue;
        };
        debts.push(Debt {
            kind,
            balance,
            rate_percent: pct(&format!("d{n}_rate"), "debts", &mut bad),
            years_left: number(answers, &format!("d{n}_years"))
                .filter(|y| (0.0..=60.0).contains(y)),
        });
    }

    // Property.
    let mut property = Vec::new();
    for n in 1..=PROPERTY_SLOTS {
        let Some(kind) = text(answers, &format!("pr{n}_type")).and_then(PropertyType::parse) else {
            continue;
        };
        let Some(value) = whole_dollars(&format!("pr{n}_value"), "property", &mut bad) else {
            bad.push(StepProblem::new(
                "property",
                "Please give what each property is worth.",
            ));
            continue;
        };
        property.push(Property {
            kind,
            estimated_value: value,
        });
    }

    // Tax.
    let last_year = match int_in("tax_year", "tax", 1900.0, 2200.0, &mut bad) {
        Some(year) => match whole_dollars("tax_agi", "tax", &mut bad) {
            Some(agi) => Some(LastYearTax {
                tax_year: year,
                agi,
                federal_tax: whole_dollars("tax_federal", "tax", &mut bad),
                state_tax: whole_dollars("tax_state", "tax", &mut bad),
                deduction: text(answers, "tax_deduction").and_then(Deduction::parse),
            }),
            None => {
                bad.push(StepProblem::new(
                    "tax",
                    "Please give last year's adjusted gross income.",
                ));
                None
            }
        },
        None => None,
    };
    let tax = Tax {
        last_year,
        withholding_ytd: whole_dollars("tax_withholding", "tax", &mut bad),
        estimated_payments_ytd: whole_dollars("tax_estimated", "tax", &mut bad),
    };

    // Goals.
    let mut goals = Vec::new();
    for n in 1..=GOAL_SLOTS {
        let Some(label) = text(answers, &format!("g{n}_label")) else {
            continue;
        };
        let Some(year) = int_in(&format!("g{n}_year"), "goals", 1900.0, 2200.0, &mut bad) else {
            bad.push(StepProblem::new(
                "goals",
                "Please give a year for each goal.",
            ));
            continue;
        };
        goals.push(Goal {
            label: label.to_owned(),
            target_year: year,
            target_amount: whole_dollars(&format!("g{n}_amount"), "goals", &mut bad),
        });
    }

    let assumptions = Assumptions {
        inflation_percent: pct("as_inflation", "assumptions", &mut bad),
        return_stocks_percent: pct("as_stocks", "assumptions", &mut bad),
        return_bonds_percent: pct("as_bonds", "assumptions", &mut bad),
    };

    let (Some(filing_status), Some(state)) = (filing, state) else {
        return Err(bad);
    };
    let data = Financial {
        household: Household {
            filing_status,
            state,
            dependents,
        },
        people: entries,
        income,
        spending: (spending != Spending::default()).then_some(spending),
        accounts: (!accounts.is_empty()).then_some(accounts),
        debts: (!debts.is_empty()).then_some(debts),
        property: (!property.is_empty()).then_some(property),
        tax: (tax != Tax::default()).then_some(tax),
        goals: (!goals.is_empty()).then_some(goals),
        assumptions: (assumptions != Assumptions::default()).then_some(assumptions),
    };
    if bad.is_empty() {
        let members: Vec<String> = data.people.iter().map(|p| p.member.clone()).collect();
        let mut problems = Vec::new();
        data.check_with(&members, household, "data", &mut problems);
        bad.extend(problems.iter().map(|p| step_for(p, &step_of_section)));
    }
    if bad.is_empty() { Ok(data) } else { Err(bad) }
}

/// The answers that would produce `data`, to start a revision from the
/// latest version or to fill the manual form.
pub(crate) fn answers(data: &Financial, people: &[Person]) -> Map<String, Value> {
    let mut a = Map::new();
    let mut put = |k: String, v: Value| {
        a.insert(k, v);
    };
    put(
        "filing_status".into(),
        json!(data.household.filing_status.as_str()),
    );
    put("state".into(), json!(data.household.state));
    if let Some(d) = data.household.dependents {
        put("dependents".into(), json!(d));
    }
    for entry in &data.people {
        let Some(i) = people
            .iter()
            .take(PEOPLE_SLOTS)
            .position(|p| p.member == entry.member)
        else {
            continue;
        };
        let n = i + 1;
        put(format!("p{n}_birth_year"), json!(entry.birth_year));
        if let Some(e) = entry.employment {
            put(format!("p{n}_employment"), json!(e.as_str()));
        }
        if let Some(v) = entry.target_retirement_age {
            put(format!("p{n}_retire_age"), json!(v));
        }
        if let Some(v) = entry.expected_social_security_monthly {
            put(format!("p{n}_ss_monthly"), json!(v));
        }
        if let Some(v) = entry.claim_age {
            put(format!("p{n}_claim_age"), json!(v));
        }
    }
    if let Some(i) = &data.income {
        put("gross_annual".into(), json!(i.gross_annual));
        if let Some(b) = &i.by_type {
            for (k, v) in [
                ("inc_wages", b.wages),
                ("inc_self_employment", b.self_employment),
                ("inc_interest_dividends", b.interest_dividends),
                ("inc_pension", b.pension),
                ("inc_social_security", b.social_security),
                ("inc_rental", b.rental),
                ("inc_other", b.other),
            ] {
                if let Some(v) = v {
                    put(k.into(), json!(v));
                }
            }
        }
    }
    if let Some(s) = &data.spending {
        for (k, v) in [
            ("sp_essential", s.annual_essential),
            ("sp_discretionary", s.annual_discretionary),
            ("sp_retirement", s.expected_retirement_annual),
        ] {
            if let Some(v) = v {
                put(k.into(), json!(v));
            }
        }
    }
    for (i, acc) in data
        .accounts
        .iter()
        .flatten()
        .take(ACCOUNT_SLOTS)
        .enumerate()
    {
        let n = i + 1;
        put(format!("a{n}_type"), json!(acc.kind.as_str()));
        put(format!("a{n}_owner"), json!(acc.owner));
        put(format!("a{n}_balance"), json!(acc.balance));
        if let Some(v) = acc.annual_contribution {
            put(format!("a{n}_contribution"), json!(v));
        }
        if let Some(v) = acc.employer_match_annual {
            put(format!("a{n}_match"), json!(v));
        }
        if let Some(m) = acc.allocation {
            put(format!("a{n}_stocks"), json!(m.stocks));
            put(format!("a{n}_bonds"), json!(m.bonds));
            put(format!("a{n}_cash"), json!(m.cash));
        }
    }
    for (i, d) in data.debts.iter().flatten().take(DEBT_SLOTS).enumerate() {
        let n = i + 1;
        put(format!("d{n}_type"), json!(d.kind.as_str()));
        put(format!("d{n}_balance"), json!(d.balance));
        if let Some(v) = d.rate_percent {
            put(format!("d{n}_rate"), json!(v));
        }
        if let Some(v) = d.years_left {
            put(format!("d{n}_years"), json!(v));
        }
    }
    for (i, p) in data
        .property
        .iter()
        .flatten()
        .take(PROPERTY_SLOTS)
        .enumerate()
    {
        let n = i + 1;
        put(format!("pr{n}_type"), json!(p.kind.as_str()));
        put(format!("pr{n}_value"), json!(p.estimated_value));
    }
    if let Some(t) = &data.tax {
        if let Some(l) = &t.last_year {
            put("tax_year".into(), json!(l.tax_year));
            put("tax_agi".into(), json!(l.agi));
            if let Some(v) = l.federal_tax {
                put("tax_federal".into(), json!(v));
            }
            if let Some(v) = l.state_tax {
                put("tax_state".into(), json!(v));
            }
            if let Some(v) = l.deduction {
                put("tax_deduction".into(), json!(v.as_str()));
            }
        }
        if let Some(v) = t.withholding_ytd {
            put("tax_withholding".into(), json!(v));
        }
        if let Some(v) = t.estimated_payments_ytd {
            put("tax_estimated".into(), json!(v));
        }
    }
    for (i, g) in data.goals.iter().flatten().take(GOAL_SLOTS).enumerate() {
        let n = i + 1;
        put(format!("g{n}_label"), json!(g.label));
        put(format!("g{n}_year"), json!(g.target_year));
        if let Some(v) = g.target_amount {
            put(format!("g{n}_amount"), json!(v));
        }
    }
    if let Some(s) = &data.assumptions {
        for (k, v) in [
            ("as_inflation", s.inflation_percent),
            ("as_stocks", s.return_stocks_percent),
            ("as_bonds", s.return_bonds_percent),
        ] {
            if let Some(v) = v {
                put(k.into(), json!(v));
            }
        }
    }
    a
}
