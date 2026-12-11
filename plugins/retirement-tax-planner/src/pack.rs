//! The federal tax data pack.
//!
//! Every yearly figure the plugin uses (brackets, standard deductions,
//! contribution limits, payment dates) lives in
//! `assets/us-federal-tax-2026.json`, never in code (CLAUDE.md rule 10). The
//! file's header names the official sources and the person who reviewed it
//! (DATA_FORMATS section 7). The host reads it for the plugin (`packs.get`),
//! checks it against the data pack schema and says whether a person has
//! reviewed it.
//!
//! The pack ships *unreviewed*: `reviewed_by` and `reviewed_on` are `null`.
//! The plugin then refuses the tax estimate and the contribution room
//! ([`Pack::require_reviewed`]); projections need no yearly figures and
//! still work.
//!
//! A section of figures may be missing from a pack (a source could not be
//! read). That section is `None` here and the part of the plugin that needs
//! it says it cannot compute it. A section that is present but malformed
//! refuses the whole pack: a guessed figure is worse than none.

use fa_plugin_sdk::prelude::*;

/// The pack's name under `assets/`.
const NAME: &str = "us-federal-tax-2026";

/// The filing statuses the pack has tables for.
pub const STATUS_KEYS: [&str; 4] = [
    "married_joint",
    "head_of_household",
    "single",
    "married_separate",
];

/// A named official source.
#[derive(Debug, Clone, PartialEq)]
pub struct Source {
    pub title: String,
    pub url: String,
}

/// One step of a tax table: the rate that applies above `over` dollars of
/// taxable income, up to the next step.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Bracket {
    pub over: u64,
    pub rate_percent: u64,
}

/// Ordinary income tax figures.
#[derive(Debug, Clone, PartialEq)]
pub struct IncomeTax {
    /// Tables by filing status key (see [`STATUS_KEYS`]).
    pub brackets: Vec<(String, Vec<Bracket>)>,
    /// Standard deduction by filing status key.
    pub standard_deduction: Vec<(String, u64)>,
    /// Extra deduction for each person 65 or older, married filers.
    pub aged_married: u64,
    /// The same for single and head of household filers.
    pub aged_unmarried: u64,
}

/// A range of income over which a Roth IRA contribution is reduced.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Range {
    pub from: u64,
    pub to: u64,
}

/// Contribution limits.
#[derive(Debug, Clone, PartialEq)]
pub struct Limits {
    pub deferral: u64,
    pub catch_up_50: u64,
    pub catch_up_60_to_63: u64,
    pub ira: u64,
    pub ira_catch_up_50: u64,
    /// Roth IRA ranges by key: `single_or_head_of_household`,
    /// `married_joint`, `married_separate`.
    pub roth_ranges: Vec<(String, Range)>,
}

/// One dated estimated tax payment.
#[derive(Debug, Clone, PartialEq)]
pub struct Payment {
    pub key: String,
    pub date: String,
    pub title: String,
}

/// Estimated tax dates and rules.
#[derive(Debug, Clone, PartialEq)]
pub struct Estimated {
    pub payments: Vec<Payment>,
    pub last_not_needed_if_filed_by: Option<String>,
    pub current_year_percent: u64,
    pub no_penalty_if_owed_under: u64,
}

/// The parsed pack.
#[derive(Debug, Clone, PartialEq)]
pub struct Pack {
    pub name: String,
    pub year: i32,
    pub sources: Vec<Source>,
    pub prepared_on: String,
    /// Whether the host says a person has reviewed the pack.
    pub checked: bool,
    pub reviewed_by: Option<String>,
    pub reviewed_on: Option<String>,
    pub income_tax: Option<IncomeTax>,
    pub limits: Option<Limits>,
    pub estimated: Option<Estimated>,
    /// What the pack says it does not cover, for the screens.
    pub not_covered: Vec<String>,
}

fn bad(what: &str) -> Error {
    Error::failed(format!("tax data pack: {what}"))
}

fn num(v: &Value, what: &str) -> Result<u64> {
    v.as_u64().ok_or_else(|| bad(what))
}

fn text(v: &Value, what: &str) -> Result<String> {
    v.as_str().map(str::to_owned).ok_or_else(|| bad(what))
}

fn parse_brackets(list: &Value) -> Result<Vec<Bracket>> {
    let items = list.as_array().ok_or_else(|| bad("brackets not a list"))?;
    let mut out: Vec<Bracket> = Vec::new();
    let mut published: Vec<Option<u64>> = Vec::new();
    for b in items {
        out.push(Bracket {
            over: num(&b["over"], "bracket start")?,
            rate_percent: num(&b["rate_percent"], "bracket rate")?,
        });
        published.push(b["tax_at_start_cents"].as_u64());
    }
    if out.first().is_none_or(|b| b.over != 0) || out.windows(2).any(|w| w[0].over >= w[1].over) {
        return Err(bad("brackets do not start at 0 and rise"));
    }
    if out.iter().any(|b| b.rate_percent > 100) {
        return Err(bad("a rate is over 100"));
    }
    // The published "tax at the start of the bracket" is a cross-check of
    // the thresholds and rates against each other: a typo in either shows.
    let mut running: u64 = 0;
    for (i, b) in out.iter().enumerate() {
        if let Some(p) = published[i]
            && p != running
        {
            return Err(bad(
                "a bracket does not match the published tax at its start",
            ));
        }
        if let Some(next) = out.get(i + 1) {
            running += (next.over - b.over) * b.rate_percent;
        }
    }
    Ok(out)
}

fn parse_income_tax(v: &Value) -> Result<IncomeTax> {
    let mut brackets = Vec::new();
    let mut standard = Vec::new();
    for key in STATUS_KEYS {
        brackets.push((key.to_owned(), parse_brackets(&v["brackets"][key])?));
        standard.push((
            key.to_owned(),
            num(&v["standard_deduction"][key], "standard deduction")?,
        ));
    }
    Ok(IncomeTax {
        brackets,
        standard_deduction: standard,
        aged_married: num(
            &v["additional_standard_deduction_aged"]["married"],
            "aged amount",
        )?,
        aged_unmarried: num(
            &v["additional_standard_deduction_aged"]["unmarried"],
            "aged amount",
        )?,
    })
}

fn parse_limits(v: &Value) -> Result<Limits> {
    let mut ranges = Vec::new();
    for key in [
        "single_or_head_of_household",
        "married_joint",
        "married_separate",
    ] {
        let r = &v["roth_ira_phase_out_magi"][key];
        let range = Range {
            from: num(&r["from"], "roth range")?,
            to: num(&r["to"], "roth range")?,
        };
        if range.from > range.to {
            return Err(bad("a roth range runs backwards"));
        }
        ranges.push((key.to_owned(), range));
    }
    Ok(Limits {
        deferral: num(&v["employer_plan"]["elective_deferral"], "deferral limit")?,
        catch_up_50: num(&v["employer_plan"]["catch_up_age_50"], "catch-up")?,
        catch_up_60_to_63: num(&v["employer_plan"]["catch_up_ages_60_to_63"], "catch-up")?,
        ira: num(&v["ira"]["limit"], "ira limit")?,
        ira_catch_up_50: num(&v["ira"]["catch_up_age_50"], "ira catch-up")?,
        roth_ranges: ranges,
    })
}

fn parse_estimated(v: &Value) -> Result<Estimated> {
    let mut payments = Vec::new();
    for p in v["payments"].as_array().ok_or_else(|| bad("no payments"))? {
        let date = text(&p["date"], "payment date")?;
        if crate::dates::Date::parse(&date).is_none() {
            return Err(bad("a payment date is not a date"));
        }
        payments.push(Payment {
            key: text(&p["key"], "payment key")?,
            date,
            title: text(&p["title"], "payment title")?,
        });
    }
    payments.sort_by(|a, b| a.date.cmp(&b.date));
    Ok(Estimated {
        payments,
        last_not_needed_if_filed_by: v["last_payment_not_needed_if_filed_by"]
            .as_str()
            .map(str::to_owned),
        current_year_percent: num(&v["current_year_percent_to_avoid_penalty"], "percent")?,
        no_penalty_if_owed_under: num(&v["no_penalty_if_owed_under_dollars"], "threshold")?,
    })
}

impl Pack {
    /// The pack, as the host reads it.
    pub fn load() -> Result<Self> {
        Self::parse(&packs::get(NAME)?)
    }

    /// Reads the pack the host returned. Fails (rather than guessing) if
    /// the header lacks a source, or a present section is malformed.
    pub fn parse(pack: &Value) -> Result<Self> {
        let optional = |v: &Value, what: &str| match v {
            Value::Null => Ok(None),
            Value::String(s) if !s.is_empty() => Ok(Some(s.clone())),
            _ => Err(bad(what)),
        };
        if pack["format"] != "family-assistant/data-pack" {
            return Err(bad("wrong format"));
        }
        let sources: Vec<Source> = pack["source"]
            .as_array()
            .map(|a| {
                a.iter()
                    .filter_map(|s| {
                        Some(Source {
                            title: s["title"].as_str()?.to_owned(),
                            url: s["url"].as_str()?.to_owned(),
                        })
                    })
                    .collect()
            })
            .unwrap_or_default();
        if sources.is_empty() {
            return Err(bad("no source"));
        }
        let data = &pack["data"];
        let year = i32::try_from(num(&data["tax_year"], "tax year")?).map_err(|_| bad("year"))?;
        let section = |key: &str| data.get(key).filter(|v| !v.is_null());
        Ok(Self {
            name: text(&pack["pack"], "name")?,
            year,
            sources,
            prepared_on: text(&pack["prepared_on"], "prepared_on")?,
            checked: packs::is_reviewed(pack),
            reviewed_by: optional(&pack["reviewed_by"], "reviewed_by")?,
            reviewed_on: optional(&pack["reviewed_on"], "reviewed_on")?,
            income_tax: section("federal_income_tax")
                .map(parse_income_tax)
                .transpose()?,
            limits: section("retirement_limits").map(parse_limits).transpose()?,
            estimated: section("estimated_tax").map(parse_estimated).transpose()?,
            not_covered: data["not_in_this_pack"]
                .as_array()
                .map(|a| {
                    a.iter()
                        .filter_map(|s| s.as_str().map(str::to_owned))
                        .collect()
                })
                .unwrap_or_default(),
        })
    }

    /// Whether a person has checked the figures against the sources.
    #[must_use]
    pub fn reviewed(&self) -> bool {
        self.checked && self.reviewed_by.is_some() && self.reviewed_on.is_some()
    }

    /// `Ok` for a reviewed pack. Otherwise the refusal wording, which never
    /// contains a figure.
    pub fn require_reviewed(&self) -> std::result::Result<(), Refusal> {
        if self.reviewed() {
            Ok(())
        } else {
            Err(Refusal::Unreviewed)
        }
    }

    /// The tax table for a filing status key.
    #[must_use]
    pub fn brackets(&self, key: &str) -> Option<&[Bracket]> {
        let t = self.income_tax.as_ref()?;
        t.brackets
            .iter()
            .find(|(k, _)| k == key)
            .map(|(_, b)| b.as_slice())
    }

    /// The standard deduction for a filing status key.
    #[must_use]
    pub fn standard_deduction(&self, key: &str) -> Option<u64> {
        let t = self.income_tax.as_ref()?;
        t.standard_deduction
            .iter()
            .find(|(k, _)| k == key)
            .map(|(_, d)| *d)
    }

    /// The one-line statement shown on every screen: where the figures come
    /// from and who checked them.
    #[must_use]
    pub fn disclaimer(&self) -> String {
        let who = match (&self.reviewed_by, &self.reviewed_on) {
            (Some(by), Some(on)) if self.reviewed() => format!("reviewed by {by} on {on}"),
            _ => "not yet reviewed by a person".to_owned(),
        };
        format!(
            "This is general information, not tax or financial advice. Yearly figures come from the {} data pack for {}, prepared on {} and {}. Check anything that matters with a tax professional or the IRS.",
            self.name, self.year, self.prepared_on, who
        )
    }
}

/// Why a part of the plugin that needs yearly figures will not run.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Refusal {
    /// The pack has not been checked by a person.
    Unreviewed,
}

#[cfg(test)]
pub(crate) mod testing {
    use super::*;

    /// A SYNTHETIC pack for tests: round invented numbers for an invented
    /// year (2030). None of these figures is a real tax figure and none
    /// matches the shipped pack, so no test depends on real figures.
    pub fn synthetic_json(reviewed_by: Option<&str>, reviewed_on: Option<&str>) -> String {
        json!({
            "format": "family-assistant/data-pack",
            "pack": "synthetic-test-pack",
            "applies_to": "2030",
            "source": [ { "title": "SYNTHETIC TEST FIGURES, not real", "url": "https://example.invalid/synthetic" } ],
            "prepared_on": "2030-01-02",
            "reviewed_by": reviewed_by,
            "reviewed_on": reviewed_on,
            "data": {
                "tax_year": 2030,
                "federal_income_tax": {
                    "brackets": {
                        "single": [
                            { "over": 0, "rate_percent": 10, "tax_at_start_cents": 0 },
                            { "over": 10000, "rate_percent": 20, "tax_at_start_cents": 100000 },
                            { "over": 50000, "rate_percent": 30, "tax_at_start_cents": 900000 }
                        ],
                        "married_separate": [
                            { "over": 0, "rate_percent": 10 },
                            { "over": 10000, "rate_percent": 20 },
                            { "over": 50000, "rate_percent": 30 }
                        ],
                        "married_joint": [
                            { "over": 0, "rate_percent": 10, "tax_at_start_cents": 0 },
                            { "over": 20000, "rate_percent": 20, "tax_at_start_cents": 200000 },
                            { "over": 100000, "rate_percent": 30, "tax_at_start_cents": 1800000 }
                        ],
                        "head_of_household": [
                            { "over": 0, "rate_percent": 10, "tax_at_start_cents": 0 },
                            { "over": 15000, "rate_percent": 20, "tax_at_start_cents": 150000 },
                            { "over": 70000, "rate_percent": 30, "tax_at_start_cents": 1250000 }
                        ]
                    },
                    "standard_deduction": { "single": 10000, "married_separate": 10000, "married_joint": 20000, "head_of_household": 15000 },
                    "additional_standard_deduction_aged": { "married": 1000, "unmarried": 1500 }
                },
                "retirement_limits": {
                    "employer_plan": { "elective_deferral": 20000, "catch_up_age_50": 5000, "catch_up_ages_60_to_63": 10000 },
                    "ira": { "limit": 6000, "catch_up_age_50": 1000 },
                    "roth_ira_phase_out_magi": {
                        "single_or_head_of_household": { "from": 100000, "to": 120000 },
                        "married_joint": { "from": 200000, "to": 220000 },
                        "married_separate": { "from": 0, "to": 10000 }
                    }
                },
                "estimated_tax": {
                    "payments": [
                        { "key": "q1", "date": "2030-04-15", "title": "Federal estimated tax payment 1" },
                        { "key": "q2", "date": "2030-06-15", "title": "Federal estimated tax payment 2" },
                        { "key": "q3", "date": "2030-09-15", "title": "Federal estimated tax payment 3" },
                        { "key": "q4", "date": "2031-01-15", "title": "Federal estimated tax payment 4" }
                    ],
                    "last_payment_not_needed_if_filed_by": "2031-02-01",
                    "current_year_percent_to_avoid_penalty": 90,
                    "no_penalty_if_owed_under_dollars": 1000
                },
                "not_in_this_pack": ["State income tax"]
            }
        })
        .to_string()
    }

    /// Pack text as the host returns it from `packs.get`: `reviewed` added,
    /// true when both review fields are set (the host's rule).
    pub fn hosted(text: &str) -> Value {
        let mut pack: Value = text.parse().unwrap();
        pack["reviewed"] =
            json!(pack["reviewed_by"].is_string() && pack["reviewed_on"].is_string());
        pack
    }

    /// The synthetic pack, reviewed.
    pub fn reviewed() -> Pack {
        Pack::parse(&hosted(&synthetic_json(
            Some("m_test_reviewer"),
            Some("2030-01-03"),
        )))
        .unwrap()
    }

    /// The synthetic pack, unreviewed.
    pub fn unreviewed() -> Pack {
        Pack::parse(&hosted(&synthetic_json(None, None))).unwrap()
    }
}

#[cfg(test)]
mod tests {
    use super::testing::*;
    use super::*;

    #[test]
    fn shipped_pack_parses_names_its_sources_and_is_unreviewed() {
        let pack =
            Pack::parse(&hosted(include_str!("../assets/us-federal-tax-2026.json"))).unwrap();
        assert!(!pack.reviewed());
        assert_eq!(pack.require_reviewed(), Err(Refusal::Unreviewed));
        assert!(!pack.sources.is_empty());
        assert!(
            pack.sources
                .iter()
                .all(|s| s.url.starts_with("https://www.irs.gov/"))
        );
        // Structure only: every table is there and passed the pack's own
        // cross-check of thresholds against the published amounts.
        for key in STATUS_KEYS {
            assert!(pack.brackets(key).is_some_and(|b| b.len() >= 2), "{key}");
            assert!(pack.standard_deduction(key).is_some(), "{key}");
        }
        assert!(pack.limits.is_some());
        assert!(
            pack.estimated
                .as_ref()
                .is_some_and(|e| e.payments.len() == 4)
        );
        assert!(pack.disclaimer().contains("not yet reviewed"));
    }

    #[test]
    fn a_named_reviewer_and_date_make_a_pack_reviewed() {
        assert!(reviewed().reviewed());
        assert!(reviewed().require_reviewed().is_ok());
        assert!(
            reviewed()
                .disclaimer()
                .contains("reviewed by m_test_reviewer on 2030-01-03")
        );
        assert!(!unreviewed().reviewed());
        // The schema refuses a reviewer without a date; were the host to
        // say "reviewed" for one anyway, the plugin still does not.
        let mut half = hosted(&synthetic_json(Some("m_test_reviewer"), None));
        half["reviewed"] = json!(true);
        assert!(!Pack::parse(&half).unwrap().reviewed());
        // And the host's word decides: both fields set but not reviewed.
        let mut said_no = hosted(&synthetic_json(Some("m_test_reviewer"), Some("2030-01-03")));
        said_no["reviewed"] = json!(false);
        assert!(!Pack::parse(&said_no).unwrap().reviewed());
    }

    #[test]
    fn a_pack_without_a_source_or_with_a_typo_in_a_table_is_refused() {
        let mut v = hosted(&synthetic_json(Some("m_a"), Some("2030-01-03")));
        v["source"] = json!([]);
        assert!(Pack::parse(&v).is_err());

        // 10,000 at 10 percent is 1,000.00 = 100,000 cents; 100,001 is a typo.
        let mut v = hosted(&synthetic_json(Some("m_a"), Some("2030-01-03")));
        v["data"]["federal_income_tax"]["brackets"]["single"][1]["tax_at_start_cents"] =
            json!(100_001);
        assert!(Pack::parse(&v).is_err());

        assert!(Pack::parse(&json!({})).is_err());
        assert!(Pack::parse(&json!("nope")).is_err());
    }

    #[test]
    fn a_missing_section_is_none_not_a_guess() {
        let mut v = hosted(&synthetic_json(Some("m_a"), Some("2030-01-03")));
        v["data"]
            .as_object_mut()
            .unwrap()
            .remove("retirement_limits");
        let pack = Pack::parse(&v).unwrap();
        assert!(pack.limits.is_none());
        assert!(pack.income_tax.is_some());
    }
}
