//! Tests of the screens that need a reviewed pack, which the scenario files
//! cannot reach (they run against the shipped, unreviewed pack). They use
//! the SYNTHETIC test pack (`pack::testing`): invented round numbers for an
//! invented year, 2030. Single filers there pay 10% to 10,000, 20% to
//! 50,000 and 30% above, deduct 10,000, and the employer plan limit is
//! 20,000 (30,000 at ages 60 to 63). The arithmetic behind each figure
//! expected below is worked out in the tests of `tax` and `room`.

use super::*;
use crate::pack::testing::{reviewed, unreviewed};
use fa_contract::{Schema, validate};

fn file(as_of: &str, status: &str, extra: Value) -> FinancialFile {
    let mut data = json!({
        "household": { "filing_status": status, "state": "ZZ" },
        "people": [ { "member": "m_a", "birth_year": 1970, "employment": "employed" } ],
        "income": { "gross_annual": 60000 },
        "accounts": [ { "type": "traditional_401k", "owner": "m_a", "balance": 1, "annual_contribution": 18000 } ],
    });
    if let (Some(d), Value::Object(x)) = (data.as_object_mut(), extra) {
        d.extend(x);
    }
    serde_json::from_value(json!({
        "format": "family-assistant/summary", "kind": "financial", "version": 1,
        "as_of": as_of, "scope": "household", "owner": "h_home1", "source": "manual",
        "members": ["m_a"], "data": data,
    }))
    .unwrap()
}

fn valid(v: &Value) {
    validate(Schema::View, v).unwrap_or_else(|e| panic!("{e}"));
}

fn has(text: &str, wants: &[&str]) {
    for want in wants {
        assert!(text.contains(want), "missing {want}: {text}");
    }
}

#[test]
fn worked_example_tax_screen_with_payments() {
    // Single, 60,000 income, 18,000 into a traditional 401(k): taxable =
    // 60,000 - 18,000 - 10,000 = 32,000; tax = 10,000 x 10% + 22,000 x 20%
    // = 1,000 + 4,400 = 5,400.00. Paid 5,000 + 500 = 5,500, which is 100
    // above the estimate, so less than 1,000 is owed: the no-penalty note shows.
    let f = file(
        "2030-06-30",
        "single",
        json!({ "tax": { "withholding_ytd": 5000, "estimated_payments_ytd": 500 } }),
    );
    let screen = tax_screen("2030-07-01", &reviewed(), &f);
    valid(&screen);
    has(
        &screen.to_string(),
        &[
            "$5,400",
            "$32,000",
            "$18,000",
            "$5,500",
            "Paid above the estimate",
            "$100",
            "no underpayment penalty when you owe less than $1,000",
            "reviewed by m_test_reviewer",
            "ZZ",
        ],
    );
}

#[test]
fn worked_example_tax_screen_with_a_shortfall_and_an_old_file() {
    // Tax 5,400.00, paid 1,000: still 4,400 on the estimate. 90% is
    // 4,860.00, so 3,860 more is needed; two dates are ahead on 2030-07-01
    // (09-15 and 2031-01-15), 1,930 each.
    let f = file(
        "2030-06-30",
        "single",
        json!({ "tax": { "withholding_ytd": 1000 } }),
    );
    has(
        &tax_screen("2030-07-01", &reviewed(), &f).to_string(),
        &[
            "$4,400",
            "Still to pay on the estimate",
            "$4,860",
            "$3,860",
            "$1,930",
        ],
    );
    // A file from another year skips the comparison and says why.
    let f = file(
        "2031-01-02",
        "single",
        json!({ "tax": { "withholding_ytd": 1000 } }),
    );
    let screen = tax_screen("2031-01-03", &reviewed(), &f);
    valid(&screen);
    let text = screen.to_string();
    has(&text, &["is not from 2030"]);
    assert!(!text.contains("Still to pay"));
    // No tax section: nothing to compare.
    let f = file("2030-06-30", "single", json!({}));
    has(
        &tax_screen("2030-07-01", &reviewed(), &f).to_string(),
        &["no withholding or estimated payments"],
    );
}

#[test]
fn tax_screen_without_income_says_so_and_names_what_is_not_computed() {
    let mut f = file("2030-06-30", "single", json!({}));
    f.data.income = None;
    let screen = tax_screen("2030-07-01", &reviewed(), &f);
    valid(&screen);
    has(&screen.to_string(), &["no income section"]);
    let screen = tax_screen(
        "2030-07-01",
        &reviewed(),
        &file("2030-06-30", "single", json!({})),
    );
    has(
        &screen.to_string(),
        &[
            "State and local income tax.",
            "the data pack covers federal tax only",
            "Not in the data pack: State income tax",
        ],
    );
}

#[test]
fn worked_example_room_screen() {
    // Born 1970 (age 60 in 2030): employer plan limit 20,000 + 10,000 =
    // 30,000, 18,000 planned, 12,000 left. IRA: 6,000 + 1,000 = 7,000,
    // nothing planned, 7,000 left. Income 60,000 is below the single Roth
    // range (100,000 to 120,000), so there is no income warning.
    let f = file("2030-06-30", "single", json!({}));
    let members = vec![people::Member {
        id: "m_a".into(),
        label: "You".into(),
    }];
    let screen = room_screen(&reviewed(), &f, &members);
    valid(&screen);
    let text = screen.to_string();
    has(
        &text,
        &["\"who\":\"You\"", "$30,000", "$18,000", "$12,000", "$7,000"],
    );
    assert!(!text.contains("starts to shrink"));
    // Income 110,000 is inside the range.
    let mut f = file("2030-06-30", "single", json!({}));
    f.data.income.as_mut().unwrap().gross_annual = 110_000;
    has(
        &room_screen(&reviewed(), &f, &members).to_string(),
        &["starts to shrink"],
    );
    // 35,000 planned against 30,000 is 5,000 over.
    let f = file(
        "2030-06-30",
        "single",
        json!({ "accounts": [ { "type": "traditional_401k", "owner": "m_a", "balance": 1, "annual_contribution": 35000 } ] }),
    );
    has(
        &room_screen(&reviewed(), &f, &members).to_string(),
        &["Over by $5,000"],
    );
}

#[test]
fn the_refusal_screen_is_valid_names_sources_and_holds_no_figure() {
    let screen = refused(
        Some(&unreviewed()),
        "Tax estimate",
        Err(Refusal::Unreviewed),
    );
    valid(&screen);
    let text = screen.to_string();
    has(
        &text,
        &[
            "Not available until the tax data pack is reviewed",
            "https://example.invalid/synthetic",
            "not yet reviewed by a person",
        ],
    );
    assert!(!text.contains('$'));
    // A pack that could not be read is refused too.
    let screen = refused(None, "Tax estimate", Ok(()));
    valid(&screen);
    has(&screen.to_string(), &["could not be read"]);
}

#[test]
fn long_sentences_fit_a_list_line() {
    let long = "word ".repeat(60);
    let item = line("x", &long);
    assert!(item["title"].as_str().unwrap().chars().count() <= 120);
    assert_eq!(item["subtitle"], long.as_str());
    assert!(line("y", "short").get("subtitle").is_none());
}
