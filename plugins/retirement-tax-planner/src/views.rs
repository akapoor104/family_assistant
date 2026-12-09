//! `render`: every screen.
//!
//! Every page opens with the advice disclaimer and the data pack line (who
//! prepared the figures and whether a person reviewed them). No page is
//! shown in Kid or Hub mode: it is a money plugin and a child never has it
//! (DECISIONS 148); the `hide_in` on the root is a second guard.

use fa_plugin_sdk::prelude::*;
use fa_plugin_sdk::summary_files::financial::{AccountType, FilingStatus, FinancialFile};
use fa_plugin_sdk::summary_files::{Stored, SummaryFiles};

use crate::dates::Date;
use crate::pack::{Pack, Refusal};
use crate::{checklist, fmt, model, order, people, projection, room, summary, tax};

pub fn render(cx: &Ctx, view: &str, params: &Value) -> Result<Value> {
    model::guard(cx)?;
    people::remember(cx)?;
    let sf = model::sf()?;
    let pack = Pack::load();
    if let Err(e) = &pack {
        log::warn(&format!("{e}"));
    }
    let pack = pack.ok();
    // The summary file screens belong to the SDK; they get the same
    // disclaimer at the top and the same modes as every other screen.
    if let Some(mut screen) = sf.render(cx, view, params)? {
        if screen["type"] == "page"
            && let Some(children) = screen["children"].as_array_mut()
        {
            children.insert(0, disclaimer(pack.as_ref()));
            screen = ui::with(screen, json!({ "hide_in": ["kid", "hub"] }));
        }
        return Ok(screen);
    }
    match view {
        "home" => home(cx, &sf, pack.as_ref()),
        "projection" => projection_page(&sf, pack.as_ref(), params),
        "room" => room_page(&sf, pack.as_ref()),
        "withdrawal_order" => withdrawal_page(&sf, pack.as_ref()),
        "tax_estimate" => tax_page(cx, &sf, pack.as_ref()),
        "checklist" => checklist_page(cx, pack.as_ref()),
        _ => Err(Error::invalid("unknown view")),
    }
}

// ---- shared pieces ---------------------------------------------------------

/// The advice disclaimer, with the pack line. Present on every page.
fn disclaimer(pack: Option<&Pack>) -> Value {
    let text = match pack {
        Some(p) => p.disclaimer(),
        None => "This is general information, not tax or financial advice. The yearly tax data pack could not be read, so nothing that needs yearly figures is shown.".to_owned(),
    };
    let simple = match pack {
        Some(p) if p.reviewed() => {
            "Information only, not advice. The yearly figures were checked by a person."
        }
        _ => "Information only, not advice. The yearly figures have not been checked by a person.",
    };
    ui::with(
        ui::callout("disclaimer", &text),
        json!({ "id": "disclaimer", "simple_text": simple }),
    )
}

fn page(title: &str, pack: Option<&Pack>, children: Vec<Value>) -> Value {
    let mut all = vec![disclaimer(pack)];
    all.extend(children);
    ui::with(ui::page(title, all), json!({ "hide_in": ["kid", "hub"] }))
}

fn back() -> Value {
    ui::view_button("Back to the plan", "home", json!({}))
}

fn latest(sf: &SummaryFiles) -> Result<Option<Stored<FinancialFile>>> {
    sf.latest_financial()
}

fn no_file(pack: Option<&Pack>, title: &str) -> Value {
    page(
        title,
        pack,
        vec![
            ui::empty(
                "No financial summary yet",
                Some(ui::view_button(
                    "Start the interview",
                    "financial_interview",
                    json!({}),
                )),
            ),
            ui::view_button("Import a file instead", "financial_import", json!({})),
            back(),
        ],
    )
}

fn row(cells: &[(&str, String)]) -> Value {
    let mut c = json!({});
    for (k, v) in cells {
        c[*k] = json!(v);
    }
    json!({ "cells": c })
}

/// A list line for a sentence: the title is the sentence cut to the
/// 120-character limit and, when cut, the whole sentence is the subtitle.
fn line(id: &str, text: &str) -> Value {
    if text.chars().count() <= 120 {
        return ui::item(id, text);
    }
    let cut: String = text.chars().take(117).collect();
    let cut = cut.trim_end();
    ui::with(
        ui::item(id, &format!("{cut}...")),
        json!({ "subtitle": text }),
    )
}

fn label_of(members: &[people::Member], id: &str) -> String {
    members
        .iter()
        .find(|m| m.id == id)
        .map_or_else(|| "A member".to_owned(), |m| m.label.clone())
}

fn status_label(s: FilingStatus) -> &'static str {
    s.label()
}

// ---- the refusal -----------------------------------------------------------

/// The page shown instead of a tax estimate or contribution room when the
/// pack cannot be used. It says why and what an administrator must do, and
/// shows no figure.
fn refused(pack: Option<&Pack>, title: &str, why: Result<(), Refusal>) -> Value {
    let mut children = Vec::new();
    match (pack, why) {
        (Some(p), Err(Refusal::Unreviewed)) => {
            children.push(ui::with(
                ui::callout(
                    "warning",
                    "The yearly tax figures come from a data pack that no person has checked yet, so this screen will not show a result from them. The projection, the withdrawal order and the checklist dates still work.",
                ),
                json!({
                    "title": "Not available until the tax data pack is reviewed",
                    "simple_text": "This part is switched off until a person checks the yearly tax figures.",
                }),
            ));
            children.push(ui::section(
                "What an administrator needs to do",
                vec![ui::list(
                    vec![
                        line("step1", "Open each source below and check every figure in the pack against it."),
                        line("step2", "In the pack file, replace reviewed_by with your own member id and reviewed_on with today's date."),
                        line("step3", "Install the plugin again. This screen then works by itself."),
                    ],
                    "",
                )],
            ));
            let sources = p
                .sources
                .iter()
                .enumerate()
                .map(|(i, s)| {
                    ui::with(
                        ui::item(&format!("src{i}"), &s.url),
                        json!({ "subtitle": s.title }),
                    )
                })
                .collect();
            children.push(ui::section(
                "Sources to check against",
                vec![ui::list(sources, "")],
            ));
        }
        _ => {
            children.push(ui::callout(
                "warning",
                "The yearly tax data pack could not be read, so this screen cannot show a result. Ask an administrator to check the plugin's data pack.",
            ));
        }
    }
    children.push(back());
    page(title, pack, children)
}

// ---- home ------------------------------------------------------------------

fn home(cx: &Ctx, sf: &SummaryFiles, pack: Option<&Pack>) -> Result<Value> {
    let mut children = Vec::new();
    let file = latest(sf)?;
    match &file {
        None => {
            children.push(ui::empty(
                "No financial summary yet",
                Some(ui::view_button(
                    "Start the interview",
                    "financial_interview",
                    json!({}),
                )),
            ));
            children.push(ui::view_button(
                "Import a file instead",
                "financial_import",
                json!({}),
            ));
        }
        Some(stored) => {
            let state = summary::PlanState::of(Some(&stored.file.as_of), cx.today());
            let mut facts = vec![
                ui::stat("Summary as of", fmt::long_date(&stored.file.as_of)),
                ui::stat("Version", stored.version),
            ];
            if state == summary::PlanState::NeedsUpdate {
                facts.push(ui::callout(
                    "warning",
                    "This summary is more than a year old. Update it so the results reflect today.",
                ));
            }
            children.push(ui::section("Your financial summary", facts));
            children.push(ui::section(
                "What you can see",
                vec![
                    ui::view_button("Retirement projection", "projection", json!({})),
                    ui::view_button("Contribution room", "room", json!({})),
                    ui::view_button("Tax estimate", "tax_estimate", json!({})),
                    ui::view_button("Withdrawal order", "withdrawal_order", json!({})),
                    ui::view_button("Tax checklist", "checklist", json!({})),
                ],
            ));
            children.push(ui::section(
                "Keep the summary current",
                vec![
                    ui::view_button("Edit the summary", "financial_edit", json!({})),
                    ui::view_button(
                        "Go through the interview again",
                        "financial_interview",
                        json!({ "restart": true }),
                    ),
                    ui::view_button("Import a file", "financial_import", json!({})),
                    ui::view_button("Earlier versions", "financial_versions", json!({})),
                ],
            ));
        }
    }
    children.push(people_section()?);
    Ok(page("Retirement and tax", pack, children))
}

/// Who is in the plan, with a name each can change.
fn people_section() -> Result<Value> {
    let members = people::all()?;
    let mut inner = vec![ui::callout(
        "info",
        "Each adult who opens this plugin is added to the plan. The name is only for this screen and is never saved in the summary file.",
    )];
    for m in &members {
        inner.push(ui::with(
            ui::form(
                "set_label",
                "Save name",
                vec![ui::with(
                    ui::field("label", "Name on screen", "text"),
                    json!({ "value": m.label, "required": true }),
                )],
            ),
            json!({ "title": m.label, "payload": { "member": m.id } }),
        ));
        inner.push(ui::with(
            ui::action_button(
                &format!("Take {} out of the plan", m.label),
                "remove_person",
                json!({ "member": m.id }),
            ),
            json!({ "style": "danger", "confirm": "Take this person out of the plan?" }),
        ));
    }
    Ok(ui::section("Who is in the plan", inner))
}

// ---- projection ------------------------------------------------------------

fn projection_page(sf: &SummaryFiles, pack: Option<&Pack>, params: &Value) -> Result<Value> {
    let title = "Retirement projection";
    let Some(stored) = latest(sf)? else {
        return Ok(no_file(pack, title));
    };
    let fin = &stored.file.data;
    let year = Date::parse(&stored.file.as_of).map_or(0, |d| d.year);
    let assumptions = projection::Assumptions::from_file(fin);
    let all = match projection::scenarios(fin, year) {
        Ok(all) => all,
        Err(missing) => {
            return Ok(page(
                title,
                pack,
                vec![
                    ui::callout("warning", missing.sentence()),
                    ui::view_button("Edit the summary", "financial_edit", json!({})),
                    back(),
                ],
            ));
        }
    };

    let mut children = Vec::new();
    // Assumptions, with the ones that were filled in.
    let mut a = vec![
        ui::stat("Inflation", fmt::percent(assumptions.inflation)),
        ui::stat("Stock return", fmt::percent(assumptions.stocks)),
        ui::stat("Bond return", fmt::percent(assumptions.bonds)),
        ui::callout(
            "info",
            &format!(
                "The lower and higher scenarios move the stock and bond returns {} points down and up. They show a range, not a forecast.",
                projection::SPREAD
            ),
        ),
    ];
    if !assumptions.defaulted.is_empty() {
        a.push(ui::callout(
            "warning",
            &format!(
                "Your summary does not give: {}. This screen used its own starting figures for them (inflation {}, stocks {}, bonds {}). Add your own in the summary.",
                assumptions.defaulted.join(", "),
                fmt::percent(projection::DEFAULT_INFLATION),
                fmt::percent(projection::DEFAULT_STOCKS),
                fmt::percent(projection::DEFAULT_BONDS),
            ),
        ));
    }
    children.push(ui::section("Assumptions", a));

    // The three scenarios side by side.
    let rows: Vec<Value> = all
        .iter()
        .map(|o| {
            row(&[
                ("scenario", o.name.to_owned()),
                ("at_retirement", fmt::from_f64(o.balance_at_retirement)),
                ("lasts", lasts_text(o)),
            ])
        })
        .collect();
    children.push(ui::section(
        &format!("Spending starts in {}", all[0].retired_from),
        vec![json!({
            "type": "table",
            "columns": [
                { "key": "scenario", "label": "Scenario" },
                { "key": "at_retirement", "label": "Savings when spending starts", "align": "end" },
                { "key": "lasts", "label": "How long it lasts" },
            ],
            "rows": rows,
        })],
    ));

    // Chart of balances.
    let series: Vec<Value> = all
        .iter()
        .map(|o| {
            let points: Vec<Value> = o
                .rows
                .iter()
                .map(|r| json!({ "x": r.year.to_string(), "y": r.balance.round() }))
                .collect();
            json!({ "label": o.name, "points": points })
        })
        .collect();
    children.push(json!({
        "type": "chart", "kind": "line", "title": "Savings at the end of each year",
        "unit": "USD", "series": series,
    }));

    // Year by year for one scenario.
    let pick = params
        .get("scenario")
        .and_then(Value::as_u64)
        .and_then(|i| usize::try_from(i).ok())
        .filter(|i| *i < all.len())
        .unwrap_or(1);
    let o = &all[pick];
    let table_rows: Vec<Value> = o
        .rows
        .iter()
        .map(|r| {
            row(&[
                ("year", r.year.to_string()),
                ("age", r.age.to_string()),
                ("added", fmt::from_f64(r.added)),
                ("need", fmt::from_f64(r.need)),
                ("ss", fmt::from_f64(r.social_security)),
                ("out", fmt::from_f64(r.withdrawal)),
                ("balance", fmt::from_f64(r.balance)),
            ])
        })
        .collect();
    let mut by_year = vec![json!({
        "type": "table",
        "columns": [
            { "key": "year", "label": "Year" },
            { "key": "age", "label": "Oldest age", "align": "end" },
            { "key": "added", "label": "Saved", "align": "end" },
            { "key": "need", "label": "Spending", "align": "end" },
            { "key": "ss", "label": "Social Security", "align": "end" },
            { "key": "out", "label": "Taken from savings", "align": "end" },
            { "key": "balance", "label": "Savings at year end", "align": "end" },
        ],
        "rows": table_rows,
    })];
    for (i, (name, _)) in projection::SCENARIOS.iter().enumerate() {
        if i != pick {
            by_year.push(ui::view_button(
                &format!("Show the {} year by year", name.to_lowercase()),
                "projection",
                json!({ "scenario": i }),
            ));
        }
    }
    children.push(ui::section(
        &format!("Year by year: {}", o.name.to_lowercase()),
        by_year,
    ));

    // What is and is not in the model.
    let excluded = fin
        .accounts
        .iter()
        .flatten()
        .filter(|a| order::rank(a.kind).is_none() && a.balance > 0)
        .count();
    let mut notes: Vec<Value> = projection::MODEL_NOTES
        .iter()
        .enumerate()
        .map(|(i, n)| line(&format!("n{i}"), n))
        .collect();
    if excluded > 0 {
        notes.push(ui::item(
            "excluded",
            &format!(
                "{excluded} account(s) in your summary are of a kind the projection leaves out."
            ),
        ));
    }
    children.push(ui::section(
        "How this is worked out",
        vec![ui::list(notes, "")],
    ));
    children.push(back());
    Ok(page("Retirement projection", pack, children))
}

fn lasts_text(o: &projection::Outcome) -> String {
    match (o.depleted_year, o.years_covered()) {
        (Some(y), Some(n)) => format!("Runs out in {y}, {n} years after spending starts"),
        _ => format!(
            "Lasts through {} (the youngest person at {})",
            o.end_year,
            projection::PLAN_TO_AGE
        ),
    }
}

// ---- contribution room -----------------------------------------------------

fn room_page(sf: &SummaryFiles, pack: Option<&Pack>) -> Result<Value> {
    let title = "Contribution room";
    let Some(pack) = pack else {
        return Ok(refused(None, title, Ok(())));
    };
    if let Err(why) = pack.require_reviewed() {
        return Ok(refused(Some(pack), title, Err(why)));
    }
    let Some(stored) = latest(sf)? else {
        return Ok(no_file(Some(pack), title));
    };
    let members = people::all()?;
    Ok(room_screen(pack, &stored.file, &members))
}

/// The contribution room screen for a reviewed pack and a file.
fn room_screen(pack: &Pack, file: &FinancialFile, members: &[people::Member]) -> Value {
    let title = "Contribution room";
    let fin = &file.data;
    let Some(lines) = room::lines(pack, fin) else {
        return page(
            title,
            Some(pack),
            vec![
                ui::callout(
                    "warning",
                    "The tax data pack has no contribution limits, so room cannot be worked out.",
                ),
                back(),
            ],
        );
    };
    let rows: Vec<Value> = lines
        .iter()
        .map(|l| {
            let left = if l.over_by() > 0 {
                format!("Over by {}", fmt::dollars(l.over_by()))
            } else {
                fmt::dollars(l.room())
            };
            row(&[
                ("who", label_of(members, &l.member)),
                ("plan", l.plan.title().to_owned()),
                ("limit", fmt::dollars(l.total_limit())),
                ("planned", fmt::dollars(l.planned)),
                ("left", left),
            ])
        })
        .collect();
    let mut children = vec![
        ui::callout(
            "info",
            &format!(
                "Limits for {}. Age is worked out at the end of {} from the birth year, and the extra amount for age 50 and older, or 60 to 63 in an employer plan, is included.",
                pack.year, pack.year
            ),
        ),
        json!({
            "type": "table",
            "columns": [
                { "key": "who", "label": "Who" },
                { "key": "plan", "label": "Plan" },
                { "key": "limit", "label": "Limit with extra", "align": "end" },
                { "key": "planned", "label": "Planned this year", "align": "end" },
                { "key": "left", "label": "Room left", "align": "end" },
            ],
            "rows": rows,
            "empty_text": "No one in the summary.",
        }),
    ];
    // Roth IRA income warning.
    let gross = fin.income.as_ref().map(|i| i.gross_annual);
    if let (Some(limits), Some(gross)) = (pack.limits.as_ref(), gross) {
        let note = match room::roth_income(limits, fin.household.filing_status, gross) {
            room::RothIncome::Within => Some(
                "Your income is inside the range where the Roth IRA limit starts to shrink, so your allowed amount may be lower than shown.",
            ),
            room::RothIncome::Above => Some(
                "Your income is at or above the top of the range for a Roth IRA contribution, so you may not be able to contribute to one directly.",
            ),
            room::RothIncome::Unknown => Some(
                "The data pack has no Roth IRA income range for your filing status, so whether it applies to you is not checked.",
            ),
            room::RothIncome::Below => None,
        };
        if let Some(note) = note {
            children.push(ui::callout(
                "warning",
                &format!("{note} The rule uses a measure of income that your summary does not hold, so this is only a signal."),
            ));
        }
    } else if gross.is_none() {
        children.push(ui::callout(
            "info",
            "Your summary has no income, so the Roth IRA income check was skipped.",
        ));
    }
    let mut left_out: Vec<Value> = room::NOT_COMPUTED
        .iter()
        .enumerate()
        .map(|(i, n)| line(&format!("o{i}"), n))
        .collect();
    for (i, n) in pack.not_covered.iter().enumerate() {
        left_out.push(line(
            &format!("p{i}"),
            &format!("Not in the data pack: {n}"),
        ));
    }
    children.push(ui::section(
        "What this does not work out",
        vec![ui::list(left_out, "")],
    ));
    children.push(back());
    page(title, Some(pack), children)
}

// ---- withdrawal order ------------------------------------------------------

fn withdrawal_page(sf: &SummaryFiles, pack: Option<&Pack>) -> Result<Value> {
    let title = "Withdrawal order";
    let kinds: Vec<AccountType> = match latest(sf)? {
        Some(s) => s
            .file
            .data
            .accounts
            .iter()
            .flatten()
            .map(|a| a.kind)
            .collect(),
        None => AccountType::ALL.to_vec(),
    };
    let steps = order::order(&kinds);
    let mut children = vec![ui::callout(
        "info",
        "A general rule of thumb for which accounts to draw on first once you are spending your savings. It is not a recommendation for your household.",
    )];
    if steps.is_empty() {
        children.push(ui::empty("No savings accounts in your summary", None));
    }
    let items: Vec<Value> = steps
        .iter()
        .enumerate()
        .map(|(i, s)| {
            let accounts: Vec<&str> = s.accounts.iter().map(|k| k.label()).collect();
            ui::with(
                ui::item(
                    &format!("step{}", i + 1),
                    &format!("{}. {}", i + 1, s.group.title()),
                ),
                json!({ "subtitle": s.group.why(), "note": accounts.join(", ") }),
            )
        })
        .collect();
    children.push(ui::section("First to last", vec![ui::list(items, "")]));
    let caveats: Vec<Value> = order::CAVEATS
        .iter()
        .enumerate()
        .map(|(i, c)| line(&format!("c{i}"), c))
        .collect();
    children.push(ui::section(
        "Things to keep in mind",
        vec![ui::list(caveats, "")],
    ));
    children.push(back());
    Ok(page(title, pack, children))
}

// ---- tax estimate ----------------------------------------------------------

fn tax_page(cx: &Ctx, sf: &SummaryFiles, pack: Option<&Pack>) -> Result<Value> {
    let title = "Tax estimate";
    let Some(pack) = pack else {
        return Ok(refused(None, title, Ok(())));
    };
    if let Err(why) = pack.require_reviewed() {
        return Ok(refused(Some(pack), title, Err(why)));
    }
    let Some(stored) = latest(sf)? else {
        return Ok(no_file(Some(pack), title));
    };
    Ok(tax_screen(cx.today(), pack, &stored.file))
}

/// The tax estimate screen for a reviewed pack and a file.
fn tax_screen(today: &str, pack: &Pack, file: &FinancialFile) -> Value {
    let title = "Tax estimate";
    let stored_as_of = file.as_of.as_str();
    let fin = &file.data;
    let est = match tax::estimate(pack, fin) {
        Ok(e) => e,
        Err(missing) => {
            return page(
                title,
                Some(pack),
                vec![ui::callout("warning", missing.sentence()), back()],
            );
        }
    };
    let mut children = vec![ui::callout(
        "info",
        &format!(
            "A federal income tax estimate for {}, filing status: {}.",
            est.tax_year,
            status_label(fin.household.filing_status)
        ),
    )];
    // The steps.
    let mut steps = vec![row(&[
        ("step", "Income".into()),
        ("amount", fmt::dollars(est.gross)),
    ])];
    if est.pretax > 0 {
        steps.push(row(&[
            ("step", "Minus pre-tax 401(k) contributions".into()),
            ("amount", fmt::dollars(est.pretax)),
        ]));
    }
    steps.push(row(&[
        ("step", "Minus the standard deduction".into()),
        ("amount", fmt::dollars(est.standard_deduction)),
    ]));
    if est.aged_extra > 0 {
        steps.push(row(&[
            (
                "step",
                format!(
                    "Minus the extra for {} person(s) aged 65 or older",
                    est.aged_people
                ),
            ),
            ("amount", fmt::dollars(est.aged_extra)),
        ]));
    }
    steps.push(row(&[
        ("step", "Taxable income".into()),
        ("amount", fmt::dollars(est.taxable)),
    ]));
    steps.push(row(&[
        ("step", "Estimated federal income tax".into()),
        ("amount", fmt::from_cents(est.tax_cents)),
    ]));
    children.push(json!({
        "type": "table",
        "columns": [ { "key": "step", "label": "Step" }, { "key": "amount", "label": "Amount", "align": "end" } ],
        "rows": steps,
    }));
    children.push(ui::stat(
        "Rate on your last dollar",
        format!("{}%", est.marginal_percent),
    ));
    let tenths = est.effective_tenths();
    children.push(ui::stat(
        "Share of income paid as tax",
        format!("{}.{}%", tenths / 10, tenths % 10),
    ));

    if fin
        .tax
        .as_ref()
        .and_then(|t| t.last_year.as_ref())
        .and_then(|l| l.deduction)
        == Some(fa_plugin_sdk::summary_files::financial::Deduction::Itemized)
    {
        children.push(ui::callout(
            "warning",
            "Last year you itemized. This estimate uses the standard deduction, so it may be higher than your real tax.",
        ));
    }

    // Against what has been paid.
    let file_year = Date::parse(stored_as_of).map(|d| d.year);
    match (fin.tax.as_ref(), pack.estimated.as_ref(), file_year) {
        (Some(t), Some(estimated), Some(y)) if y == pack.year => {
            let c = tax::compare(
                estimated,
                est.tax_cents,
                t.withholding_ytd.unwrap_or(0),
                t.estimated_payments_ytd.unwrap_or(0),
                today,
            );
            children.push(compare_section(estimated, &c));
        }
        (None, _, _) => children.push(ui::callout(
            "info",
            "Your summary has no withholding or estimated payments, so there is nothing to compare the estimate with.",
        )),
        (Some(_), None, _) => children.push(ui::callout(
            "info",
            "The data pack has no estimated tax rules, so the comparison with what you have paid is skipped.",
        )),
        (Some(_), Some(_), _) => children.push(ui::callout(
            "info",
            &format!(
                "Your summary is not from {}, the year of the data pack, so the comparison with what you have paid is skipped. Update the summary to see it.",
                pack.year
            ),
        )),
    }

    // Left out.
    let mut left_out: Vec<Value> = tax::NOT_COMPUTED
        .iter()
        .enumerate()
        .map(|(i, n)| line(&format!("o{i}"), n))
        .collect();
    left_out.push(line(
        "state",
        &format!(
            "Tax for the state of {}: the data pack covers federal tax only.",
            fin.household.state
        ),
    ));
    for (i, n) in pack.not_covered.iter().enumerate() {
        left_out.push(line(
            &format!("p{i}"),
            &format!("Not in the data pack: {n}"),
        ));
    }
    if fin
        .income
        .as_ref()
        .and_then(|i| i.by_type.as_ref())
        .is_none()
    {
        left_out.push(line("types", "Your summary gives no split of income by type, so all of it is treated as wages for the 401(k) limit."));
    }
    children.push(ui::section(
        "What this does not work out",
        vec![ui::list(left_out, "")],
    ));
    children.push(back());
    page(title, Some(pack), children)
}

fn compare_section(est: &crate::pack::Estimated, c: &tax::Comparison) -> Value {
    let mut inner = vec![
        ui::stat(
            "Withholding and payments so far",
            fmt::from_cents(c.paid_cents),
        ),
        ui::stat(
            if c.remaining_cents < 0 {
                "Paid above the estimate"
            } else {
                "Still to pay on the estimate"
            },
            fmt::signed_cents(c.remaining_cents.abs()),
        ),
    ];
    if c.owes_under_limit {
        inner.push(ui::callout(
            "tip",
            &format!(
                "The IRS generally charges no underpayment penalty when you owe less than {} after withholding and credits.",
                fmt::dollars(est.no_penalty_if_owed_under)
            ),
        ));
    } else if c.needed_more_cents > 0 {
        inner.push(ui::callout(
            "warning",
            &format!(
                "Paying {} of this year's tax ({}) by year end generally avoids a penalty. That is {} more than you have paid so far.",
                fmt::percent(est.current_year_percent as f64),
                fmt::from_cents(c.required_cents),
                fmt::from_cents(c.needed_more_cents)
            ),
        ));
        if !c.dates_ahead.is_empty() {
            inner.push(ui::stat(
                &format!(
                    "Split evenly over {} payment date(s) still ahead",
                    c.dates_ahead.len()
                ),
                fmt::from_cents(c.per_date_cents),
            ));
        }
    } else {
        inner.push(ui::callout(
            "tip",
            "What you have paid already meets the amount that generally avoids a penalty.",
        ));
    }
    inner.push(ui::callout(
        "info",
        "There is another rule based on last year's tax that is not worked out here. Withholding so far may be only part of a full year's, so this is a snapshot.",
    ));
    ui::section("Against what you have paid", inner)
}

// ---- checklist -------------------------------------------------------------

fn checklist_page(cx: &Ctx, pack: Option<&Pack>) -> Result<Value> {
    let title = "Tax checklist";
    let Some(pack) = pack else {
        return Ok(page(
            title,
            None,
            vec![
                ui::callout(
                    "warning",
                    "The tax data pack could not be read, so there are no dates to show.",
                ),
                back(),
            ],
        ));
    };
    let today = cx.today();
    let items: Vec<Value> = checklist::items(pack)
        .iter()
        .map(|i| {
            let days = Date::parse(today)
                .zip(Date::parse(&i.date))
                .map(|(t, d)| t.days_until(d));
            let (status, note) = match days {
                Some(d) if d < 0 => ("none", "Past"),
                Some(d) if d <= 14 => ("attention", "Coming up soon"),
                _ => ("ok", "Later"),
            };
            ui::with(
                ui::item(&i.source_ref, &i.title),
                json!({ "subtitle": fmt::long_date(&i.date), "note": note, "status": status }),
            )
        })
        .collect();
    let mut children = Vec::new();
    if !pack.reviewed() {
        children.push(ui::callout(
            "warning",
            "These dates come from a data pack no person has checked yet. Confirm each one with the IRS before relying on it.",
        ));
    }
    children.push(ui::section(
        &format!("Estimated tax payments for {}", pack.year),
        vec![ui::list(items, "The data pack has no payment dates.")],
    ));
    if let Some(d) = pack
        .estimated
        .as_ref()
        .and_then(|e| e.last_not_needed_if_filed_by.as_deref())
    {
        children.push(ui::callout(
            "info",
            &format!(
                "The last payment is not needed if you file your return by {} and pay the whole balance with it.",
                fmt::long_date(d)
            ),
        ));
    }
    children.push(ui::callout(
        "info",
        "If a date falls on a weekend or holiday, the next business day counts. Estimated payments matter if tax is not fully withheld from pay.",
    ));
    children.push(ui::action_button(
        "Add these dates to my tasks",
        "sync_tasks",
        json!({}),
    ));
    children.push(ui::callout(
        "tip",
        "Each January a task reminds an administrator to review the tax data pack for the new year. Tasks show only as \"Money reminder\" outside this app.",
    ));
    children.push(back());
    Ok(page(title, Some(pack), children))
}

#[cfg(test)]
#[path = "views_tests.rs"]
mod tests;
