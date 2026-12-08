//! `render`: the screens.
//!
//! Views: `home`, `choose` (pick a habit), `habit` (one habit), `settings`,
//! and the five health summary file views, which the SDK module draws.
//!
//! Kid and Senior (DESIGN_SPEC section 3): a child's profile gets only
//! kid-suitable habits, friendly words and no charts or numbers beyond the
//! day count; Senior mode gets large simple choices, no charts, no forms for
//! changing numbers and no more than two ideas. Differences are made with
//! `simple_text` and `hide_in`, never a second set of screens.

use fa_plugin_sdk::prelude::*;
use fa_plugin_sdk::summary_files::health::Health;

use crate::coach::{self, Situation, Suggestion};
use crate::dates::{short_label, text_of};
use crate::model::{self, Habit, Kind, MAX_HABITS, Schedule, Settings, number, today_number};
use crate::stats::{self, Stats};
use crate::who::Who;

/// The notice on every screen: this is not medical advice (DESIGN_SPEC).
const DISCLAIMER: &str = "This is general information to help you build habits. It is not medical advice. Talk to a doctor or nurse about your health.";
const DISCLAIMER_KID: &str =
    "These are fun habits. Ask a grown-up if you have questions about your body.";

pub fn render(cx: &Ctx, view: &str, params: &Value) -> Result<Value> {
    if let Some(screen) = crate::sf().render(cx, view, params)? {
        return Ok(screen);
    }
    match view {
        "home" => home(cx),
        "choose" => choose(cx),
        "habit" => habit(cx, params),
        "settings" => settings(cx),
        _ => Err(Error::invalid("unknown view")),
    }
}

/// The disclaimer, in the child's words in Kid mode.
fn disclaimer() -> Value {
    ui::with(
        ui::callout("disclaimer", DISCLAIMER),
        json!({ "simple_text": DISCLAIMER_KID }),
    )
}

/// What every screen needs to know about the member.
struct Loaded {
    settings: Settings,
    health: Option<Health>,
    who: Who,
}

fn load(cx: &Ctx) -> Result<Loaded> {
    let settings = model::settings()?;
    let health = crate::sf().latest_health()?.map(|s| s.file.data);
    let who = Who::new(cx, &settings, health.as_ref());
    Ok(Loaded {
        settings,
        health,
        who,
    })
}

/// The situation and the text for one habit today.
pub fn situation(h: &Habit, s: &Stats, any_met: bool) -> Situation {
    if s.done_today {
        let streak = s.streak;
        if streak > 0 && stats::milestone_reached(h.schedule, streak) == streak {
            Situation::Milestone { streak }
        } else {
            Situation::Done { streak }
        }
    } else if s.streak > 0 {
        Situation::Open { streak: s.streak }
    } else if any_met {
        Situation::Restart
    } else {
        Situation::Fresh
    }
}

fn habit_card(cx: &Ctx, l: &Loaded, h: &Habit, all: &[model::Checkin], today: i64) -> Value {
    let mine: Vec<model::Checkin> = all.iter().filter(|c| c.habit == h.id).cloned().collect();
    let met = stats::met_days(h, &mine);
    let s = stats::compute(h, &met, today);
    let unit = stats::streak_unit(h, s.streak);
    let rule = coach::message(situation(h, &s, !met.is_empty()), l.who.voice, unit);
    // Wording the local model wrote today replaces the built-in text.
    let text = match &h.wording {
        Some(w) if w.day == cx.today() => w.text.clone(),
        _ => rule,
    };
    let mut kids = vec![
        ui::with(
            ui::stat(
                if l.who.kid {
                    "Days in a row"
                } else {
                    "In a row"
                },
                format!("{} {unit}", s.streak),
            ),
            json!({ "simple_text": format!("{} {unit} in a row", s.streak) }),
        ),
        ui::progress(
            if l.who.kid {
                "Stars this week"
            } else {
                "This week"
            },
            f64::from(s.week_done.min(s.week_goal)),
            f64::from(s.week_goal),
        ),
        ui::callout("tip", &text),
    ];
    if let Some(p) = pending_text(cx, h) {
        kids.push(p);
    }
    if s.done_today {
        kids.push(ui::callout("info", "Done today"));
        kids.push(ui::with(
            ui::action_button("Undo", "undo_checkin", json!({ "habit": h.id })),
            json!({ "style": "secondary" }),
        ));
    } else {
        kids.push(ui::with(
            ui::action_button("Done today", "checkin", json!({ "habit": h.id })),
            json!({ "style": "primary", "simple_text": "I did it!" }),
        ));
    }
    kids.push(ui::with(
        ui::view_button("Details", "habit", json!({ "id": h.id })),
        json!({ "hide_in": ["senior"] }),
    ));
    let status = if s.done_today {
        Status::Ok
    } else {
        Status::None
    };
    ui::card(Some(&h.title()), status, kids)
}

/// A small "working on it" line while friendlier wording is on its way. The
/// built-in text stays on screen meanwhile.
fn pending_text(cx: &Ctx, h: &Habit) -> Option<Value> {
    let p = h.pending.as_ref().filter(|p| p.day == cx.today())?;
    Some(ui::with(
        ui::pending("Finding a friendlier way to say it"),
        json!({ "request": p.request }),
    ))
}

fn suggestion_item(s: &Suggestion, kid: bool) -> Value {
    let k = s.kind;
    ui::with(
        ui::item(&format!("idea_{}", k.as_str()), k.label()),
        json!({
            "subtitle": s.reason,
            "actions": [ui::with(
                ui::action_button("Add", "add_habit", json!({ "kind": k.as_str(), "source": "suggestion" })),
                json!({ "simple_text": if kid { "Yes!" } else { "Add" } }),
            )],
        }),
    )
}

/// Ideas from the health file (or the child's fixed few) for kinds the
/// member does not keep yet.
fn ideas(l: &Loaded, have: &[Habit]) -> Vec<Suggestion> {
    let all = if l.who.kid {
        coach::kid_suggestions()
    } else {
        l.health.as_ref().map(coach::suggest).unwrap_or_default()
    };
    let mut out: Vec<Suggestion> = all
        .into_iter()
        .filter(|s| !have.iter().any(|h| h.kind == s.kind))
        .collect();
    if l.who.senior {
        out.truncate(2);
    }
    out
}

fn home(cx: &Ctx) -> Result<Value> {
    let l = load(cx)?;
    let habits = model::habits()?;
    let checkins = model::all_checkins()?;
    let today = today_number(cx);
    let mut children = Vec::new();

    if habits.is_empty() {
        children.push(ui::with(
            ui::empty(
                "No habits yet",
                Some(ui::view_button("Pick a habit", "choose", json!({}))),
            ),
            json!({ "simple_text": "Pick something fun to start" }),
        ));
    }
    for h in &habits {
        children.push(habit_card(cx, &l, h, &checkins, today));
    }
    if !habits.is_empty() && habits.len() < MAX_HABITS {
        children.push(ui::with(
            ui::view_button("Add a habit", "choose", json!({})),
            json!({ "simple_text": "Add another" }),
        ));
    }

    let ideas = ideas(&l, &habits);
    if !ideas.is_empty() {
        children.push(ui::section(
            if l.health.is_some() && !l.who.kid {
                "Ideas from your answers"
            } else {
                "Ideas"
            },
            vec![ui::list(
                ideas
                    .iter()
                    .map(|s| suggestion_item(s, l.who.kid))
                    .collect(),
                "",
            )],
        ));
    }

    // The health file: a guardian fills it in for a child, so Kid mode does
    // not show it.
    let file = if l.health.is_none() {
        ui::with(
            ui::card(
                Some("Tell the coach about you"),
                Status::None,
                vec![
                    ui::callout(
                        "info",
                        "A few questions help the coach suggest habits that suit you. Answers stay on this server and you can skip any of them.",
                    ),
                    ui::with(
                        ui::view_button("Answer a few questions", "health_interview", json!({})),
                        json!({ "simple_text": "Answer questions" }),
                    ),
                ],
            ),
            json!({ "hide_in": ["kid"] }),
        )
    } else {
        ui::with(
            ui::view_button("Your health answers", "health_versions", json!({})),
            json!({ "hide_in": ["kid", "senior"] }),
        )
    };
    children.push(file);
    children.push(ui::with(
        ui::view_button("Settings", "settings", json!({})),
        json!({ "hide_in": ["kid", "senior"] }),
    ));
    children.push(disclaimer());
    let title = if l.who.kid {
        "My healthy habits"
    } else {
        "Health habits"
    };
    Ok(ui::page(title, children))
}

fn describe(kind: Kind, kid: bool) -> String {
    let t = kind.default_target(kid);
    let (schedule, per_week) = kind.default_schedule();
    match (kind, schedule) {
        (Kind::Custom, _) => "Something of your own, like stretching or reading before bed.".into(),
        (Kind::Bedtime, _) => "Tick it off each night you go to bed on time.".into(),
        (_, Schedule::Weekly) => {
            format!("{} {} on {per_week} days a week.", number(t), kind.unit())
        }
        _ => format!("{} {} a day.", number(t), kind.unit()),
    }
}

fn amount_fields(kind: Kind, kid: bool) -> Vec<Value> {
    let (schedule, per_week) = kind.default_schedule();
    vec![
        ui::with(
            ui::field("target", &format!("Amount ({})", kind.unit()), "number"),
            json!({ "value": kind.default_target(kid), "min": 0.5, "max": 1000, "step": 0.5 }),
        ),
        ui::with(
            ui::field("schedule", "How often", "select"),
            json!({
                "value": schedule.as_str(),
                "options": [
                    { "value": "daily", "label": "Every day" },
                    { "value": "weekly", "label": "Some days each week" },
                ],
            }),
        ),
        ui::with(
            ui::field("per_week", "Days a week (when not every day)", "number"),
            json!({ "value": per_week, "min": 1, "max": 7, "step": 1 }),
        ),
    ]
}

fn choose(cx: &Ctx) -> Result<Value> {
    let l = load(cx)?;
    let habits = model::habits()?;
    let ideas = ideas(&l, &habits);
    let mut children = Vec::new();
    if habits.len() >= MAX_HABITS {
        children.push(ui::callout(
            "info",
            "That is plenty of habits. Remove one before adding another.",
        ));
    } else {
        for kind in Kind::ALL {
            let ok = if l.who.kid {
                kind.kid_ok()
            } else {
                kind.adult_ok()
            };
            if !ok || (kind != Kind::Custom && habits.iter().any(|h| h.kind == kind)) {
                continue;
            }
            let mut kids = Vec::new();
            if let Some(i) = ideas.iter().find(|s| s.kind == kind) {
                kids.push(ui::callout("tip", i.reason));
            }
            if kind == Kind::Custom {
                // Free text: an adult's own habit, never a child's, and not
                // in Senior mode, which keeps the choices few and simple.
                let mut fields = vec![ui::with(
                    ui::field("name", "What is it?", "text"),
                    json!({ "required": true, "max_length": 40, "placeholder": "For example: stretch after lunch" }),
                )];
                fields.extend(amount_fields(kind, false));
                kids.push(ui::with(
                    ui::form("add_habit", "Add", fields),
                    json!({ "title": "My own habit", "payload": { "kind": "custom" }, "hide_in": ["senior", "kid"] }),
                ));
                children.push(ui::with(
                    ui::card(Some(kind.label()), Status::None, kids),
                    json!({ "hide_in": ["senior", "kid"] }),
                ));
                continue;
            }
            kids.push(ui::callout("info", &describe(kind, l.who.kid)));
            kids.push(ui::with(
                ui::action_button(
                    "Add with these numbers",
                    "add_habit",
                    json!({ "kind": kind.as_str() }),
                ),
                json!({ "style": "primary", "simple_text": "Add this" }),
            ));
            if !l.who.kid {
                kids.push(ui::with(
                    ui::form("add_habit", "Add with my numbers", amount_fields(kind, false)),
                    json!({ "title": "Or choose the numbers", "payload": { "kind": kind.as_str() }, "hide_in": ["senior"] }),
                ));
            }
            children.push(ui::card(Some(kind.label()), Status::None, kids));
        }
    }
    children.push(ui::view_button("Back", "home", json!({})));
    children.push(disclaimer());
    let title = if l.who.kid {
        "Pick a habit"
    } else {
        "Choose a habit"
    };
    Ok(ui::page(title, children))
}

fn habit(cx: &Ctx, params: &Value) -> Result<Value> {
    let l = load(cx)?;
    let id = params.get("id").and_then(Value::as_str).unwrap_or("");
    let found = if id.is_empty() {
        None
    } else {
        model::habit(id)?
    };
    let Some(h) = found else {
        return Ok(ui::page(
            "Habit",
            vec![
                ui::empty("That habit is not here any more", None),
                ui::view_button("Back", "home", json!({})),
            ],
        ));
    };
    let mine = model::checkins(&h.id)?;
    let today = today_number(cx);
    let met = stats::met_days(&h, &mine);
    let s = stats::compute(&h, &met, today);
    let unit = stats::streak_unit(&h, s.streak);

    let each = match h.schedule {
        Schedule::Daily => format!("Each day: {}", h.target_text()),
        Schedule::Weekly => format!("{} on {} days a week", h.target_text(), h.per_week),
    };
    let mut children = vec![
        ui::callout("info", &each),
        ui::stat("In a row", format!("{} {unit}", s.streak)),
        ui::progress(
            "This week",
            f64::from(s.week_done.min(s.week_goal)),
            f64::from(s.week_goal),
        ),
    ];

    let rule = coach::message(situation(&h, &s, !met.is_empty()), l.who.voice, unit);
    let text = match &h.wording {
        Some(w) if w.day == cx.today() => w.text.clone(),
        _ => rule,
    };
    children.push(ui::callout("tip", &text));
    if let Some(p) = pending_text(cx, &h) {
        children.push(p);
    }

    // The last two weeks, as amounts. Not for a child, and not in Senior.
    if !l.who.kid {
        let points: Vec<Value> = (0..14)
            .rev()
            .map(|back| {
                let day = today - back;
                let date = text_of(day);
                let amount = mine
                    .iter()
                    .find(|c| c.date == date)
                    .map_or(0.0, |c| c.amount);
                json!({ "x": short_label(day), "y": amount })
            })
            .collect();
        children.push(ui::with(
            json!({
                "type": "chart", "kind": "bar", "title": "The last two weeks",
                "unit": h.kind.unit(),
                "series": [{ "label": "Amount", "points": points }],
            }),
            json!({ "hide_in": ["kid", "senior"] }),
        ));
    }

    // Catch up on the last week.
    let items: Vec<(String, String, bool)> = (0..7)
        .rev()
        .map(|back| {
            let day = today - back;
            (text_of(day), short_label(day), met.contains(&day))
        })
        .collect();
    let refs: Vec<(&str, &str, bool)> = items
        .iter()
        .map(|(d, label, on)| (d.as_str(), label.as_str(), *on))
        .collect();
    let mut list = ui::checklist("toggle_day", &refs);
    list["payload"] = json!({ "habit": h.id });
    list["title"] = json!("Mark the days you did it");
    children.push(list);

    if !l.who.kid {
        children.push(ui::with(
            ui::form(
                "update_habit",
                "Save changes",
                amount_fields(h.kind, false)
                    .into_iter()
                    .map(|f| {
                        let name = f["name"].as_str().unwrap_or("");
                        let value = match name {
                            "target" => json!(h.target),
                            "schedule" => json!(h.schedule.as_str()),
                            _ => json!(h.per_week),
                        };
                        ui::with(f, json!({ "value": value }))
                    })
                    .collect(),
            ),
            json!({ "title": "Change the numbers", "payload": { "id": h.id }, "hide_in": ["kid", "senior"] }),
        ));
    }
    children.push(ui::with(
        ui::with(
            ui::action_button("Remove this habit", "remove_habit", json!({ "id": h.id })),
            json!({ "style": "danger", "confirm": "Remove this habit and its history?" }),
        ),
        json!({ "hide_in": ["kid", "senior"] }),
    ));
    children.push(ui::view_button("Back", "home", json!({})));
    children.push(disclaimer());
    Ok(ui::page(&h.title(), children))
}

fn settings(cx: &Ctx) -> Result<Value> {
    let l = load(cx)?;
    let s = l.settings;
    let form = ui::form(
        "save_settings",
        "Save",
        vec![
            ui::with(
                ui::field("reminders", "Remind me each day to check in", "toggle"),
                json!({ "value": s.reminders }),
            ),
            ui::with(
                ui::field(
                    "missed_after",
                    "Tell my family circle if I miss check-ins",
                    "select",
                ),
                json!({
                    "value": s.missed_after.to_string(),
                    "help": "Only the fact that check-ins were missed is shared, never what they were. Who sees it follows your sharing choices.",
                    "options": [
                        { "value": "0", "label": "Never" },
                        { "value": "1", "label": "After 1 day" },
                        { "value": "2", "label": "After 2 days" },
                        { "value": "3", "label": "After 3 days" },
                        { "value": "5", "label": "After 5 days" },
                    ],
                }),
            ),
            ui::with(
                ui::field(
                    "ai_wording",
                    "Friendlier wording from the local assistant",
                    "toggle",
                ),
                json!({
                    "value": s.ai_wording,
                    "help": "Made on this server only, never sent to a cloud service. When it is off or not available the built-in messages are used.",
                }),
            ),
            ui::with(
                ui::field("kid", "This is a child's profile", "toggle"),
                json!({
                    "value": s.kid,
                    "help": "Offers kid-friendly habits and words. A guardian sets this up.",
                }),
            ),
        ],
    );
    Ok(ui::page(
        "Coach settings",
        vec![
            form,
            ui::view_button("Back", "home", json!({})),
            disclaimer(),
        ],
    ))
}
