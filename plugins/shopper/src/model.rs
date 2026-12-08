//! What the plugin stores, and the helpers that read and write it.
//!
//! Collections, all for the member (`ctx.subject`) and all `personal`:
//!
//! | Collection | Id | Holds |
//! |---|---|---|
//! | `needs` | `n1`, ... | One need: a gift, a bargain watch or a wish |
//! | `options` | `o1`, ... | A shortlist item of a need |
//! | `prices` | `p1`, ... | A price the member saw, with the date and place |
//! | `bought` | `b1`, ... | One line per purchase, kept after the need is closed |
//! | `meta` | `counter` | The next number for ids |
//!
//! A gift need and everything under it is `private` (DECISIONS 524): a gift
//! is a surprise, so only the planner sees it, not the person it is for and
//! not another member with Full access. Bargains and wishes are not private.
//!
//! Tasks are found again by `source_ref`: `need:<id>` ("Choose a gift") and
//! `buy:<id>` ("Buy the gift"). Their titles are generic and carry no item,
//! no person and no price.

use fa_plugin_sdk::prelude::*;

pub const NEEDS: &str = "needs";
pub const OPTIONS: &str = "options";
pub const PRICES: &str = "prices";
pub const BOUGHT: &str = "bought";
const META: &str = "meta";

pub const TOPIC_PLANNED: &str = "purchase.planned";
pub const TOPIC_MADE: &str = "purchase.made";
pub const TOPIC_BIRTHDAY: &str = "event.birthday.upcoming";
pub const TOPIC_RESULT: &str = "decide.result";

/// Most records of each collection a query reads.
pub const QUERY_LIMIT: u32 = 1000;

/// What kind of need this is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Mode {
    Gift,
    Bargain,
    Wish,
}

impl Mode {
    pub fn parse(s: &str) -> Option<Self> {
        match s {
            "gift" => Some(Self::Gift),
            "bargain" => Some(Self::Bargain),
            "wish" => Some(Self::Wish),
            _ => None,
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Gift => "gift",
            Self::Bargain => "bargain",
            Self::Wish => "wish",
        }
    }
}

/// An asynchronous research request that has not answered yet.
#[derive(Debug, Clone, PartialEq)]
pub struct Pending {
    pub request: String,
    pub asked_on: String,
}

/// The last research answer, kept with its sources and the day it was found.
#[derive(Debug, Clone, PartialEq)]
pub struct Research {
    pub text: String,
    pub sources: Vec<Value>,
    pub found_on: String,
}

/// One need.
#[derive(Debug, Clone, PartialEq)]
pub struct Need {
    pub id: String,
    pub mode: Mode,
    /// Who it is for, as the member typed it. Shown only to the member; it
    /// is never sent anywhere (`outbound.rs`).
    pub label: String,
    /// The `person` of the birthday event (a member id or a `p_` reference).
    pub person: Option<String>,
    /// The event's plan reference.
    pub plan: Option<String>,
    /// The date of the birthday that created a gift need.
    pub occasion_date: Option<String>,
    pub age: Option<u32>,
    /// Interests as typed.
    pub interests: String,
    pub budget_max: Option<f64>,
    /// One of `outbound::CATEGORIES`.
    pub category: String,
    /// The thing to buy (bargain and wish).
    pub item: String,
    /// A note (a wish's reason).
    pub note: String,
    /// The price the member wants (bargain).
    pub target: Option<f64>,
    pub needed_by: Option<String>,
    /// `open`, `chosen`, `bought` or `closed`.
    pub status: String,
    /// Where it came from: `birthday`, `manual` or `intake`.
    pub source: String,
    pub created: String,
    pub pending: Option<Pending>,
    pub research: Option<Research>,
    /// `unavailable` or `failed` after a research request that got no answer.
    pub research_note: String,
    /// The last question sent out for research, kept so the member can see
    /// exactly what left the server (DECISIONS 523).
    pub question: String,
}

fn opt_str(v: &Value, key: &str) -> Option<String> {
    v.get(key)
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
}

fn opt_f64(v: &Value, key: &str) -> Option<f64> {
    v.get(key).and_then(Value::as_f64)
}

impl Need {
    pub fn from_record(r: &Record) -> Option<Self> {
        let b = &r.body;
        let pending = b.get("pending").filter(|p| p.is_object()).map(|p| Pending {
            request: opt_str(p, "request").unwrap_or_default(),
            asked_on: opt_str(p, "asked_on").unwrap_or_default(),
        });
        let research = b
            .get("research")
            .filter(|p| p.is_object())
            .map(|p| Research {
                text: opt_str(p, "text").unwrap_or_default(),
                sources: p
                    .get("sources")
                    .and_then(Value::as_array)
                    .cloned()
                    .unwrap_or_default(),
                found_on: opt_str(p, "found_on").unwrap_or_default(),
            });
        Some(Self {
            id: r.id.clone(),
            mode: Mode::parse(r.str("mode"))?,
            label: r.str("label").to_owned(),
            person: opt_str(b, "person"),
            plan: opt_str(b, "plan"),
            occasion_date: opt_str(b, "occasion_date"),
            age: b
                .get("age")
                .and_then(Value::as_u64)
                .and_then(|a| u32::try_from(a).ok()),
            interests: r.str("interests").to_owned(),
            budget_max: opt_f64(b, "budget_max"),
            category: opt_str(b, "category").unwrap_or_else(|| "other".to_owned()),
            item: r.str("item").to_owned(),
            note: r.str("note").to_owned(),
            target: opt_f64(b, "target"),
            needed_by: opt_str(b, "needed_by"),
            status: opt_str(b, "status").unwrap_or_else(|| "open".to_owned()),
            source: opt_str(b, "source").unwrap_or_else(|| "manual".to_owned()),
            created: r.str("created").to_owned(),
            pending,
            research,
            research_note: r.str("research_note").to_owned(),
            question: r.str("question").to_owned(),
        })
    }

    pub fn body(&self) -> Value {
        json!({
            "mode": self.mode.as_str(),
            "label": self.label,
            "person": self.person,
            "plan": self.plan,
            "occasion_date": self.occasion_date,
            "age": self.age,
            "interests": self.interests,
            "budget_max": self.budget_max,
            "category": self.category,
            "item": self.item,
            "note": self.note,
            "target": self.target,
            "needed_by": self.needed_by,
            "status": self.status,
            "source": self.source,
            "created": self.created,
            "pending": self.pending.as_ref().map(|p| json!({ "request": p.request, "asked_on": p.asked_on })),
            "research": self.research.as_ref().map(|r| json!({ "text": r.text, "sources": r.sources, "found_on": r.found_on })),
            "research_note": self.research_note,
            "question": self.question,
        })
    }

    /// A gift is private to the planner.
    pub fn is_private(&self) -> bool {
        self.mode == Mode::Gift
    }

    /// `Put` options for this need and everything under it.
    pub fn put_opts(&self) -> Put {
        let p = Put::personal();
        if self.is_private() { p.private() } else { p }
    }

    pub fn is_open(&self) -> bool {
        self.status == "open" || self.status == "chosen"
    }

    pub fn tag(&self) -> String {
        format!("need:{}", self.id)
    }

    /// A title for lists. A gift shows who it is for only when the member
    /// typed it.
    pub fn title(&self) -> String {
        match self.mode {
            Mode::Gift if self.label.is_empty() => "Gift".to_owned(),
            Mode::Gift => format!("Gift for {}", self.label),
            _ => self.item.clone(),
        }
    }
}

/// A shortlist item.
#[derive(Debug, Clone, PartialEq)]
pub struct ShortItem {
    pub id: String,
    pub need: String,
    pub title: String,
    pub reason: String,
    pub price: Option<f64>,
    pub place: String,
    pub found_on: Option<String>,
    pub category: String,
    pub chosen: bool,
    pub bought_on: Option<String>,
}

impl ShortItem {
    fn from_record(r: &Record) -> Self {
        let b = &r.body;
        Self {
            id: r.id.clone(),
            need: r.str("need").to_owned(),
            title: r.str("title").to_owned(),
            reason: r.str("reason").to_owned(),
            price: opt_f64(b, "price"),
            place: r.str("place").to_owned(),
            found_on: opt_str(b, "found_on"),
            category: opt_str(b, "category").unwrap_or_else(|| "other".to_owned()),
            chosen: b.get("chosen").and_then(Value::as_bool).unwrap_or(false),
            bought_on: opt_str(b, "bought_on"),
        }
    }

    pub fn body(&self) -> Value {
        json!({
            "need": self.need, "title": self.title, "reason": self.reason,
            "price": self.price, "place": self.place, "found_on": self.found_on,
            "category": self.category, "chosen": self.chosen, "bought_on": self.bought_on,
        })
    }
}

/// A price the member saw.
#[derive(Debug, Clone, PartialEq)]
pub struct Price {
    pub id: String,
    pub need: String,
    /// The day it was seen.
    pub date: String,
    pub price: f64,
    pub place: String,
}

impl Price {
    fn from_record(r: &Record) -> Option<Self> {
        Some(Self {
            id: r.id.clone(),
            need: r.str("need").to_owned(),
            date: r.str("date").to_owned(),
            price: opt_f64(&r.body, "price")?,
            place: r.str("place").to_owned(),
        })
    }
}

/// One purchase.
#[derive(Debug, Clone, PartialEq)]
pub struct Purchase {
    pub id: String,
    pub need: String,
    pub item: String,
    pub category: String,
    pub date: String,
    pub price: Option<f64>,
}

impl Purchase {
    fn from_record(r: &Record) -> Self {
        Self {
            id: r.id.clone(),
            need: r.str("need").to_owned(),
            item: r.str("item").to_owned(),
            category: opt_str(&r.body, "category").unwrap_or_else(|| "other".to_owned()),
            date: r.str("date").to_owned(),
            price: opt_f64(&r.body, "price"),
        }
    }
}

// ----- reading --------------------------------------------------------------

pub fn needs() -> Result<Vec<Need>> {
    let rows = store::query(NEEDS, &Filter::new().order_by("created").limit(QUERY_LIMIT))?;
    Ok(rows.iter().filter_map(Need::from_record).collect())
}

pub fn need(id: &str) -> Result<Option<Need>> {
    Ok(store::get(NEEDS, id)?.as_ref().and_then(Need::from_record))
}

pub fn options(need: &str) -> Result<Vec<ShortItem>> {
    let rows = store::query(OPTIONS, &Filter::new().eq("need", need).limit(QUERY_LIMIT))?;
    Ok(rows.iter().map(ShortItem::from_record).collect())
}

pub fn option(id: &str) -> Result<Option<ShortItem>> {
    Ok(store::get(OPTIONS, id)?
        .as_ref()
        .map(ShortItem::from_record))
}

/// Newest first.
pub fn prices(need: &str) -> Result<Vec<Price>> {
    let rows = store::query(
        PRICES,
        &Filter::new()
            .eq("need", need)
            .order_by_desc("date")
            .limit(QUERY_LIMIT),
    )?;
    Ok(rows.iter().filter_map(Price::from_record).collect())
}

/// Newest first.
pub fn purchases() -> Result<Vec<Purchase>> {
    let rows = store::query(
        BOUGHT,
        &Filter::new().order_by_desc("date").limit(QUERY_LIMIT),
    )?;
    Ok(rows.iter().map(Purchase::from_record).collect())
}

// ----- writing --------------------------------------------------------------

/// The next free id with this prefix. A plugin has no random source or
/// clock, so ids come from a counter record.
pub fn next_id(prefix: &str) -> Result<String> {
    let next = store::get(META, "counter")?
        .and_then(|r| r.body.get("next").and_then(Value::as_u64))
        .unwrap_or(1);
    store::put(
        META,
        "counter",
        &json!({ "next": next + 1 }),
        Put::personal(),
    )?;
    Ok(format!("{prefix}{next}"))
}

pub fn save_need(need: &Need) -> Result<()> {
    store::put(NEEDS, &need.id, &need.body(), need.put_opts())
}

pub fn save_option(need: &Need, item: &ShortItem) -> Result<()> {
    store::put(OPTIONS, &item.id, &item.body(), need.put_opts())
}

pub fn save_price(need: &Need, p: &Price) -> Result<()> {
    store::put(
        PRICES,
        &p.id,
        &json!({ "need": p.need, "date": p.date, "price": p.price, "place": p.place }),
        need.put_opts(),
    )
}

/// Deletes a need and everything under it, and its tasks.
pub fn remove_need(need: &Need) -> Result<()> {
    for o in options(&need.id)? {
        store::delete(OPTIONS, &o.id)?;
    }
    for p in prices(&need.id)? {
        store::delete(PRICES, &p.id)?;
    }
    finish_task(&format!("need:{}", need.id), true);
    finish_task(&format!("buy:{}", need.id), true);
    store::delete(NEEDS, &need.id)?;
    Ok(())
}

// ----- tasks ----------------------------------------------------------------

/// Creates or updates a task under a generic title.
pub fn sync_task(source_ref: &str, title: &str, due: Option<&str>, need_id: &str) {
    let mut task = json!({
        "source_ref": source_ref,
        "title": title,
        "data_class": "personal",
        "link": { "plugin": "shopper", "view": "need", "params": { "id": need_id } },
    });
    if let Some(due) = due {
        task["due"] = json!(due);
    }
    if let Err(e) = tasks::upsert(&task) {
        log::warn(&format!("could not save a task: {e}"));
    }
}

/// Completes (or with `remove` deletes) the task with this `source_ref`.
pub fn finish_task(source_ref: &str, remove: bool) {
    let found = tasks::list(&Filter::new().eq("source_ref", source_ref).limit(5));
    let Ok(found) = found else { return };
    for t in found {
        let Some(id) = t["id"].as_str() else { continue };
        let result = if remove {
            tasks::remove(id)
        } else if t["state"] == "done" {
            Ok(())
        } else {
            tasks::complete(id)
        };
        if let Err(e) = result {
            log::warn(&format!("could not update a task: {e}"));
        }
    }
}

// ----- shared formatting ----------------------------------------------------

/// A price as plain digits: `50`, `49.99`. The currency is the family's own.
pub fn money(x: f64) -> String {
    let cents = (x * 100.0).round();
    if (cents % 100.0).abs() < f64::EPSILON {
        format!("{:.0}", cents / 100.0)
    } else {
        format!("{:.2}", cents / 100.0)
    }
}

/// `3 March`, or the raw text when it is not a date.
pub fn date_label(date: &str) -> String {
    crate::dates::Date::parse(date).map_or_else(|| date.to_owned(), crate::dates::label)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn money_shows_whole_amounts_without_cents() {
        assert_eq!(money(50.0), "50");
        assert_eq!(money(49.99), "49.99");
        assert_eq!(money(12.5), "12.50");
    }

    #[test]
    fn modes_round_trip() {
        for m in [Mode::Gift, Mode::Bargain, Mode::Wish] {
            assert_eq!(Mode::parse(m.as_str()), Some(m));
        }
        assert_eq!(Mode::parse("x"), None);
    }
}
