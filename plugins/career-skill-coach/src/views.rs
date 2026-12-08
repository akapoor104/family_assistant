//! `render`: the home screen, the interview and one plan.
//!
//! Kid and Senior wording goes in `simple_text`; what a child must not see
//! (research, the adult's own words, the controls that change a plan) is
//! `hide_in` Kid; the whole of every screen is `hide_in` Hub, which shows
//! the summary instead (DECISIONS 592).

use fa_plugin_sdk::prelude::*;

use crate::actions::{DAYS, is_guardian_view, path_of};
use crate::dates::{self, Date};
use crate::model::{self, ADULT, CHILD, MAX_PLANS, Plan, Profile, capital};
use crate::skills;
use crate::streak;

const DISCLAIMER: &str = "Career and skill suggestions here are for information only. They are not professional career, education or financial advice. The starter plans are ideas you can change.";
const DISCLAIMER_SIMPLE: &str = "These are ideas to try. Ask a grown-up if you are not sure.";

pub fn render(cx: &Ctx, view: &str, params: &Value) -> Result<Value> {
    let screen = match view {
        "home" => home(cx)?,
        "interview" => interview(cx, params)?,
        "plan" => plan_view(cx, params)?,
        _ => return Err(Error::invalid("unknown view")),
    };
    Ok(ui::with(screen, json!({ "hide_in": ["hub"] })))
}

fn disclaimer() -> Value {
    ui::with(
        ui::callout("disclaimer", DISCLAIMER),
        json!({ "simple_text": DISCLAIMER_SIMPLE }),
    )
}

fn date_label(date: &str) -> String {
    Date::parse(date.get(..10).unwrap_or(date)).map_or_else(|| date.to_owned(), dates::label)
}

fn hide_kid(component: Value) -> Value {
    ui::with(component, json!({ "hide_in": ["kid"] }))
}

fn simple(component: Value, text: &str) -> Value {
    ui::with(component, json!({ "simple_text": text }))
}

/// The path a new plan starts on, or `None` when a guardian must say.
fn path_choice(cx: &Ctx, plans: &[Plan], profile: Option<&Profile>) -> Option<&'static str> {
    if cx.role == "child" || cx.mode == "kid" {
        return Some(CHILD);
    }
    if !is_guardian_view(cx) {
        return Some(ADULT);
    }
    match plans
        .first()
        .map(|p| p.path.as_str())
        .or(profile.map(|p| p.path.as_str()))
    {
        Some(CHILD) => Some(CHILD),
        Some(_) => Some(ADULT),
        None => None,
    }
}

/// The two ways to start, for a guardian looking at someone with no plan.
fn path_buttons() -> Vec<Value> {
    vec![
        ui::view_button(
            "Career and skills for an adult",
            "interview",
            json!({ "path": ADULT }),
        ),
        ui::view_button("Skills for a child", "interview", json!({ "path": CHILD })),
    ]
}

// ----- home -----------------------------------------------------------------

fn home(cx: &Ctx) -> Result<Value> {
    let plans = model::plans()?;
    let profile = model::profile()?;
    let tasks = model::all_tasks().unwrap_or_default();
    let mut children = Vec::new();
    let path = path_choice(cx, &plans, profile.as_ref());

    if plans.is_empty() {
        match path {
            Some(path) => children.push(simple(
                {
                    let mut e = ui::empty(
                        "No skill plan yet",
                        Some(ui::view_button("Start with a few questions", "interview", json!({ "path": path }))),
                    );
                    e["text"] = json!(if path == CHILD {
                        "Pick a skill to practise a little each week."
                    } else {
                        "A short interview, then a plan with small weekly practice and a few milestones."
                    });
                    e
                },
                "Pick something to practise",
            )),
            None => {
                children.push(ui::empty("Who is the plan for?", None));
                children.extend(path_buttons());
            }
        }
    }
    for plan in &plans {
        children.push(plan_card(cx, plan, &tasks));
    }
    if !plans.is_empty() && plans.len() < MAX_PLANS {
        match path {
            Some(path) => children.push(simple(
                ui::view_button("Start another plan", "interview", json!({ "path": path })),
                "Pick something new",
            )),
            None => children.extend(path_buttons()),
        }
    }
    children.push(disclaimer());
    Ok(ui::page("Career and skills", children))
}

fn plan_card(cx: &Ctx, plan: &Plan, tasks: &[Value]) -> Value {
    let mut c = vec![
        simple(
            ui::stat("Weeks in a row", plan.streak_weeks),
            "Weeks in a row",
        ),
        simple(
            ui::progress(
                "Milestones",
                plan.reached() as f64,
                plan.milestones.len().max(1) as f64,
            ),
            "How far you are",
        ),
    ];
    if let Some(m) = plan.next_milestone() {
        c.push(simple(
            ui::callout("tip", &format!("Next: {}", m.label)),
            &format!("Next goal: {}", m.label),
        ));
    } else {
        c.push(ui::callout(
            "info",
            "Every milestone is reached. Well done.",
        ));
    }
    let waiting = streak::awaiting(tasks, &plan.id);
    if waiting > 0 {
        c.push(simple(
            ui::callout("info", "Practice is waiting for a guardian to confirm it."),
            "A grown-up needs to say OK.",
        ));
    }
    if plan.is_active() {
        c.push(simple(
            ui::action_button("I practised", "log_practice", json!({ "plan": plan.id })),
            "I practised!",
        ));
    }
    c.push(ui::view_button(
        "Open plan",
        "plan",
        json!({ "id": plan.id }),
    ));
    let stalled = plan.streak_weeks == 0
        && Date::parse(&plan.started)
            .zip(Date::parse(cx.today()))
            .is_some_and(|(s, t)| s.days_until(t) >= 8);
    let status = if stalled {
        Status::Attention
    } else {
        Status::None
    };
    ui::card(Some(&plan.skill_label()), status, c)
}

// ----- the interview --------------------------------------------------------

fn select(name: &str, label: &str, options: &[(String, String)], value: Option<&str>) -> Value {
    let options: Vec<Value> = options
        .iter()
        .map(|(v, l)| json!({ "value": v, "label": l }))
        .collect();
    let mut f = ui::with(
        ui::field(name, label, "select"),
        json!({ "options": options }),
    );
    if let Some(v) = value {
        f["value"] = json!(v);
    }
    f
}

fn day_options() -> Vec<(String, String)> {
    DAYS.iter()
        .map(|(k, l)| ((*k).to_owned(), (*l).to_owned()))
        .collect()
}

fn level_options(child: bool) -> Vec<(String, String)> {
    let (a, b, c) = if child {
        ("Just starting", "I know a bit", "I am pretty good")
    } else {
        ("Just starting", "I know the basics", "I am fairly good")
    };
    vec![
        ("new".into(), a.into()),
        ("some".into(), b.into()),
        ("good".into(), c.into()),
    ]
}

fn step(id: &str, title: &str, text: &str, simple_text: &str, fields: Vec<Value>) -> Value {
    json!({ "id": id, "title": title, "text": text, "simple_text": simple_text, "fields": fields })
}

fn adult_steps() -> Vec<Value> {
    let skill_options: Vec<(String, String)> = skills::for_path(false)
        .map(|s| (s.key.to_owned(), capital(s.label)))
        .collect();
    vec![
        step(
            "about",
            "About you",
            "A few words about where you are now. They stay on this server and are never sent out.",
            "Tell me a little about yourself.",
            vec![
                ui::with(
                    ui::field("role", "Your current role", "text"),
                    json!({ "max_length": 100 }),
                ),
                ui::with(
                    ui::field("strengths", "Your strengths", "longtext"),
                    json!({ "max_length": 400 }),
                ),
                ui::with(
                    ui::field("interests", "What interests you", "text"),
                    json!({ "max_length": 150 }),
                ),
            ],
        ),
        step(
            "goal",
            "Where to",
            "Pick the skill to build and say what you would like to be able to do.",
            "What do you want to get better at?",
            vec![
                ui::with(
                    select("skill", "Skill to build", &skill_options, None),
                    json!({ "required": true }),
                ),
                ui::with(
                    ui::field("target", "What you want to be able to do", "text"),
                    json!({ "required": true, "max_length": 150, "placeholder": "For example: lead a small project" }),
                ),
                select(
                    "level",
                    "Where you are with it",
                    &level_options(false),
                    Some("new"),
                ),
            ],
        ),
        step(
            "week",
            "Your week",
            "One short practice a week keeps a plan going. Which day suits you?",
            "Which day will you practise?",
            vec![select("day", "Practice day", &day_options(), Some("sat"))],
        ),
    ]
}

fn child_steps(cx: &Ctx) -> Vec<Value> {
    let skill_options: Vec<(String, String)> = skills::for_path(true)
        .map(|s| (s.key.to_owned(), s.child_label.to_owned()))
        .collect();
    let mut week = vec![select("day", "Practice day", &day_options(), Some("sat"))];
    if is_guardian_view(cx) {
        week.push(ui::with(
            ui::field("approval", "I will check this practice", "toggle"),
            json!({ "value": true, "help": "Practice shows as waiting until you confirm it." }),
        ));
    }
    vec![
        step(
            "pick",
            "Pick a skill",
            "Choose one thing to practise a little each week.",
            "What do you want to get better at?",
            vec![ui::with(
                select("skill", "I want to learn", &skill_options, None),
                json!({ "required": true }),
            )],
        ),
        step(
            "you",
            "About you",
            "How old is the child, and how far along are they?",
            "How old are you, and how good are you now?",
            vec![
                ui::with(
                    ui::field("age", "Age", "number"),
                    json!({ "required": true, "min": 5, "max": 17, "step": 1 }),
                ),
                select(
                    "level",
                    "Where you are now",
                    &level_options(true),
                    Some("new"),
                ),
            ],
        ),
        step(
            "week",
            "Your week",
            "One short practice a week. Which day suits?",
            "Which day will you practise?",
            week,
        ),
    ]
}

fn interview(cx: &Ctx, params: &Value) -> Result<Value> {
    let path = path_of(cx, params);
    let steps = if path == CHILD {
        child_steps(cx)
    } else {
        adult_steps()
    };
    let restart = params.get("restart").and_then(Value::as_bool) == Some(true);
    let draft = if restart { None } else { model::draft(path)? };
    let mut values = serde_json::Map::new();
    if draft.is_none()
        && path == ADULT
        && let Some(p) = model::profile()?
    {
        // A second plan starts from what the member already said.
        values.insert("role".into(), json!(p.role));
        values.insert("strengths".into(), json!(p.strengths));
        values.insert("interests".into(), json!(p.interests));
    }
    let mut c = json!({
        "type": "interview",
        "title": if path == CHILD { "Pick a skill" } else { "Your skill plan" },
        "action": "finish_interview",
        "save_action": "save_step",
        "payload": { "path": path },
        "steps": steps,
    });
    let mut children = Vec::new();
    if let Some(d) = draft {
        values.extend(d.values);
        if steps_has(&c, &d.step) {
            c["start_step"] = json!(d.step);
        }
        children.push(ui::callout("info", "You can carry on where you stopped."));
        children.push(ui::view_button(
            "Start again",
            "interview",
            json!({ "path": path, "restart": true }),
        ));
    }
    c["values"] = Value::Object(values);
    children.push(c);
    children.push(disclaimer());
    Ok(ui::page(
        if path == CHILD {
            "Pick a skill"
        } else {
            "Your skill plan"
        },
        children,
    ))
}

/// The step to resume at after `step` was saved: the next one, or the last.
#[must_use]
pub fn resume_step(path: &str, step: &str) -> Option<String> {
    let ids: &[&str] = if path == CHILD {
        &["pick", "you", "week"]
    } else {
        &["about", "goal", "week"]
    };
    let at = ids.iter().position(|s| *s == step)?;
    Some(ids.get(at + 1).unwrap_or(&ids[at]).to_string())
}

fn steps_has(interview: &Value, id: &str) -> bool {
    interview["steps"]
        .as_array()
        .is_some_and(|s| s.iter().any(|x| x["id"] == id))
}

// ----- one plan -------------------------------------------------------------

/// A built-in line of encouragement, used until (or instead of) a
/// generated one.
#[must_use]
pub fn encouragement(plan: &Plan, kid: bool) -> String {
    match (plan.streak_weeks, kid) {
        (0, true) => "Ready when you are! One short practice gets you started.".to_owned(),
        (0, false) => {
            "A small start is enough. One short practice this week keeps the plan going.".to_owned()
        }
        (1, true) => "One week done. Do it again next week to make a streak!".to_owned(),
        (1, false) => "One week done. Practise again next week to start a streak.".to_owned(),
        (n, true) => format!("{n} weeks in a row. You are doing great!"),
        (n, false) => format!("{n} weeks in a row. Steady practice is what builds a skill."),
    }
}

fn plan_view(cx: &Ctx, params: &Value) -> Result<Value> {
    let id = params.get("id").and_then(Value::as_str).unwrap_or("");
    let found = if id.is_empty() {
        None
    } else {
        model::plan(id)?
    };
    let Some(plan) = found else {
        return Ok(ui::page(
            "Skill plan",
            vec![ui::empty(
                "That plan is gone",
                Some(ui::view_button("Back", "home", json!({}))),
            )],
        ));
    };
    let tasks = model::all_tasks().unwrap_or_default();
    let kid = cx.mode == "kid";
    let mut c = vec![
        simple(
            ui::stat("Weeks in a row", plan.streak_weeks),
            "Weeks in a row",
        ),
        hide_kid(ui::stat("Best so far", plan.best_streak)),
        simple(
            ui::progress(
                "Milestones",
                plan.reached() as f64,
                plan.milestones.len().max(1) as f64,
            ),
            "How far you are",
        ),
    ];
    // What the adult said about themselves is for them alone.
    if !plan.is_child() && !plan.target.is_empty() {
        c.push(hide_kid(ui::callout(
            "info",
            &format!("Your target: {}", plan.target),
        )));
    }
    let line = if plan.feedback.is_empty() || kid || plan.is_child() {
        encouragement(&plan, kid)
    } else {
        plan.feedback.clone()
    };
    c.push(ui::callout("tip", &line));
    let waiting = streak::awaiting(&tasks, &plan.id);
    if waiting > 0 {
        c.push(simple(
            ui::callout("info", "Practice is waiting for a guardian to confirm it."),
            "A grown-up needs to say OK.",
        ));
    }
    c.push(practice_section(&plan));
    c.push(milestone_section(&plan));
    if is_guardian_view(cx) && plan.is_child() {
        c.push(approval_card(&plan));
    } else if plan.approver.is_some() && kid {
        c.push(ui::callout("info", "A grown-up checks your practice."));
    }
    if cx.role != "child" {
        c.push(hide_kid(research_section(&plan)));
        c.push(hide_kid(ui::with(
            ui::action_button(
                "Remove this plan",
                "remove_plan",
                json!({ "plan": plan.id }),
            ),
            json!({ "style": "danger", "confirm": "Remove this plan and its practice tasks?" }),
        )));
    }
    c.push(ui::view_button("Back", "home", json!({})));
    c.push(disclaimer());
    Ok(ui::page(&plan.skill_label(), c))
}

fn practice_section(plan: &Plan) -> Value {
    let day = DAYS.get(plan.day as usize).map_or("", |(_, l)| *l);
    let items: Vec<Value> = plan
        .practice
        .iter()
        .enumerate()
        .map(|(i, it)| {
            ui::with(
                ui::item(&format!("i{}", i + 1), &it.title),
                json!({ "subtitle": format!("{} minutes, on {day}", it.minutes) }),
            )
        })
        .collect();
    let mut s = vec![ui::list(items, "Nothing to practise")];
    s.push(ui::callout(
        "info",
        "These are suggestions. Each one is a weekly task on your Home list.",
    ));
    if plan.is_active() {
        s.push(simple(
            ui::action_button("I practised", "log_practice", json!({ "plan": plan.id })),
            "I practised!",
        ));
    }
    simple(ui::section("Practice each week", s), "What to practise")
}

fn milestone_section(plan: &Plan) -> Value {
    let items: Vec<Value> = plan
        .milestones
        .iter()
        .map(|m| {
            let note = match (&m.reached_on, m.kind.as_str()) {
                (Some(d), _) => format!("Reached {}", date_label(d)),
                (None, "streak") => format!("Reached by practising {} weeks in a row", m.weeks),
                (None, _) => "Tick it when you have done it".to_owned(),
            };
            json!({ "id": m.id, "label": m.label, "checked": m.reached_on.is_some(), "note": note })
        })
        .collect();
    simple(
        ui::section(
            "Milestones",
            vec![json!({
                "type": "checklist",
                "action": "milestone_reached",
                "payload": { "plan": plan.id },
                "items": items,
            })],
        ),
        "Goals to reach",
    )
}

fn approval_card(plan: &Plan) -> Value {
    let (text, label, on) = if plan.approver.is_some() {
        (
            "Practice shows as waiting until a guardian confirms it.",
            "Turn approval off",
            false,
        )
    } else {
        (
            "Turn this on to confirm each practice yourself. It will show as waiting until you do.",
            "I will confirm practice",
            true,
        )
    };
    hide_kid(ui::card(
        Some("Guardian approval"),
        Status::None,
        vec![
            ui::callout("info", text),
            ui::action_button(label, "set_approval", json!({ "plan": plan.id, "on": on })),
        ],
    ))
}

fn research_section(plan: &Plan) -> Value {
    let mut r = Vec::new();
    if let Some(p) = &plan.research_pending {
        r.push(json!({ "type": "pending", "text": "Looking for learning paths. This can take a few minutes.", "request": p.request }));
    } else {
        if let Some(found) = &plan.research {
            r.push(ui::callout("info", &found.text));
            if found.sources.is_empty() {
                r.push(ui::callout(
                    "warning",
                    "No sources came with this answer, so it is unchecked.",
                ));
            } else {
                r.push(json!({ "type": "sources", "items": found.sources }));
            }
            r.push(ui::callout(
                "tip",
                &format!(
                    "Found on {}. Prices and course details change, so check before you sign up or pay.",
                    date_label(&found.found_on)
                ),
            ));
        } else if !plan.research_note.is_empty() {
            r.push(ui::callout(
                "info",
                "Research is not available right now. The starter plan above still works.",
            ));
        }
        let label = if plan.research.is_some() {
            "Look again"
        } else {
            "Look for learning paths"
        };
        r.push(ui::action_button(
            label,
            "request_research",
            json!({ "plan": plan.id }),
        ));
        if !plan.question.is_empty() {
            r.push(ui::callout(
                "tip",
                &format!("This is everything that was sent: {}", plan.question),
            ));
        }
    }
    ui::section("Learning paths and resources", r)
}
