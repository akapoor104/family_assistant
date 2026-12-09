//! Scenario tests for the summary-file flows, run on the host target with an
//! in-memory [`Host`].

use std::cell::RefCell;
use std::collections::BTreeMap;

use fa_contract::{Schema, validate};
use serde_json::{Value, json};

use super::*;
use crate::{Ctx, DataClass, Error, Filter, Put, Record, Result};

#[derive(Default)]
struct Mem {
    records: RefCell<BTreeMap<(String, String), Record>>,
    files: RefCell<BTreeMap<String, String>>,
    deleted_files: RefCell<Vec<String>>,
    classes: RefCell<Vec<(DataClass, bool)>>,
}

impl Host for &Mem {
    fn get(&self, collection: &str, id: &str) -> Result<Option<Record>> {
        Ok(self
            .records
            .borrow()
            .get(&(collection.into(), id.into()))
            .cloned())
    }
    fn put(&self, collection: &str, id: &str, body: &Value, opts: Put) -> Result<()> {
        self.classes
            .borrow_mut()
            .push((opts.data_class, opts.private));
        let record = Record {
            collection: collection.into(),
            id: id.into(),
            subject: "s".into(),
            data_class: opts.data_class,
            private: opts.private,
            schema: opts.schema,
            body: body.clone(),
            created_at: "2026-12-08T09:00:00-05:00".into(),
            updated_at: "2026-12-08T09:00:00-05:00".into(),
        };
        self.records
            .borrow_mut()
            .insert((collection.into(), id.into()), record);
        Ok(())
    }
    fn delete(&self, collection: &str, id: &str) -> Result<bool> {
        Ok(self
            .records
            .borrow_mut()
            .remove(&(collection.into(), id.into()))
            .is_some())
    }
    fn query(&self, collection: &str, _filter: &Filter) -> Result<Vec<Record>> {
        Ok(self
            .records
            .borrow()
            .iter()
            .filter(|((c, _), _)| c == collection)
            .map(|(_, r)| r.clone())
            .collect())
    }
    fn file_text(&self, id: &str) -> Result<Option<String>> {
        Ok(self.files.borrow().get(id).cloned())
    }
    fn file_delete(&self, id: &str) -> Result<bool> {
        self.deleted_files.borrow_mut().push(id.into());
        Ok(self.files.borrow_mut().remove(id).is_some())
    }
}

fn cx(viewer: &str, subject: &str, mode: &str) -> Ctx {
    Ctx {
        viewer: viewer.into(),
        subject: subject.into(),
        role: "adult".into(),
        mode: mode.into(),
        now: "2026-12-08T09:00:00-05:00".into(),
        timezone: "America/New_York".into(),
    }
}

fn financial(mem: &Mem) -> SummaryFiles<&Mem> {
    SummaryFiles::with_host(
        Kind::Financial,
        vec![
            Person::new("m_parent1", "You"),
            Person::new("m_parent2", "Your partner"),
        ],
        mem,
    )
}

fn health(mem: &Mem) -> SummaryFiles<&Mem> {
    SummaryFiles::with_host(Kind::Health, Vec::new(), mem)
}

fn is_view(v: &Value) {
    validate(Schema::View, v).unwrap_or_else(|e| panic!("{e}"));
}

fn is_summary(v: &Value) {
    validate(Schema::SummaryFile, v).unwrap_or_else(|e| panic!("{e}"));
}

fn financial_answers() -> Value {
    json!({
        "filing_status": "married_joint", "state": "CA", "dependents": 1,
        "p1_birth_year": 1971, "p1_employment": "employed", "p1_retire_age": 65,
        "p1_ss_monthly": 3200, "p1_claim_age": 67,
        "p2_birth_year": 1973, "p2_employment": "self_employed",
        "gross_annual": 210000, "inc_wages": 200000, "inc_interest_dividends": 6000, "inc_other": 4000,
        "sp_essential": 85000, "sp_discretionary": 30000, "sp_retirement": 95000,
        "a1_type": "traditional_401k", "a1_owner": "m_parent1", "a1_balance": 620000,
        "a1_contribution": 23000, "a1_match": 8000, "a1_stocks": 70, "a1_bonds": 25, "a1_cash": 5,
        "a2_type": "cash", "a2_owner": "h_home1", "a2_balance": 30000,
        "d1_type": "mortgage", "d1_balance": 310000, "d1_rate": 3.4, "d1_years": 17,
        "pr1_type": "primary_home", "pr1_value": 900000,
        "tax_year": 2025, "tax_agi": 195000, "tax_federal": 28000, "tax_state": 9000,
        "tax_deduction": "standard", "tax_withholding": 24000, "tax_estimated": 0,
        "g1_label": "Retire at 65", "g1_year": 2036,
        "g2_label": "College fund", "g2_year": 2034, "g2_amount": 150000,
        "as_inflation": 2.5, "as_stocks": 6.5, "as_bonds": 3.5
    })
}

fn health_answers() -> Value {
    json!({
        "birth_year": 1944, "act_minutes": 90, "act_strength": 0, "act_mobility": "walks_unaided",
        "sleep_hours": 6.5, "sleep_quality": "fair", "nut_rating": "good", "nut_water": 5,
        "me_weight": "stable", "me_bp": "elevated", "me_hr": "normal",
        "lim_1": "knee pain on stairs",
        "care_physical": "2026-05", "care_dental": "2026-09", "care_eye": "2025-11",
        "hg_1": "Walk 20 minutes daily", "pref_time": "09:00", "pref_tone": "gentle"
    })
}

fn find<'a>(v: &'a Value, ty: &str) -> Option<&'a Value> {
    match v {
        Value::Object(m) => {
            if m.get("type").and_then(Value::as_str) == Some(ty) {
                return Some(v);
            }
            m.values().find_map(|x| find(x, ty))
        }
        Value::Array(a) => a.iter().find_map(|x| find(x, ty)),
        _ => None,
    }
}

#[test]
fn financial_interview_pauses_resumes_and_finishes() {
    let mem = Mem::default();
    let sf = financial(&mem);
    let c = cx("m_parent1", "h_home1", "standard");

    let first = sf
        .render(&c, "financial_interview", &json!({}))
        .unwrap()
        .unwrap();
    is_view(&first);
    let interview = find(&first, "interview").unwrap();
    assert_eq!(interview["action"], "financial_finish");
    assert_eq!(interview["save_action"], "financial_save_step");
    assert!(interview.get("start_step").is_none());

    // The renderer sends {step, values} after each Next.
    let partial = json!({ "filing_status": "married_joint", "state": "CA", "dependents": 1 });
    let r = sf
        .action(
            &c,
            "financial_save_step",
            &json!({ "step": "household", "values": partial, "junk": 1 }),
        )
        .unwrap()
        .unwrap();
    assert_eq!(r["ok"], true);
    let draft = sf.draft().unwrap().unwrap();
    assert_eq!(draft.step, "person_1");
    assert_eq!(draft.values["state"], "CA");

    // Resume: values and start_step are set.
    let again = sf
        .render(&c, "financial_interview", &json!({}))
        .unwrap()
        .unwrap();
    is_view(&again);
    let i = find(&again, "interview").unwrap();
    assert_eq!(i["start_step"], "person_1");
    assert_eq!(i["values"]["state"], "CA");

    // Finish.
    let done = sf
        .action(&c, "financial_finish", &financial_answers())
        .unwrap()
        .unwrap();
    validate(Schema::ActionResult, &done).unwrap();
    assert_eq!(done["view"], "financial_versions");
    assert!(sf.draft().unwrap().is_none(), "draft is deleted");

    let stored = mem
        .records
        .borrow()
        .get(&("summary_files".into(), "financial-v1".into()))
        .cloned()
        .unwrap();
    assert_eq!(stored.data_class, DataClass::Sensitive);
    assert!(stored.private);
    assert_eq!(stored.schema, 1);
    is_summary(&stored.body);
    assert_eq!(stored.body["source"], "interview");
    assert_eq!(stored.body["owner"], "h_home1");
    let latest = sf.latest_financial().unwrap().unwrap();
    assert_eq!(latest.version, 1);
    assert_eq!(latest.file.data.accounts.as_ref().unwrap().len(), 2);
    assert_eq!(latest.file.members, ["m_parent1", "m_parent2"]);
    // Everything stored is sensitive and private.
    assert!(
        mem.classes
            .borrow()
            .iter()
            .all(|(d, p)| *d == DataClass::Sensitive && *p)
    );

    // Revising starts from the latest version's answers.
    let rev = sf
        .render(&c, "financial_interview", &json!({ "restart": true }))
        .unwrap()
        .unwrap();
    is_view(&rev);
    assert_eq!(
        find(&rev, "interview").unwrap()["values"]["a1_balance"],
        620000
    );
}

#[test]
fn financial_interview_sends_the_member_back_to_the_step_with_a_problem() {
    let mem = Mem::default();
    let sf = financial(&mem);
    let c = cx("m_parent1", "h_home1", "standard");
    let mut a = financial_answers();
    a["a1_cash"] = json!(10); // 70 + 25 + 10
    let r = sf.action(&c, "financial_finish", &a).unwrap().unwrap();
    is_view(&r);
    assert_eq!(find(&r, "interview").unwrap()["start_step"], "account_1");
    assert_eq!(r["children"][0]["type"], "callout");
    assert!(sf.list().unwrap().is_empty());
    let mut a = financial_answers();
    a["gross_annual"] = json!(-5);
    let r = sf.action(&c, "financial_finish", &a).unwrap().unwrap();
    assert_eq!(find(&r, "interview").unwrap()["start_step"], "income");
}

#[test]
fn health_interview_works_for_a_helper_and_a_child() {
    let mem = Mem::default();
    let sf = health(&mem);
    // A guardian fills it in for a child.
    let c = cx("m_parent1", "m_child1", "standard");
    let page = sf
        .render(&c, "health_interview", &json!({}))
        .unwrap()
        .unwrap();
    is_view(&page);
    let steps = find(&page, "interview").unwrap()["steps"]
        .as_array()
        .unwrap()
        .clone();
    assert!(
        steps.iter().all(|s| s["simple_text"].is_string()),
        "every step has simple wording"
    );
    assert!(
        steps[0]["text"]
            .as_str()
            .unwrap()
            .contains("answering for someone else")
    );
    // Own data: no such note.
    let own = sf
        .render(
            &cx("m_child1", "m_child1", "kid"),
            "health_interview",
            &json!({}),
        )
        .unwrap()
        .unwrap();
    assert!(
        !find(&own, "interview").unwrap()["steps"][0]["text"]
            .as_str()
            .unwrap()
            .contains("someone else")
    );

    let r = sf
        .action(&c, "health_finish", &health_answers())
        .unwrap()
        .unwrap();
    assert_eq!(r["message"], "Saved as version 1.");
    let stored = sf.latest_health().unwrap().unwrap();
    assert_eq!(stored.file.owner, "m_child1");
    assert_eq!(stored.file.data.goals.as_ref().unwrap()[0].priority, 1);
    let body = mem
        .records
        .borrow()
        .get(&("summary_files".into(), "health-v1".into()))
        .cloned()
        .unwrap()
        .body;
    is_summary(&body);
    assert_eq!(body["data"]["measures"]["blood_pressure_band"], "elevated");

    // A name in free text is sent back, nothing saved.
    let mut bad = health_answers();
    bad["lim_1"] = json!("call me at 555 123 4567 89");
    let r = sf.action(&c, "health_finish", &bad).unwrap().unwrap();
    assert!(find(&r, "interview").is_some());
    assert_eq!(sf.list().unwrap().len(), 1);
}

#[test]
fn import_previews_then_saves_version_two() {
    let mem = Mem::default();
    let sf = financial(&mem);
    let c = cx("m_parent1", "h_home1", "standard");
    sf.action(&c, "financial_finish", &financial_answers())
        .unwrap();

    let text = std::fs::read_to_string(format!(
        "{}/../../schemas/examples/summary-file/valid-financial.json",
        env!("CARGO_MANIFEST_DIR")
    ))
    .unwrap();
    mem.files.borrow_mut().insert("fil_abc".into(), text);

    let up = sf
        .render(&c, "financial_import", &json!({}))
        .unwrap()
        .unwrap();
    is_view(&up);
    let field = &find(&up, "form").unwrap()["fields"][0];
    assert_eq!(field["kind"], "upload");
    assert_eq!(field["data_class"], "sensitive");

    let payload =
        json!({ "file": { "id": "fil_abc", "name": "s.json", "type": "text/plain", "size": 10 } });
    let preview = sf
        .action(&c, "financial_import_read", &payload)
        .unwrap()
        .unwrap();
    validate(Schema::ActionResult, &preview).unwrap();
    assert_eq!(preview["title"], "Check the financial summary");
    let text = preview.to_string();
    for needle in [
        "$620,000",
        "Traditional 401(k)",
        "Household",
        "Goals",
        "Assumptions",
        "m_parent2",
    ] {
        assert!(text.contains(needle), "preview lacks {needle}");
    }
    let buttons: Vec<&str> = preview["children"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|c| c["type"] == "button")
        .map(|c| c["label"].as_str().unwrap())
        .collect();
    assert_eq!(buttons, ["Save", "Cancel"]);
    assert_eq!(sf.list().unwrap().len(), 1, "nothing saved by reading");

    let saved = sf
        .action(&c, "financial_import_save", &json!({ "file": "fil_abc" }))
        .unwrap()
        .unwrap();
    assert_eq!(saved["message"], "Saved as version 2.");
    let versions = sf.list().unwrap();
    assert_eq!(
        versions.iter().map(|v| v.version).collect::<Vec<_>>(),
        [1, 2]
    );
    assert_eq!(versions[1].source, Source::Import);
    assert_eq!(versions[0].source, Source::Interview);
    assert_eq!(mem.deleted_files.borrow().as_slice(), ["fil_abc"]);

    // Cancel deletes too and saves nothing.
    mem.files.borrow_mut().insert("fil_def".into(), "{}".into());
    let r = sf
        .action(&c, "financial_import_cancel", &json!({ "file": "fil_def" }))
        .unwrap()
        .unwrap();
    assert_eq!(r["message"], "Nothing was saved.");
    assert!(mem.deleted_files.borrow().contains(&"fil_def".to_owned()));
    assert_eq!(sf.list().unwrap().len(), 2);

    // The versions screens.
    let page = sf
        .render(&c, "financial_versions", &json!({}))
        .unwrap()
        .unwrap();
    is_view(&page);
    let items = find(&page, "timeline").unwrap()["items"]
        .as_array()
        .unwrap()
        .clone();
    assert_eq!(items.len(), 2);
    assert_eq!(items[0]["title"], "Version 1");
    assert_eq!(items[1]["note"], "Imported file");
    let v = sf
        .render(&c, "financial_version", &json!({ "version": 2 }))
        .unwrap()
        .unwrap();
    is_view(&v);
    let missing = sf
        .render(&c, "financial_version", &json!({ "version": 9 }))
        .unwrap()
        .unwrap();
    is_view(&missing);
}

#[test]
fn import_with_gaps_names_what_was_not_read() {
    let mem = Mem::default();
    let sf = financial(&mem);
    let c = cx("m_parent1", "h_home1", "standard");
    let mut file: Value = serde_json::from_str(
        &std::fs::read_to_string(format!(
            "{}/../../schemas/examples/summary-file/valid-financial.json",
            env!("CARGO_MANIFEST_DIR")
        ))
        .unwrap(),
    )
    .unwrap();
    file["data"]["accounts"][0]["allocation"] = json!({ "stocks": 50, "bonds": 25, "cash": 5 });
    file["data"].as_object_mut().unwrap().remove("debts");
    mem.files
        .borrow_mut()
        .insert("fil_gap".into(), file.to_string());
    let preview = sf
        .action(&c, "financial_import_read", &json!({ "file": "fil_gap" }))
        .unwrap()
        .unwrap();
    is_view(&preview);
    let text = preview.to_string();
    assert!(text.contains("Not read, and left out"), "{text}");
    assert!(
        text.contains("Not in the file, so left empty: Debts"),
        "{text}"
    );
    sf.action(&c, "financial_import_save", &json!({ "file": "fil_gap" }))
        .unwrap();
    let saved = sf.latest_financial().unwrap().unwrap();
    assert!(
        saved.file.data.accounts.is_none(),
        "the refused section is not saved"
    );
    assert!(saved.file.data.goals.is_some());
}

#[test]
fn invalid_imports_are_refused_with_a_safe_message() {
    let mem = Mem::default();
    let sf = financial(&mem);
    let c = cx("m_parent1", "h_home1", "standard");
    let good = |name: &str| {
        std::fs::read_to_string(format!(
            "{}/../../schemas/examples/summary-file/{name}",
            env!("CARGO_MANIFEST_DIR")
        ))
        .unwrap()
    };
    let cases = [
        good("invalid-financial-name-field.json"),
        good("invalid-financial-account-number.json"),
        good("valid-health.json"),
        r#"{"format":"family-assistant/summary","kind":"financial","version":1,"as_of":"2026-12-01","scope":"household","owner":"h_home1","source":"import","members":["m_parent1"],"data":{"household":{"filing_status":"single","state":"TX"},"people":[{"member":"m_parent1","birth_year":1980}],"goals":[{"label":"mail jane.doe@example.com","target_year":2030}]}}"#.to_owned(),
        r#"{"format":"family-assistant/summary","kind":"financial","version":1,"as_of":"2026-12-01","scope":"household","owner":"h_other","source":"import","members":["m_parent1"],"data":{}}"#.to_owned(),
        "this is not json at all, name Jane Doe".to_owned(),
    ];
    for (i, text) in cases.into_iter().enumerate() {
        let id = format!("fil_bad{i}");
        mem.files.borrow_mut().insert(id.clone(), text);
        let r = sf
            .action(
                &c,
                "financial_import_read",
                &json!({ "file": { "id": id } }),
            )
            .unwrap()
            .unwrap();
        is_view(&r);
        let shown = r.to_string();
        assert!(shown.contains("Nothing was saved"), "case {i}: {shown}");
        assert!(
            !shown.contains("Sample Person")
                && !shown.contains("Jane")
                && !shown.contains("000000000000")
                && !shown.contains("example.com"),
            "case {i}"
        );
        assert!(find(&r, "button").is_some_and(|b| b["label"] == "Choose another file"));
        assert!(
            mem.deleted_files.borrow().contains(&id),
            "refused upload is deleted"
        );
        // Saving a refused file saves nothing either.
        let again = sf
            .action(&c, "financial_import_save", &json!({ "file": id }))
            .unwrap()
            .unwrap();
        assert!(again.to_string().contains("Nothing was saved"));
    }
    assert!(sf.list().unwrap().is_empty());
    // A bad file id is an error that names nothing.
    let err = sf
        .action(&c, "financial_import_read", &json!({ "file": "../x" }))
        .unwrap_err();
    assert_eq!(err, Error::invalid("a file is needed"));
}

#[test]
fn manual_edit_changes_one_part_and_makes_a_new_version() {
    let mem = Mem::default();
    let sf = health(&mem);
    let c = cx("m_grandparent1", "m_grandparent1", "senior");
    let none = sf.render(&c, "health_edit", &json!({})).unwrap().unwrap();
    is_view(&none);
    sf.action(&c, "health_finish", &health_answers()).unwrap();
    let page = sf.render(&c, "health_edit", &json!({})).unwrap().unwrap();
    is_view(&page);
    let sleep = page["children"]
        .as_array()
        .unwrap()
        .iter()
        .find(|c| c["title"] == "Sleep")
        .unwrap();
    assert_eq!(sleep["children"][0]["fields"][0]["value"], 6.5);
    let r = sf
        .action(
            &c,
            "health_edit_save",
            &json!({ "step": "sleep", "sleep_hours": 7.5, "sleep_quality": "good" }),
        )
        .unwrap()
        .unwrap();
    assert_eq!(r["message"], "Saved as version 2.");
    let v2 = sf.latest_health().unwrap().unwrap();
    assert_eq!(v2.file.source, Source::Manual);
    assert_eq!(
        v2.file.data.sleep.as_ref().unwrap().typical_hours,
        Some(7.5)
    );
    assert_eq!(
        v2.file
            .data
            .activity
            .as_ref()
            .unwrap()
            .active_minutes_per_week,
        Some(90)
    );
    assert_eq!(
        sf.get_health(1)
            .unwrap()
            .unwrap()
            .file
            .data
            .sleep
            .as_ref()
            .unwrap()
            .typical_hours,
        Some(6.5)
    );
}

#[test]
fn rules_beyond_the_schema() {
    let mem = Mem::default();
    let sf = financial(&mem);
    let c = cx("m_parent1", "h_home1", "standard");
    sf.action(&c, "financial_finish", &financial_answers())
        .unwrap();
    let SummaryFile::Financial(mut f) = sf.latest().unwrap().unwrap().file else {
        panic!()
    };
    assert!(
        SummaryFile::Financial(f.clone())
            .validate_for("h_home1", "2026-12-08")
            .is_empty()
    );
    // Owner must be the call's subject.
    assert!(
        !SummaryFile::Financial(f.clone())
            .validate_for("h_other", "2026-12-08")
            .is_empty()
    );
    // Allocation sums to 100.
    f.data.accounts.as_mut().unwrap()[0]
        .allocation
        .as_mut()
        .unwrap()
        .cash = 6;
    assert!(!SummaryFile::Financial(f.clone()).validate().is_empty());
    assert!(sf.save(&c, &SummaryFile::Financial(f.clone())).is_err());
    f.data.accounts.as_mut().unwrap()[0]
        .allocation
        .as_mut()
        .unwrap()
        .cash = 5;
    // Members by id; a name is refused.
    f.members[0] = "Jane".into();
    assert!(!SummaryFile::Financial(f.clone()).validate().is_empty());
    f.members[0] = "m_parent1".into();
    // Free text with a long number.
    f.data.goals.as_mut().unwrap()[0].label = "Pay off 123456789012".into();
    assert!(!SummaryFile::Financial(f.clone()).validate().is_empty());
    f.data.goals.as_mut().unwrap()[0].label = "Retire at 65".into();
    // Scope matches kind.
    f.scope = Scope::Member;
    assert!(!SummaryFile::Financial(f.clone()).validate().is_empty());
    f.scope = Scope::Household;
    // Strict parsing refuses unknown fields.
    let mut v = SummaryFile::Financial(f).to_value();
    v["data"]["people"][0]["name"] = json!("Someone");
    assert!(SummaryFile::from_value(&v).is_none());
    // Health member scope.
    let hf = SummaryFile::Health(Envelope::new(
        Kind::Health,
        "2026-12-01",
        "h_home1",
        Source::Manual,
        vec!["m_a".into()],
        health::Health {
            member: "m_a".into(),
            birth_year: None,
            activity: None,
            sleep: None,
            nutrition: None,
            measures: None,
            limitations: None,
            routine_care: None,
            goals: None,
            preferences: None,
        },
    ));
    assert!(!hf.validate().is_empty());
}

#[test]
fn other_names_fall_through() {
    let mem = Mem::default();
    let sf = health(&mem);
    let c = cx("m_a", "m_a", "standard");
    assert!(sf.render(&c, "home", &json!({})).unwrap().is_none());
    assert!(
        sf.render(&c, "financial_interview", &json!({}))
            .unwrap()
            .is_none()
    );
    assert!(sf.action(&c, "add_note", &json!({})).unwrap().is_none());
    assert_eq!(sf.view_ids().len(), 5);
    // A household subject cannot own a health file.
    assert!(
        sf.render(
            &cx("m_a", "h_home1", "standard"),
            "health_interview",
            &json!({})
        )
        .is_err()
    );
}
