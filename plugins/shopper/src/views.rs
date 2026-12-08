//! Screens: `render` builds a JSON tree from records; the shared renderer
//! draws it in the viewer's mode.
//!
//! Mode rules used here (DECISIONS 525):
//! - A child sees a wish list and nothing else: what they wish for, a note,
//!   and "Got it" or "Remove". No prices, no research, no gifts.
//! - Kid mode hides gifts, prices and research on an adult's screen too
//!   (`hide_in`), and money fields are dropped by the renderer there.
//! - Gifts are a surprise, so everything about a gift is hidden in Hub mode,
//!   where a shared screen may be in view.
//! - Senior mode keeps every list and button, with plainer wording where it
//!   helps (`simple_text`); the forms stay because adding a need is the job.
//! - Hub mode is read-only; the renderer draws no buttons or forms there.

use fa_plugin_sdk::prelude::*;

use crate::dates::Date;
use crate::model::{self, Mode, Need, ShortItem, money};
use crate::outbound;
use crate::research;

/// `.with_payload(...)` on a form, for the fixed part of what it submits.
trait WithPayload {
    fn with_payload(self, payload: Value) -> Value;
}

impl WithPayload for Value {
    fn with_payload(self, payload: Value) -> Value {
        ui::with(self, json!({ "payload": payload }))
    }
}

/// A gift needed within this many days is "coming up".
const SOON_DAYS: i64 = 7;
/// Gifts show nothing on a shared screen.
const GIFT_HIDDEN: [&str; 2] = ["kid", "hub"];
/// Prices and research are not for Kid mode.
const KID: [&str; 1] = ["kid"];

pub fn render(cx: &Ctx, view: &str, params: &Value) -> Result<Value> {
    match view {
        "home" if cx.role == "child" => wish_home(),
        "home" => home(cx),
        "need" => need_view(cx, params),
        "bought" => bought_view(cx),
        _ => Err(Error::invalid("unknown view")),
    }
}

fn category_field(value: &str) -> Value {
    let options: Vec<Value> = outbound::CATEGORIES
        .iter()
        .map(|c| json!({ "value": c, "label": c }))
        .collect();
    ui::with(
        ui::field("category", "Kind of thing", "select"),
        json!({ "options": options, "value": value }),
    )
}

fn days_until(date: &str, today: &str) -> Option<i64> {
    Some(Date::parse(today)?.days_until(Date::parse(date)?))
}

fn need_status(need: &Need, today: &str) -> Status {
    if !need.is_open() {
        return Status::None;
    }
    match need.needed_by.as_deref().and_then(|d| days_until(d, today)) {
        Some(d) if d < 0 => Status::Urgent,
        Some(d) if d <= SOON_DAYS => Status::Attention,
        _ => Status::None,
    }
}

fn state_words(need: &Need) -> &'static str {
    match need.status.as_str() {
        "chosen" => "Chosen, not bought yet",
        "bought" => "Bought",
        "closed" => "Closed",
        _ => "Looking",
    }
}

fn best_price(need: &Need) -> Result<Option<model::Price>> {
    // Newest first, so the cheapest wins ties by being the latest.
    Ok(model::prices(&need.id)?
        .into_iter()
        .min_by(|a, b| a.price.total_cmp(&b.price)))
}

/// "Found on 3 March at the corner shop".
fn found_text(date: &str, place: &str) -> String {
    let mut s = format!("Found on {}", model::date_label(date));
    if !place.is_empty() {
        s.push_str(&format!(" at {place}"));
    }
    s
}

fn row(need: &Need, today: &str) -> Result<Value> {
    let mut subtitle = String::new();
    match need.mode {
        Mode::Gift => {
            if let Some(d) = &need.needed_by {
                subtitle = format!("Needed by {}", model::date_label(d));
            }
            if let Some(a) = need.age {
                subtitle = format!("For a {a}-year-old · {subtitle}");
            }
        }
        Mode::Bargain => {
            if let Some(t) = need.target {
                subtitle = format!("Target {}", money(t));
            }
            if let Some(p) = best_price(need)? {
                subtitle = format!(
                    "{subtitle} · Best seen {}. {}",
                    money(p.price),
                    found_text(&p.date, &p.place)
                );
            }
        }
        Mode::Wish => subtitle.clone_from(&need.note),
    }
    Ok(ui::with(
        ui::item(&need.id, &need.title()),
        json!({
            "subtitle": subtitle.trim_matches([' ', '·']),
            "note": state_words(need),
            "status": need_status(need, today).as_str(),
            "view": "need",
            "params": { "id": need.id },
        }),
    ))
}

fn home(cx: &Ctx) -> Result<Value> {
    let today = cx.today();
    let all = model::needs()?;
    let open: Vec<&Need> = all.iter().filter(|n| n.is_open()).collect();
    let rows_for = |mode: Mode| -> Result<Vec<Value>> {
        let mut needs: Vec<&&Need> = open.iter().filter(|n| n.mode == mode).collect();
        // Soonest first; the ones with no date last.
        needs.sort_by_key(|n| (n.needed_by.is_none(), n.needed_by.clone()));
        needs.iter().map(|n| row(n, today)).collect()
    };
    let gifts = rows_for(Mode::Gift)?;
    let bargains = rows_for(Mode::Bargain)?;
    let wishes = rows_for(Mode::Wish)?;

    let mut children = Vec::new();
    if open.is_empty() {
        children.push(ui::empty("Nothing to buy yet", None));
    } else {
        children.push(ui::with(
            ui::stat("Open", open.len()),
            json!({ "hide_in": ["hub"] }),
        ));
    }
    if !gifts.is_empty() {
        children.push(ui::with(
            ui::section("Gifts", vec![ui::list(gifts, "No gifts to find")]),
            json!({ "hide_in": GIFT_HIDDEN }),
        ));
    }
    if !bargains.is_empty() {
        children.push(ui::with(
            ui::section(
                "Watching prices",
                vec![ui::list(bargains, "Nothing watched")],
            ),
            json!({ "hide_in": KID }),
        ));
    }
    if !wishes.is_empty() {
        children.push(ui::section(
            "Wish list",
            vec![ui::list(wishes, "No wishes")],
        ));
    }
    children.push(ui::with(
        ui::callout(
            "disclaimer",
            "A price here is what was seen on a date. It can change and is not guaranteed.",
        ),
        json!({ "hide_in": KID }),
    ));

    // Setup forms. Kid mode never adds gifts or price watches.
    children.push(ui::with(
        ui::card(
            Some("Find a gift"),
            Status::None,
            vec![ui::form(
                "add_need",
                "Add",
                vec![
                    ui::with(ui::field("label", "Who is it for? (only you see this)", "text"), json!({ "help": "This is never sent anywhere." })),
                    ui::field("age", "Age", "number"),
                    ui::with(
                        ui::field("interests", "Interests, separated by commas", "text"),
                        json!({ "help": "Write them in lowercase words, like robotics, board games. Words that start with a capital letter are treated as names and left out of any search." }),
                    ),
                    ui::field("budget", "Budget", "money"),
                    category_field("other"),
                    ui::field("needed_by", "Needed by", "date"),
                ],
            )
            .with_payload(json!({ "mode": "gift" }))],
        ),
        json!({ "hide_in": GIFT_HIDDEN }),
    ));
    children.push(ui::with(
        ui::card(
            Some("Watch a price"),
            Status::None,
            vec![ui::form(
                "add_need",
                "Start watching",
                vec![
                    ui::with(ui::field("item", "What is it?", "text"), json!({ "required": true, "help": "Plain lowercase words, like stand mixer, are what a search can use." })),
                    ui::field("target", "Price you want", "money"),
                    category_field("other"),
                ],
            )
            .with_payload(json!({ "mode": "bargain" }))],
        ),
        json!({ "hide_in": KID }),
    ));
    children.push(ui::card(
        Some("Add to my wish list"),
        Status::None,
        vec![
            ui::form(
                "add_need",
                "Add",
                vec![
                    ui::with(
                        ui::field("item", "What do you wish for?", "text"),
                        json!({ "required": true }),
                    ),
                    ui::field("note", "Why?", "text"),
                ],
            )
            .with_payload(json!({ "mode": "wish" })),
        ],
    ));
    children.push(ui::view_button("What was bought", "bought", json!({})));
    Ok(ui::page("Shopping", children))
}

fn wish_home() -> Result<Value> {
    let wishes: Vec<Need> = model::needs()?
        .into_iter()
        .filter(|n| n.mode == Mode::Wish && n.is_open())
        .collect();
    let rows: Vec<Value> = wishes
        .iter()
        .map(|n| {
            ui::with(
                ui::item(&n.id, &n.item),
                json!({
                    "subtitle": n.note,
                    "actions": [
                        ui::action_button("Got it", "close_need", json!({ "id": n.id })),
                        ui::with(
                            ui::action_button("Remove", "remove_need", json!({ "id": n.id })),
                            json!({ "style": "danger", "confirm": "Take this off your list?" }),
                        ),
                    ],
                }),
            )
        })
        .collect();
    let mut children = Vec::new();
    if rows.is_empty() {
        children.push(ui::empty("Your wish list is empty", None));
    } else {
        children.push(ui::list(rows, "Nothing yet"));
    }
    children.push(ui::card(
        Some("Add a wish"),
        Status::None,
        vec![ui::form(
            "add_need",
            "Add",
            vec![
                ui::with(
                    ui::field("item", "What do you wish for?", "text"),
                    json!({ "required": true }),
                ),
                ui::field("note", "Why?", "text"),
            ],
        )],
    ));
    children.push(ui::callout(
        "tip",
        "The grown-ups you share this list with can see it.",
    ));
    Ok(ui::with(
        ui::page("My wish list", children),
        json!({ "simple_text": "My wishes" }),
    ))
}

// ----- one need -------------------------------------------------------------

fn need_view(cx: &Ctx, params: &Value) -> Result<Value> {
    let id = params.get("id").and_then(Value::as_str).unwrap_or("");
    let found = if id.is_empty() {
        None
    } else {
        model::need(id)?
    };
    let Some(need) = found else {
        return Ok(ui::page(
            "Shopping",
            vec![ui::empty(
                "That is gone",
                Some(ui::view_button("Back", "home", json!({}))),
            )],
        ));
    };
    if cx.role == "child" && need.mode != Mode::Wish {
        return Err(Error::Denied("a wish list is all a child sees here".into()));
    }
    let children = match need.mode {
        Mode::Gift => gift_children(cx, &need)?,
        Mode::Bargain => bargain_children(cx, &need)?,
        Mode::Wish => wish_children(&need),
    };
    let hidden = if need.mode == Mode::Gift {
        GIFT_HIDDEN.to_vec()
    } else {
        vec![]
    };
    let mut page = ui::page(&need.title(), children);
    if !hidden.is_empty() {
        page = ui::with(page, json!({ "hide_in": hidden }));
    }
    Ok(page)
}

fn wish_children(need: &Need) -> Vec<Value> {
    let mut c = vec![ui::stat("Wish", need.item.clone())];
    if !need.note.is_empty() {
        c.push(ui::callout("info", &need.note));
    }
    if need.is_open() {
        c.push(ui::action_button(
            "Got it",
            "close_need",
            json!({ "id": need.id }),
        ));
        c.push(
            ui::form(
                "update_need",
                "Save",
                vec![
                    ui::with(
                        ui::field("item", "What", "text"),
                        json!({ "value": need.item }),
                    ),
                    ui::with(
                        ui::field("note", "Why", "text"),
                        json!({ "value": need.note }),
                    ),
                ],
            )
            .with_payload(json!({ "id": need.id })),
        );
    }
    c.push(ui::with(
        ui::action_button("Remove", "remove_need", json!({ "id": need.id })),
        json!({ "style": "danger", "confirm": "Remove this wish?" }),
    ));
    c
}

/// The research block of a gift or a bargain: pending, the answer with its
/// sources, a note when nothing could be found, and the button.
fn research_children(need: &Need) -> Vec<Value> {
    let mut c = Vec::new();
    if need.pending.is_some() {
        let request = need
            .pending
            .as_ref()
            .map(|p| p.request.clone())
            .unwrap_or_default();
        c.push(ui::with(
            ui::pending("Looking for ideas. This can take a few minutes."),
            json!({ "request": request }),
        ));
        return c;
    }
    if let Some(r) = &need.research {
        if !r.text.is_empty() {
            c.push(ui::callout("info", &r.text));
        }
        if !r.sources.is_empty() {
            c.push(
                json!({ "type": "sources", "title": "Where this came from", "items": r.sources }),
            );
        }
        c.push(ui::callout(
            "tip",
            &format!(
                "Found on {}. Prices and stock change, so check before you buy.",
                model::date_label(&r.found_on)
            ),
        ));
    }
    if !need.research_note.is_empty() {
        c.push(ui::callout(
            "info",
            "Research is not available right now. You can add ideas by hand.",
        ));
    }
    match research::question(need) {
        Some(q) => {
            let label = if need.research.is_some() {
                "Look again"
            } else {
                "Look for ideas"
            };
            c.push(ui::action_button(
                label,
                "request_research",
                json!({ "need": need.id }),
            ));
            c.push(ui::callout(
                "tip",
                &format!(
                    "This is everything that gets sent: \"{q}\" No names and no exact budget."
                ),
            ));
        }
        None => c.push(ui::callout(
            "info",
            "Add an age, interests (in lowercase words) or a kind of thing to look for ideas.",
        )),
    }
    vec![ui::with(
        ui::section("Ideas from the web", c),
        json!({ "hide_in": KID }),
    )]
}

fn option_row(need: &Need, o: &ShortItem) -> Value {
    let mut note = String::new();
    if let Some(p) = o.price {
        note = format!(
            "{}. {}",
            money(p),
            found_text(o.found_on.as_deref().unwrap_or(""), &o.place)
        );
    } else if !o.place.is_empty() {
        note = format!("At {}", o.place);
    }
    let mut actions = Vec::new();
    if need.is_open() && !o.chosen {
        actions.push(ui::action_button(
            "Choose",
            "choose_option",
            json!({ "id": o.id }),
        ));
    }
    if o.bought_on.is_none() && need.is_open() {
        actions.push(ui::with(
            ui::action_button("Remove", "remove_option", json!({ "id": o.id })),
            json!({ "confirm": "Remove this idea?" }),
        ));
    }
    ui::with(
        ui::item(&o.id, &o.title),
        json!({
            "subtitle": o.reason,
            "note": if o.bought_on.is_some() { "Bought".to_owned() } else if o.chosen { format!("Chosen. {note}") } else { note },
            "status": if o.chosen { "ok" } else { "none" },
            "actions": actions,
        }),
    )
}

fn gift_children(cx: &Ctx, need: &Need) -> Result<Vec<Value>> {
    let mut c = Vec::new();
    let who = if need.label.is_empty() {
        "Not set".to_owned()
    } else {
        need.label.clone()
    };
    c.push(ui::stat("For", who));
    if let Some(a) = need.age {
        c.push(ui::stat("Age", a));
    }
    if !need.interests.is_empty() {
        c.push(ui::stat("Interests", need.interests.clone()));
    }
    if let Some(b) = need.budget_max {
        c.push(ui::stat("Budget", money(b)));
    }
    if let Some(d) = &need.needed_by {
        c.push(ui::stat("Needed by", model::date_label(d)));
    }
    c.push(ui::stat("Where it stands", state_words(need)));
    c.push(ui::callout("tip", "Only you can see this gift."));

    if need.is_open() {
        c.extend(research_children(need));
    }
    let options = model::options(&need.id)?;
    c.push(ui::section(
        "Shortlist",
        vec![ui::list(
            options.iter().map(|o| option_row(need, o)).collect(),
            "No ideas yet. Add one below.",
        )],
    ));
    if need.is_open() {
        c.push(ui::card(
            Some("Add an idea"),
            Status::None,
            vec![
                ui::form(
                    "add_option",
                    "Add",
                    vec![
                        ui::with(
                            ui::field("title", "What", "text"),
                            json!({ "required": true }),
                        ),
                        ui::field("reason", "Why it fits", "text"),
                        ui::field("price", "Price you saw", "money"),
                        ui::field("place", "Where you saw it", "text"),
                        ui::field("found_on", "Day you saw it", "date"),
                    ],
                )
                .with_payload(json!({ "need": need.id })),
            ],
        ));
        c.push(ui::card(
            Some("About the gift"),
            Status::None,
            vec![ui::form(
                "update_need",
                "Save",
                vec![
                    ui::with(ui::field("label", "Who is it for? (only you see this)", "text"), json!({ "value": need.label, "help": "This is never sent anywhere." })),
                    ui::with(ui::field("age", "Age", "number"), json!({ "value": need.age })),
                    ui::with(ui::field("interests", "Interests, separated by commas", "text"), json!({ "value": need.interests, "help": "Lowercase words, like robotics, board games. Capitalised words are treated as names and never sent." })),
                    ui::with(ui::field("budget", "Budget", "money"), json!({ "value": need.budget_max })),
                    category_field(&need.category),
                    ui::with(ui::field("needed_by", "Needed by", "date"), json!({ "value": need.needed_by })),
                ],
            )
            .with_payload(json!({ "id": need.id }))],
        ));
    }
    if need.status == "chosen" {
        c.push(ui::card(
            Some("Bought it?"),
            Status::None,
            vec![
                ui::form(
                    "mark_bought",
                    "Mark as bought",
                    vec![ui::field("price", "What it cost", "money")],
                )
                .with_payload(json!({ "need": need.id })),
            ],
        ));
    }
    c.extend(closing_buttons(cx, need));
    Ok(c)
}

fn closing_buttons(_cx: &Ctx, need: &Need) -> Vec<Value> {
    let mut c = Vec::new();
    if need.is_open() {
        c.push(ui::with(
            ui::action_button(
                "Close without buying",
                "close_need",
                json!({ "id": need.id }),
            ),
            json!({ "confirm": "Close this?" }),
        ));
    }
    c.push(ui::with(
        ui::action_button("Remove", "remove_need", json!({ "id": need.id })),
        json!({ "style": "danger", "confirm": "Remove this and everything under it?" }),
    ));
    c
}

fn bargain_children(cx: &Ctx, need: &Need) -> Result<Vec<Value>> {
    let mut c = Vec::new();
    c.push(ui::stat("Item", need.item.clone()));
    if let Some(t) = need.target {
        c.push(ui::stat("Price you want", money(t)));
    }
    let prices = model::prices(&need.id)?;
    if let Some(best) = best_price(need)? {
        let reached = need.target.is_some_and(|t| best.price <= t);
        c.push(ui::with(
            ui::stat("Lowest seen", money(best.price)),
            json!({
                "note": found_text(&best.date, &best.place),
                "status": if reached { "ok" } else { "none" },
            }),
        ));
        if reached {
            c.push(ui::callout(
                "info",
                "That is at or below your price. It was seen on a date and may have changed, so check before you buy.",
            ));
        }
    }
    c.push(ui::callout(
        "disclaimer",
        "A price here is what was seen on a date. It can change and is not guaranteed.",
    ));
    let rows: Vec<Value> = prices
        .iter()
        .map(|p| {
            ui::with(
                ui::item(&p.id, &money(p.price)),
                json!({ "subtitle": found_text(&p.date, &p.place) }),
            )
        })
        .collect();
    c.push(ui::section(
        "Prices seen",
        vec![ui::list(rows, "No prices yet. Add one below.")],
    ));
    if need.is_open() {
        c.push(ui::card(
            Some("Add a price you saw"),
            Status::None,
            vec![
                ui::form(
                    "add_price",
                    "Save price",
                    vec![
                        ui::with(
                            ui::field("price", "Price", "money"),
                            json!({ "required": true }),
                        ),
                        ui::field("place", "Where", "text"),
                        ui::field("date", "Day you saw it", "date"),
                    ],
                )
                .with_payload(json!({ "need": need.id })),
            ],
        ));
        c.extend(research_children(need));
        if need.status == "open" {
            c.push(ui::action_button(
                "I plan to buy it",
                "plan_buy",
                json!({ "need": need.id }),
            ));
        }
        c.push(ui::card(
            Some("Bought it?"),
            Status::None,
            vec![
                ui::form(
                    "mark_bought",
                    "Mark as bought",
                    vec![ui::field("price", "What it cost", "money")],
                )
                .with_payload(json!({ "need": need.id })),
            ],
        ));
        c.push(ui::card(
            Some("About this watch"),
            Status::None,
            vec![
                ui::form(
                    "update_need",
                    "Save",
                    vec![
                        ui::with(
                            ui::field("item", "What is it?", "text"),
                            json!({ "value": need.item }),
                        ),
                        ui::with(
                            ui::field("target", "Price you want", "money"),
                            json!({ "value": need.target }),
                        ),
                        category_field(&need.category),
                        ui::with(
                            ui::field("needed_by", "Needed by", "date"),
                            json!({ "value": need.needed_by }),
                        ),
                    ],
                )
                .with_payload(json!({ "id": need.id })),
            ],
        ));
    }
    c.extend(closing_buttons(cx, need));
    Ok(c)
}

fn bought_view(cx: &Ctx) -> Result<Value> {
    let _ = cx;
    let rows: Vec<Value> = model::purchases()?
        .iter()
        .map(|p| {
            let mut note = p.category.clone();
            if let Some(price) = p.price {
                note = format!("{} · {}", money(price), p.category);
            }
            ui::with(
                ui::item(&p.id, &p.item),
                json!({ "subtitle": format!("Bought {}", model::date_label(&p.date)), "note": note }),
            )
        })
        .collect();
    // Gift purchases name a surprise, so a shared screen shows none of it.
    Ok(ui::with(
        ui::page(
            "What was bought",
            vec![ui::list(rows, "Nothing bought yet")],
        ),
        json!({ "hide_in": GIFT_HIDDEN }),
    ))
}
