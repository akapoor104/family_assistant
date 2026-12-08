//! The summary card and the review report.

use fa_plugin_sdk::prelude::*;

use crate::dates::Date;
use crate::model::{self, Plan};

/// The card other people see (Home, Family, Summary-level sharing). It uses
/// only the manifest's `safe_fields`: a status, the weeks in a row and the
/// built-in wording of the next milestone. No skill, target, role or minutes.
pub fn summary(cx: &Ctx) -> Result<Value> {
    let plans: Vec<Plan> = model::plans()?
        .into_iter()
        .filter(Plan::is_active)
        .collect();
    // The plan with the longest streak speaks for the member.
    let Some(best) = plans.iter().max_by_key(|p| p.streak_weeks) else {
        return Ok(ui::summary(Status::None, "No skill plan yet", vec![]));
    };
    let weeks = best.streak_weeks;
    let stalled = weeks == 0 && started_days_ago(best, cx.today()).is_some_and(|d| d >= 8);
    let (status, headline) = if weeks > 0 {
        (
            Status::Ok,
            format!("{weeks} {} of practice in a row", plural(weeks)),
        )
    } else if stalled {
        (Status::Attention, "No practice marked lately".to_owned())
    } else {
        (Status::Ok, "Skill plan started".to_owned())
    };
    let mut metrics = vec![("Weeks in a row", weeks.to_string())];
    if let Some(m) = best.next_milestone() {
        metrics.push(("Next milestone", m.public_label().to_owned()));
    }
    Ok(ui::summary(status, &headline, metrics))
}

fn plural(n: u32) -> &'static str {
    if n == 1 { "week" } else { "weeks" }
}

fn started_days_ago(plan: &Plan, today: &str) -> Option<i64> {
    Some(Date::parse(&plan.started)?.days_until(Date::parse(today)?))
}

/// The first and last day of a review period: a month (`2027-03`), a
/// quarter (`2027-Q1`) or a year (`2027`).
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

/// Practice reported, minutes, milestones reached and the best streak in the
/// period. Counts only: no skill, target or role reaches a review.
pub fn report(_cx: &Ctx, period: &str) -> Result<Value> {
    let (from, to) =
        range(period).ok_or_else(|| Error::invalid("period is not a month, quarter or year"))?;
    let in_period = |d: &str| d >= from.as_str() && d <= to.as_str();
    let log: Vec<_> = model::practised()?
        .into_iter()
        .filter(|l| in_period(&l.date))
        .collect();
    let minutes: u32 = log.iter().filter_map(|l| l.minutes).sum();
    let plans = model::plans()?;
    let milestones = plans
        .iter()
        .flat_map(|p| &p.milestones)
        .filter(|m| m.reached_on.as_deref().is_some_and(in_period))
        .count();
    let best = plans.iter().map(|p| p.best_streak).max().unwrap_or(0);
    let mut highlights = Vec::new();
    if milestones > 0 {
        highlights.push(format!("{milestones} milestones were reached"));
    }
    if !log.is_empty() {
        highlights.push(format!("Practice was marked {} times", log.len()));
    }
    let mut next_steps = Vec::new();
    if plans.iter().any(Plan::is_active) {
        next_steps.push("Keep one short practice going each week".to_owned());
    }
    Ok(json!({
        "period": period,
        "title": "Career and skills",
        "highlights": highlights,
        "numbers": [
            { "label": "Practice marked", "value": log.len().to_string() },
            { "label": "Minutes practised", "value": minutes.to_string() },
            { "label": "Milestones reached", "value": milestones.to_string() },
            { "label": "Best streak (weeks)", "value": best.to_string() },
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
