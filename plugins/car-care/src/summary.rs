//! The summary card and the review report.

use fa_plugin_sdk::prelude::*;

use crate::model;

/// The card other people see (Home, Family, Summary-level sharing).
/// It uses only the manifest's `safe_fields`: a status, how many services
/// are overdue and the date of the next one. No vehicle or service names.
pub fn summary(cx: &Ctx) -> Result<Value> {
    let today = cx.today();
    let services = model::services()?;
    let overdue = services.iter().filter(|s| s.is_overdue(today)).count();
    // Services come back soonest first; the first with an estimate is next.
    let next = services
        .iter()
        .find_map(|s| s.next_due.as_deref())
        .map(model::due_label);

    let (status, headline) = match (services.len(), overdue) {
        (0, _) => (Status::None, "No vehicle services set up".to_owned()),
        (_, 0) => (Status::Ok, "Vehicle services are up to date".to_owned()),
        (_, 1) => (Status::Attention, "1 vehicle service is overdue".to_owned()),
        (_, n) if n < 4 => (
            Status::Attention,
            format!("{n} vehicle services are overdue"),
        ),
        (_, n) => (Status::Urgent, format!("{n} vehicle services are overdue")),
    };
    let mut metrics = vec![("Overdue", overdue.to_string())];
    if let Some(next) = next {
        metrics.push(("Next due", next));
    }
    Ok(ui::summary(status, &headline, metrics))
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

/// What was done in the period, and what needs doing now.
pub fn report(cx: &Ctx, period: &str) -> Result<Value> {
    let (from, to) =
        range(period).ok_or_else(|| Error::invalid("period is not a month, quarter or year"))?;
    let today = cx.today();
    let done = model::history(None, model::QUERY_LIMIT)?
        .into_iter()
        .filter(|e| e.done_on >= from && e.done_on <= to)
        .count();
    let overdue: Vec<_> = model::services()?
        .into_iter()
        .filter(|s| s.is_overdue(today))
        .collect();

    let mut highlights = Vec::new();
    if done > 0 {
        highlights.push(format!("{done} vehicle services were done"));
    }
    let next_steps: Vec<String> = overdue
        .iter()
        .take(5)
        .map(|s| format!("Do: {}", s.title))
        .collect();
    Ok(json!({
        "period": period,
        "title": "Car care",
        "highlights": highlights,
        "numbers": [
            { "label": "Services done", "value": done.to_string() },
            { "label": "Services overdue now", "value": overdue.len().to_string() },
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
        assert_eq!(range("2027-Q5"), None);
        assert_eq!(range("soon"), None);
    }
}
