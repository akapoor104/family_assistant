//! The summary card and the review report.

use fa_plugin_sdk::prelude::*;

use crate::dates::Date;
use crate::model::{self, date_label};

/// The card other people see (Home, Family, Summary-level sharing). It uses
/// only the manifest's `safe_fields`: a status, how many needs are open and
/// when the next one is needed by. No item, person, price or mode: a gift is
/// a surprise, and a wish list is a child's own.
pub fn summary(cx: &Ctx) -> Result<Value> {
    let today = cx.today();
    let open: Vec<_> = model::needs()?
        .into_iter()
        .filter(|n| n.is_open())
        .collect();
    let next = open
        .iter()
        .filter_map(|n| n.needed_by.as_deref())
        .min()
        .map(str::to_owned);
    let (status, headline) = match (open.len(), next.as_deref()) {
        (0, _) => (Status::None, "Nothing to buy".to_owned()),
        (n, Some(d)) if d < today => (Status::Urgent, format!("{n} to buy, one is late")),
        (n, Some(d)) if days_to(d, today).is_some_and(|x| x <= 7) => {
            (Status::Attention, format!("{n} to buy, one is needed soon"))
        }
        (1, _) => (Status::Ok, "1 thing to buy".to_owned()),
        (n, _) => (Status::Ok, format!("{n} things to buy")),
    };
    let mut metrics = vec![("Open needs", open.len().to_string())];
    if let Some(d) = next {
        metrics.push(("Next needed by", date_label(&d)));
    }
    Ok(ui::summary(status, &headline, metrics))
}

fn days_to(date: &str, today: &str) -> Option<i64> {
    Some(Date::parse(today)?.days_until(Date::parse(date)?))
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

/// How many purchases were made in the period and how many needs are open.
/// Counts only: no item, person or amount reaches a review.
pub fn report(_cx: &Ctx, period: &str) -> Result<Value> {
    let (from, to) =
        range(period).ok_or_else(|| Error::invalid("period is not a month, quarter or year"))?;
    let bought = model::purchases()?
        .into_iter()
        .filter(|p| p.date >= from && p.date <= to)
        .count();
    let open = model::needs()?.iter().filter(|n| n.is_open()).count();
    let mut highlights = Vec::new();
    if bought > 0 {
        highlights.push(format!("{bought} purchases were made"));
    }
    Ok(json!({
        "period": period,
        "title": "Shopping",
        "highlights": highlights,
        "numbers": [
            { "label": "Purchases made", "value": bought.to_string() },
            { "label": "Needs still open", "value": open.to_string() },
        ],
        "next_steps": [],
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
