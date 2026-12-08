use std::sync::Mutex;

use serde_json::json;

use super::*;

fn intent(examples: &[&str], keywords: &[&str]) -> Intent {
    Intent {
        examples: examples.iter().map(|s| (*s).to_owned()).collect(),
        keywords: keywords.iter().map(|s| (*s).to_owned()).collect(),
    }
}

fn cand(id: &str, keywords: &[&str]) -> Candidate {
    Candidate {
        id: PluginId::parse(id).unwrap(),
        describe: format!("{id} plugin"),
        intents: vec![intent(&[], keywords)],
    }
}

fn pid(id: &str) -> PluginId {
    PluginId::parse(id).unwrap()
}

struct Fake {
    choice: Option<&'static str>,
    asked: Mutex<Vec<String>>,
    classified: Mutex<u32>,
    replies: Vec<(&'static str, Option<Reply>)>,
}

impl Fake {
    fn new(choice: Option<&'static str>, replies: Vec<(&'static str, Option<Reply>)>) -> Self {
        Self {
            choice,
            asked: Mutex::default(),
            classified: Mutex::default(),
            replies,
        }
    }
}

impl Classifier for Fake {
    async fn classify(&self, _q: &str, options: &[String], _t: &str) -> Option<String> {
        *self.classified.lock().unwrap() += 1;
        assert!(options.contains(&NONE.to_owned()));
        self.choice.map(str::to_owned)
    }
}

impl Claimer for Fake {
    async fn intake(&self, plugin: &PluginId, text: &str) -> Option<Reply> {
        self.asked
            .lock()
            .unwrap()
            .push(format!("{}:{text}", plugin.as_str()));
        self.replies
            .iter()
            .find(|(id, _)| *id == plugin.as_str())
            .and_then(|(_, r)| r.clone())
    }
}

fn card() -> Reply {
    Reply::Card(json!({"type":"confirm","title":"x","lines":[],"action":"a"}))
}

fn block<F: Future>(f: F) -> F::Output {
    tokio::runtime::Builder::new_current_thread()
        .build()
        .unwrap()
        .block_on(f)
}

#[test]
fn keywords_match_whole_words_without_case() {
    let i = [intent(&[], &["tire", "oil change"])];
    assert_eq!(score("Rotate the TIRE in March", &i), 3);
    assert_eq!(score("retire early", &i), 0);
    assert_eq!(score("tires", &i), 0);
    assert_eq!(score("book an Oil  change", &i), 3);
}

#[test]
fn example_overlap_counts_shared_words() {
    let i = [intent(&["replace the AC filter"], &[])];
    assert_eq!(score("please replace filter", &i), 2);
    assert_eq!(score("buy milk", &i), 0);
}

#[test]
fn clear_winner_skips_the_classifier() {
    let cs = [
        cand("car-care", &["tire"]),
        cand("home-maintenance", &["filter"]),
    ];
    let f = Fake::new(None, vec![("car-care", Some(card()))]);
    let out = block(route("rotate tire", DataClass::Personal, &cs, &f, &f));
    assert!(matches!(out, Outcome::Card { .. }));
    assert_eq!(*f.classified.lock().unwrap(), 0);
}

#[test]
fn tie_goes_to_the_classifier() {
    let cs = [
        cand("car-care", &["filter"]),
        cand("home-maintenance", &["filter"]),
    ];
    let f = Fake::new(
        Some("home-maintenance"),
        vec![
            ("home-maintenance", Some(card())),
            ("car-care", Some(card())),
        ],
    );
    let out = block(route("change the filter", DataClass::Personal, &cs, &f, &f));
    assert!(matches!(out, Outcome::Card { plugin, .. } if plugin == pid("home-maintenance")));
    assert_eq!(*f.classified.lock().unwrap(), 1);
}

#[test]
fn none_choice_offers_a_task() {
    let cs = [
        cand("car-care", &["filter"]),
        cand("home-maintenance", &["filter"]),
    ];
    let f = Fake::new(Some(NONE), vec![]);
    let out = block(route("a filter joke", DataClass::Personal, &cs, &f, &f));
    assert!(matches!(out, Outcome::Task(_)));
    assert!(f.asked.lock().unwrap().is_empty());
}

#[test]
fn unavailable_gateway_falls_back_to_scores_then_task() {
    let cs = [
        cand("car-care", &["filter", "car"]),
        cand("home-maintenance", &["filter"]),
    ];
    let f = Fake::new(
        None,
        vec![
            ("car-care", Some(card())),
            ("home-maintenance", Some(card())),
        ],
    );
    // 6 against 3 is not more than twice: the classifier is tried and fails.
    let out = block(route("car filter", DataClass::Personal, &cs, &f, &f));
    assert!(matches!(out, Outcome::Card { plugin, .. } if plugin == pid("car-care")));
    assert_eq!(*f.classified.lock().unwrap(), 1);
    // Nothing scores and the gateway is down: the plain task.
    let f = Fake::new(None, vec![]);
    let out = block(route("buy milk", DataClass::Personal, &cs, &f, &f));
    assert!(matches!(out, Outcome::Task(_)));
    assert!(f.asked.lock().unwrap().is_empty());
}

#[test]
fn no_claim_tries_the_next_candidate() {
    let cs = [
        cand("car-care", &["filter", "car"]),
        cand("home-maintenance", &["filter"]),
    ];
    let f = Fake::new(
        None,
        vec![
            ("car-care", Some(Reply::NoClaim)),
            ("home-maintenance", Some(card())),
        ],
    );
    let out = block(route("car filter", DataClass::Personal, &cs, &f, &f));
    assert!(matches!(out, Outcome::Card { plugin, .. } if plugin == pid("home-maintenance")));
    assert_eq!(f.asked.lock().unwrap().len(), 2);
}

#[test]
fn ask_is_returned_and_follow_up_sends_original_and_answer() {
    let cs = [cand("car-care", &["tire"])];
    let ask = Reply::Ask {
        ask: "Which car?".into(),
        options: vec!["Civic".into()],
    };
    let f = Fake::new(None, vec![("car-care", Some(ask))]);
    let out = block(route("rotate tire", DataClass::Personal, &cs, &f, &f));
    assert!(matches!(out, Outcome::Ask { ref ask, .. } if ask == "Which car?"));
    let g = Fake::new(None, vec![("car-care", Some(card()))]);
    let out = block(follow_up(
        "rotate tire",
        " Civic ",
        DataClass::Personal,
        &pid("car-care"),
        &g,
    ));
    assert!(matches!(out, Outcome::Card { .. }));
    assert_eq!(g.asked.lock().unwrap()[0], "car-care:rotate tire\nCivic");
}

#[test]
fn second_question_ends_in_a_task() {
    let ask = Reply::Ask {
        ask: "again?".into(),
        options: vec![],
    };
    let f = Fake::new(None, vec![("car-care", Some(ask))]);
    let out = block(follow_up(
        "rotate tire",
        "x",
        DataClass::Personal,
        &pid("car-care"),
        &f,
    ));
    assert!(matches!(out, Outcome::Task(t) if t.title == "rotate tire"));
}

#[test]
fn sensitive_text_gets_a_generic_public_title() {
    let t = task_offer("  my  blood\ntest result ", DataClass::Sensitive);
    assert_eq!(t.title, "my blood test result");
    assert_eq!(t.public_title.as_deref(), Some(GENERIC_TITLE));
    assert_eq!(task_offer("milk", DataClass::Personal).public_title, None);
}
