//! The summary card and the review report.
//!
//! Neither names a plan, a person or a place: they say how many plans are
//! coming up and the kind and date of the next one.

use fa_plugin_sdk::prelude::*;

use crate::model::{self, Plan};

/// A plan with an open item this close to its date needs a look.
const ATTENTION_DAYS: i64 = 7;

/// Plans still ahead, soonest first.
fn upcoming<'a>(plans: &'a [Plan], today: &str) -> Vec<&'a Plan> {
    let mut up: Vec<&Plan> = plans.iter().filter(|p| p.is_upcoming(today)).collect();
    up.sort_by(|a, b| a.date.cmp(&b.date));
    up
}

/// The card other people see (Home, Family, Summary-level sharing). It uses
/// only the manifest's `safe_fields`: a status, how many plans are coming
/// up and the kind and date of the next. Never a title, a person or a place.
pub fn summary(cx: &Ctx) -> Result<Value> {
    let today = cx.today();
    let plans = model::plans()?;
    let up = upcoming(&plans, today);

    let urgent_soon = up.iter().any(|p| {
        p.days_left(today)
            .is_some_and(|d| (0..=ATTENTION_DAYS).contains(&d))
            && p.done_count() < p.items.len()
    });
    let (status, headline) = match (up.len(), urgent_soon) {
        (0, _) => (Status::None, "No plans yet".to_owned()),
        (n, true) => (
            Status::Attention,
            format!("{n} {} coming up, one is close", plural(n)),
        ),
        (n, false) => (Status::Ok, format!("{n} {} coming up", plural(n))),
    };
    let mut metrics = vec![("Coming up", up.len().to_string())];
    if let Some(next) = up.first() {
        metrics.push((
            "Next",
            format!("{} on {}", next.kind.label(), model::date_label(&next.date)),
        ));
    }
    Ok(ui::summary(status, &headline, metrics))
}

fn plural(n: usize) -> &'static str {
    if n == 1 { "plan" } else { "plans" }
}

/// The first and last day of a review period: a month (`2027-03`), a
/// quarter (`2027-Q1`) or a year (`2027`). The last day is `-31` for every
/// month: dates sort as text, so it works as an upper bound.
fn range(period: &str) -> Option<(String, String)> {
    let year: u32 = period.get(0..4)?.parse().ok()?;
    let rest = period.get(4..)?;
    let (first, last) = if rest.is_empty() {
        (1, 12)
    } else if let Some(q) = rest.strip_prefix("-Q") {
        let q: u32 = q.parse().ok().filter(|q| (1..=4).contains(q))?;
        (q * 3 - 2, q * 3)
    } else {
        let m: u32 = rest
            .strip_prefix('-')?
            .parse()
            .ok()
            .filter(|m| (1..=12).contains(m))?;
        (m, m)
    };
    Some((
        format!("{year:04}-{first:02}-01"),
        format!("{year:04}-{last:02}-31"),
    ))
}

/// What was planned and ticked off in the period, and what is open now.
pub fn report(cx: &Ctx, period: &str) -> Result<Value> {
    let (from, to) =
        range(period).ok_or_else(|| Error::invalid("period is not a month, quarter or year"))?;
    let today = cx.today();
    let plans = model::plans()?;
    let in_period = |d: &str| d >= from.as_str() && d <= to.as_str();

    let held = plans
        .iter()
        .filter(|p| in_period(&p.date) && p.date.as_str() <= today)
        .count();
    let ticked = plans
        .iter()
        .flat_map(|p| &p.items)
        .filter(|i| i.done_on.as_deref().is_some_and(in_period))
        .count();
    let open_soon: usize = upcoming(&plans, today)
        .iter()
        .take(3)
        .map(|p| p.items.len() - p.done_count())
        .sum();

    let mut highlights = Vec::new();
    if held > 0 {
        highlights.push(format!("{held} {} took place", plural(held)));
    }
    if ticked > 0 {
        highlights.push(format!("{ticked} checklist items were ticked off"));
    }
    let mut next_steps = Vec::new();
    if open_soon > 0 {
        next_steps.push(format!(
            "{open_soon} checklist items are still open on the next plans"
        ));
    }
    Ok(json!({
        "period": period,
        "title": "Event planner",
        "highlights": highlights,
        "numbers": [
            { "label": "Plans held", "value": held.to_string() },
            { "label": "Checklist items done", "value": ticked.to_string() },
        ],
        "next_steps": next_steps,
    }))
}

#[cfg(test)]
mod tests {
    use super::range;

    #[test]
    fn periods() {
        assert_eq!(
            range("2027"),
            Some(("2027-01-01".into(), "2027-12-31".into()))
        );
        assert_eq!(
            range("2027-Q2"),
            Some(("2027-04-01".into(), "2027-06-31".into()))
        );
        assert_eq!(
            range("2027-03"),
            Some(("2027-03-01".into(), "2027-03-31".into()))
        );
        assert_eq!(range("2027-13"), None);
        assert_eq!(range("soon"), None);
    }
}
