//! Tasks (WP-2.5): rules, approval, recurrence, visibility, events and reminders.

use fa_core::{HouseholdId, MemberId, Mode, Role, TaskId};
use fa_store::{NewMember, TaskState};
use serde_json::{Value, json};

use super::*;

const MOM: &str = "m_mom";
const DAD: &str = "m_dad";
const KID: &str = "m_kid";
const GRAN: &str = "m_gran";
const STRANGER: &str = "m_stranger";
const NOW: &str = "2027-01-04T10:00:00Z";

fn mid(s: &str) -> MemberId {
    MemberId::parse(s).unwrap()
}

struct World {
    rig: Rig,
    tasks: Tasks,
}

fn new_member(id: &str, role: Role) -> NewMember {
    NewMember {
        id: mid(id),
        name: id.to_owned(),
        role,
        mode: Mode::Standard,
        birth_year: None,
        email: None,
    }
}

/// Mom and dad (adults) and the kid share a household; mom guards the kid;
/// gran lives elsewhere and guards nobody; the stranger is unrelated.
async fn world() -> World {
    let rig = Rig::new(chrono_tz::America::New_York, NOW).await;
    let store = rig.store.clone();
    let home = HouseholdId::parse("h_home").unwrap();
    store
        .households()
        .insert(&home, "Home", t(NOW))
        .await
        .unwrap();
    for (id, role, in_home) in [
        (MOM, Role::Adult, true),
        (DAD, Role::Adult, true),
        (KID, Role::Child, true),
        (GRAN, Role::Adult, false),
        (STRANGER, Role::Adult, false),
    ] {
        store
            .members()
            .insert(new_member(id, role), t(NOW))
            .await
            .unwrap();
        if in_home {
            store
                .households()
                .add_member(&home, &mid(id), t(NOW))
                .await
                .unwrap();
        }
    }
    store
        .relations()
        .link_guardian(&mid(MOM), &mid(KID), t(NOW))
        .await
        .unwrap();
    // The test plugin is on for everyone: a plugin's tasks show only then.
    let plugin = fa_core::PluginId::parse("car-care").unwrap();
    store
        .enablement()
        .make_available(&plugin, &mid(MOM), t(NOW))
        .await
        .unwrap();
    for id in [MOM, DAD, KID, GRAN, STRANGER, "h_home"] {
        store
            .enablement()
            .enable(&plugin, &Subject::parse(id).unwrap(), &mid(MOM), t(NOW))
            .await
            .unwrap();
    }
    let tasks = Tasks::new(store, chrono_tz::America::New_York);
    tasks.attach_bus(rig.bus.clone());
    World { rig, tasks }
}

fn src<'a>(owner: &'a Subject, actor: Option<&'a MemberId>, max: DataClass) -> Source<'a> {
    Source {
        source: "car-care",
        owner,
        actor,
        max_class: max,
    }
}

fn input(r: &str) -> Value {
    json!({ "source_ref": r, "title": "Rotate tires", "data_class": "personal", "due": "2027-01-10" })
}

async fn get(w: &World, id: &TaskId) -> fa_store::Task {
    w.rig.store.tasks().get(id).await.unwrap().unwrap()
}

#[tokio::test]
async fn upsert_is_idempotent_by_source_ref() {
    let w = world().await;
    let owner = Subject::parse(MOM).unwrap();
    let s = src(&owner, None, DataClass::Personal);
    let a = w
        .tasks
        .plugin_upsert(&s, &input("v1"), t(NOW))
        .await
        .unwrap();
    let b = w
        .tasks
        .plugin_upsert(&s, &input("v1"), t(NOW))
        .await
        .unwrap();
    assert_eq!(a, b);
    // A changed title updates in place.
    let mut changed = input("v1");
    changed["title"] = json!("Rotate and balance tires");
    let c = w.tasks.plugin_upsert(&s, &changed, t(NOW)).await.unwrap();
    assert_eq!(a, c);
    let rows = w.tasks.plugin_list(&s, &json!({})).await.unwrap();
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0]["title"], "Rotate and balance tires");
    fa_contract::validate(fa_contract::Schema::Task, &rows[0]).unwrap();
    // Another ref, another task; another subject, its own task.
    w.tasks
        .plugin_upsert(&s, &input("v2"), t(NOW))
        .await
        .unwrap();
    let dad = Subject::parse(DAD).unwrap();
    let sd = src(&dad, None, DataClass::Personal);
    let d = w
        .tasks
        .plugin_upsert(&sd, &input("v1"), t(NOW))
        .await
        .unwrap();
    assert_ne!(a, d);
    assert_eq!(w.tasks.plugin_list(&s, &json!({})).await.unwrap().len(), 2);
    // A filter narrows the list.
    let only = w
        .tasks
        .plugin_list(
            &s,
            &json!({ "where": [{ "field": "source_ref", "op": "eq", "value": "v2" }] }),
        )
        .await
        .unwrap();
    assert_eq!(only.len(), 1);
}

#[tokio::test]
async fn changed_due_reopens_a_done_task_but_same_input_does_not() {
    let w = world().await;
    let owner = Subject::parse(MOM).unwrap();
    let s = src(&owner, None, DataClass::Personal);
    let id = w
        .tasks
        .plugin_upsert(&s, &input("v1"), t(NOW))
        .await
        .unwrap();
    w.tasks
        .plugin_complete(&s, id.as_str(), t(NOW))
        .await
        .unwrap();
    w.tasks
        .plugin_upsert(&s, &input("v1"), t(NOW))
        .await
        .unwrap();
    assert_eq!(get(&w, &id).await.state, TaskState::Done);
    let mut moved = input("v1");
    moved["due"] = json!("2027-06-01");
    w.tasks.plugin_upsert(&s, &moved, t(NOW)).await.unwrap();
    assert_eq!(get(&w, &id).await.state, TaskState::Open);
}

#[tokio::test]
async fn data_class_ceiling_and_bad_input() {
    let w = world().await;
    let owner = Subject::parse(MOM).unwrap();
    let s = src(&owner, None, DataClass::Personal);
    let mut sensitive = input("h1");
    sensitive["data_class"] = json!("sensitive");
    assert!(matches!(
        w.tasks.plugin_upsert(&s, &sensitive, t(NOW)).await,
        Err(TaskError::Denied(_))
    ));
    for bad in [
        json!({ "source_ref": "x", "title": "t" }),
        json!({ "source_ref": "x", "title": "t", "data_class": "personal", "recurrence": "hourly" }),
        json!({ "source_ref": "x", "title": "t", "data_class": "personal", "due": "tomorrow" }),
        json!({ "source_ref": "x", "title": "t", "data_class": "personal", "assignee": "m_nobody" }),
    ] {
        assert!(
            matches!(
                w.tasks.plugin_upsert(&s, &bad, t(NOW)).await,
                Err(TaskError::Invalid(_))
            ),
            "{bad}"
        );
    }
    // A household's task needs an assignee.
    let home = Subject::parse("h_home").unwrap();
    let sh = src(&home, None, DataClass::Personal);
    assert!(matches!(
        w.tasks.plugin_upsert(&sh, &input("h"), t(NOW)).await,
        Err(TaskError::Invalid(_))
    ));
    let mut with = input("h");
    with["assignee"] = json!(DAD);
    let id = w.tasks.plugin_upsert(&sh, &with, t(NOW)).await.unwrap();
    assert_eq!(get(&w, &id).await.state, TaskState::Open);
}

#[tokio::test]
async fn sensitive_title_is_sealed_and_has_a_safe_public_title() {
    let w = world().await;
    let owner = Subject::parse(MOM).unwrap();
    let s = src(&owner, None, DataClass::Sensitive);
    let mut with_public = json!({ "source_ref": "bp", "title": "Blood pressure check: 150/95", "data_class": "sensitive", "public_title": "Health reminder" });
    let id = w
        .tasks
        .plugin_upsert(&s, &with_public, t(NOW))
        .await
        .unwrap();
    let (plain, sealed) = w
        .rig
        .store
        .tasks()
        .stored_title(&id)
        .await
        .unwrap()
        .unwrap();
    assert!(plain.is_none());
    let sealed = sealed.unwrap();
    assert!(!String::from_utf8_lossy(&sealed).contains("150/95"));
    let task = get(&w, &id).await;
    assert_eq!(task.title, "Blood pressure check: 150/95");
    assert_eq!(outward_title(&task), "Health reminder");
    assert_eq!(title_for(&task, true), "Blood pressure check: 150/95");
    assert_eq!(title_for(&task, false), "Health reminder");

    // No public title: the generic one.
    with_public.as_object_mut().unwrap().remove("public_title");
    with_public["source_ref"] = json!("bp2");
    let id2 = w
        .tasks
        .plugin_upsert(&s, &with_public, t(NOW))
        .await
        .unwrap();
    assert_eq!(outward_title(&get(&w, &id2).await), GENERIC_TITLE);

    // A personal task keeps its title in the clear column.
    let pid = w
        .tasks
        .plugin_upsert(&s, &input("p"), t(NOW))
        .await
        .unwrap();
    let (plain, sealed) = w
        .rig
        .store
        .tasks()
        .stored_title(&pid)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(plain.as_deref(), Some("Rotate tires"));
    assert!(sealed.is_none());
}

#[tokio::test]
async fn assignment_inside_household_is_direct_outside_is_a_request() {
    let w = world().await;
    let owner = Subject::parse(MOM).unwrap();
    // The subject and their housemates: direct.
    for (who, r) in [(MOM, "a"), (DAD, "b"), (KID, "c")] {
        let mut i = input(r);
        i["assignee"] = json!(who);
        let id = w
            .tasks
            .plugin_upsert(&src(&owner, None, DataClass::Personal), &i, t(NOW))
            .await
            .unwrap();
        assert_eq!(get(&w, &id).await.state, TaskState::Open, "{who}");
    }
    // Outside the household: a request.
    let mut i = input("d");
    i["assignee"] = json!(GRAN);
    let id = w
        .tasks
        .plugin_upsert(
            &src(&owner, Some(&mid(MOM)), DataClass::Personal),
            &i,
            t(NOW),
        )
        .await
        .unwrap();
    let task = get(&w, &id).await;
    assert_eq!(task.state, TaskState::Requested);
    assert_eq!(task.requester, Some(mid(MOM)));
    // A household subject: outsiders are requests.
    let home = Subject::parse("h_home").unwrap();
    let mut i = input("e");
    i["assignee"] = json!(STRANGER);
    let id = w
        .tasks
        .plugin_upsert(&src(&home, None, DataClass::Personal), &i, t(NOW))
        .await
        .unwrap();
    assert_eq!(get(&w, &id).await.state, TaskState::Requested);
}

#[tokio::test]
async fn guardian_may_assign_outside_the_household() {
    let w = world().await;
    let mut nephew = new_member("m_nephew", Role::Child);
    nephew.mode = Mode::Kid;
    w.rig.store.members().insert(nephew, t(NOW)).await.unwrap();
    w.rig
        .store
        .relations()
        .link_guardian(&mid(GRAN), &mid("m_nephew"), t(NOW))
        .await
        .unwrap();
    let mut i = input("n");
    i["assignee"] = json!("m_nephew");
    let owner = Subject::parse(MOM).unwrap();
    // Gran acts: she is the nephew's guardian, so it is direct.
    let direct = w
        .tasks
        .plugin_upsert(
            &src(&owner, Some(&mid(GRAN)), DataClass::Personal),
            &i,
            t(NOW),
        )
        .await
        .unwrap();
    assert_eq!(get(&w, &direct).await.state, TaskState::Open);
    // Mom acts: not his guardian, so it is a request.
    i["source_ref"] = json!("n2");
    let asked = w
        .tasks
        .plugin_upsert(
            &src(&owner, Some(&mid(MOM)), DataClass::Personal),
            &i,
            t(NOW),
        )
        .await
        .unwrap();
    assert_eq!(get(&w, &asked).await.state, TaskState::Requested);
}

#[tokio::test]
async fn request_is_accepted_or_declined_by_the_assignee_only() {
    let w = world().await;
    let mom = mid(MOM);
    let t1 = w
        .tasks
        .create_plain(
            &mom,
            &json!({ "title": "Water the plants", "assignee": GRAN }),
            t(NOW),
        )
        .await
        .unwrap();
    assert_eq!(t1.state, TaskState::Requested);
    let gran = mid(GRAN);
    let id = t1.id.as_str();
    assert!(matches!(
        w.tasks.accept(&mom, id, t(NOW)).await,
        Err(TaskError::Denied(_))
    ));
    assert!(matches!(
        w.tasks.accept(&mid(STRANGER), id, t(NOW)).await,
        Err(TaskError::NotFound)
    ));
    // A requested task cannot be completed first.
    assert!(matches!(
        w.tasks.complete(&gran, id, t(NOW)).await,
        Err(TaskError::WrongState)
    ));
    let today = w.tasks.today_list(&gran, t(NOW)).await.unwrap();
    assert_eq!(today.requests.len(), 1);
    let accepted = w.tasks.accept(&gran, id, t(NOW)).await.unwrap();
    assert_eq!(accepted.state, TaskState::Open);
    assert!(matches!(
        w.tasks.accept(&gran, id, t(NOW)).await,
        Err(TaskError::WrongState)
    ));

    let t2 = w
        .tasks
        .create_plain(
            &mom,
            &json!({ "title": "Mow the lawn", "assignee": GRAN }),
            t(NOW),
        )
        .await
        .unwrap();
    let declined = w
        .tasks
        .decline(&gran, t2.id.as_str(), t(NOW))
        .await
        .unwrap();
    assert_eq!(declined.state, TaskState::Declined);
    // The requester still sees what they made.
    assert!(w.tasks.get(&mom, t2.id.as_str()).await.is_ok());
}

#[tokio::test]
async fn approver_flow() {
    let w = world().await;
    let (mom, kid) = (mid(MOM), mid(KID));
    let created = w
        .tasks
        .create_plain(
            &mom,
            &json!({ "title": "Clean your room", "assignee": KID, "approver": MOM, "due": "2027-01-04" }),
            t(NOW),
        )
        .await
        .unwrap();
    let id = created.id.as_str();
    assert_eq!(created.state, TaskState::Open);
    // Dad cannot even see it.
    assert!(matches!(
        w.tasks.complete(&mid(DAD), id, t(NOW)).await,
        Err(TaskError::NotFound)
    ));
    let waiting = w.tasks.complete(&kid, id, t(NOW)).await.unwrap();
    assert_eq!(waiting.state, TaskState::AwaitingApproval);
    // The kid cannot approve their own task.
    assert!(matches!(
        w.tasks.approve(&kid, id, t(NOW)).await,
        Err(TaskError::Denied(_))
    ));
    let list = w.tasks.today_list(&mom, t(NOW)).await.unwrap();
    assert_eq!(list.approvals.len(), 1);
    // Send back, the kid completes again, mom approves.
    let back = w.tasks.send_back(&mom, id, t(NOW)).await.unwrap();
    assert_eq!(back.state, TaskState::Open);
    assert!(back.completed_at.is_none());
    w.tasks.complete(&kid, id, t(NOW)).await.unwrap();
    let done = w.tasks.approve(&mom, id, t(NOW)).await.unwrap();
    assert_eq!(done.state, TaskState::Done);
    assert!(matches!(
        w.tasks.approve(&mom, id, t(NOW)).await,
        Err(TaskError::WrongState)
    ));
    // Without an approver, completing finishes it.
    let plain = w
        .tasks
        .create_plain(&kid, &json!({ "title": "Read" }), t(NOW))
        .await
        .unwrap();
    let finished = w
        .tasks
        .complete(&kid, plain.id.as_str(), t(NOW))
        .await
        .unwrap();
    assert_eq!(finished.state, TaskState::Done);
}

#[tokio::test]
async fn an_arbitrary_member_cannot_be_named_approver() {
    let w = world().await;
    let r = w
        .tasks
        .create_plain(
            &mid(MOM),
            &json!({ "title": "x", "approver": STRANGER }),
            t(NOW),
        )
        .await;
    assert!(matches!(r, Err(TaskError::Invalid(_))));
}

#[tokio::test]
async fn recurring_task_creates_the_next_occurrence_on_completion() {
    let w = world().await;
    let owner = Subject::parse(MOM).unwrap();
    let s = src(&owner, None, DataClass::Personal);
    let mut i = input("rent");
    i["due"] = json!("2027-01-31");
    i["recurrence"] = json!("monthly");
    let first = w.tasks.plugin_upsert(&s, &i, t(NOW)).await.unwrap();
    w.tasks
        .plugin_complete(&s, first.as_str(), t("2027-01-31T15:00:00Z"))
        .await
        .unwrap();
    let rows = w
        .tasks
        .plugin_list(&s, &json!({ "order_by": [{ "field": "due" }] }))
        .await
        .unwrap();
    assert_eq!(rows.len(), 2);
    assert_eq!(
        (rows[0]["state"].as_str(), rows[0]["due"].as_str()),
        (Some("done"), Some("2027-01-31"))
    );
    assert_eq!(
        (rows[1]["state"].as_str(), rows[1]["due"].as_str()),
        (Some("open"), Some("2027-02-28"))
    );
    // Upserting the original again finds the newest occurrence (a different id).
    let again = w.tasks.plugin_upsert(&s, &i, t(NOW)).await.unwrap();
    assert_ne!(again, first);
    // Completing the second brings March back to the 31st.
    w.tasks
        .plugin_complete(&s, again.as_str(), t("2027-02-28T15:00:00Z"))
        .await
        .unwrap();
    let rows = w
        .tasks
        .plugin_list(
            &s,
            &json!({ "where": [{ "field": "state", "op": "eq", "value": "open" }] }),
        )
        .await
        .unwrap();
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0]["due"], "2027-03-31");
}

#[tokio::test]
async fn recurring_with_approval_advances_only_after_approval() {
    let w = world().await;
    let (mom, kid) = (mid(MOM), mid(KID));
    let t1 = w
        .tasks
        .create_plain(
            &mom,
            &json!({ "title": "Practice piano", "assignee": KID, "approver": MOM, "due": "2027-01-04", "recurrence": "daily" }),
            t(NOW),
        )
        .await
        .unwrap();
    w.tasks
        .complete(&kid, t1.id.as_str(), t(NOW))
        .await
        .unwrap();
    let open = w
        .tasks
        .list(&kid, Scope::Mine, Bucket::Upcoming, t(NOW))
        .await
        .unwrap();
    assert_eq!(open.len(), 1);
    assert_eq!(open[0].state, TaskState::AwaitingApproval);
    w.tasks.approve(&mom, t1.id.as_str(), t(NOW)).await.unwrap();
    let open = w
        .tasks
        .list(&kid, Scope::Mine, Bucket::Upcoming, t(NOW))
        .await
        .unwrap();
    assert_eq!(open.len(), 1);
    assert_eq!(open[0].state, TaskState::Open);
    assert_eq!(open[0].due.as_deref(), Some("2027-01-05"));
    assert_eq!(open[0].approver, Some(mom));
    let today = w.tasks.today_list(&kid, t(NOW)).await.unwrap();
    assert_eq!((today.done_today, today.streak_days), (1, 1));
}

#[tokio::test]
async fn visibility_is_assignee_approver_guardian_and_creator_only() {
    let w = world().await;
    let t1 = w
        .tasks
        .create_plain(&mid(KID), &json!({ "title": "Homework" }), t(NOW))
        .await
        .unwrap();
    let id = t1.id.as_str();
    // The kid, and the kid's guardian, see it. Dad (a housemate) and strangers do not.
    assert!(w.tasks.get(&mid(KID), id).await.is_ok());
    assert!(w.tasks.get(&mid(MOM), id).await.is_ok());
    for other in [DAD, GRAN, STRANGER] {
        assert!(
            matches!(w.tasks.get(&mid(other), id).await, Err(TaskError::NotFound)),
            "{other}"
        );
        assert!(matches!(
            w.tasks.complete(&mid(other), id, t(NOW)).await,
            Err(TaskError::NotFound)
        ));
    }
    let kids = w
        .tasks
        .list(&mid(MOM), Scope::Children, Bucket::Upcoming, t(NOW))
        .await
        .unwrap();
    assert_eq!(kids.len(), 1);
    assert!(
        w.tasks
            .list(&mid(DAD), Scope::Children, Bucket::Upcoming, t(NOW))
            .await
            .unwrap()
            .is_empty()
    );
    // The guardian may complete for the child; only the creator deletes.
    assert!(matches!(
        w.tasks.delete_plain(&mid(MOM), id).await,
        Err(TaskError::Denied(_))
    ));
    w.tasks.complete(&mid(MOM), id, t(NOW)).await.unwrap();
    w.tasks.delete_plain(&mid(KID), id).await.unwrap();
    assert!(matches!(
        w.tasks.get(&mid(KID), id).await,
        Err(TaskError::NotFound)
    ));
}

#[tokio::test]
async fn today_list_buckets_in_the_family_time_zone() {
    let w = world().await;
    let mom = mid(MOM);
    // 2027-01-05T03:00Z is still the 4th in New York.
    let now = t("2027-01-05T03:00:00Z");
    for (title, due) in [
        ("overdue", Some("2027-01-02")),
        ("today", Some("2027-01-04")),
        ("late tonight", Some("2027-01-05T02:00:00Z")),
        ("tomorrow", Some("2027-01-05")),
        ("someday", None),
    ] {
        let mut body = json!({ "title": title });
        if let Some(d) = due {
            body["due"] = json!(d);
        }
        w.tasks.create_plain(&mom, &body, now).await.unwrap();
    }
    let today = w
        .tasks
        .list(&mom, Scope::Mine, Bucket::Today, now)
        .await
        .unwrap();
    let titles: Vec<_> = today.iter().map(|t| t.title.as_str()).collect();
    assert_eq!(titles, ["overdue", "today", "late tonight"]);
    let upcoming = w
        .tasks
        .list(&mom, Scope::Mine, Bucket::Upcoming, now)
        .await
        .unwrap();
    let titles: Vec<_> = upcoming.iter().map(|t| t.title.as_str()).collect();
    assert_eq!(titles, ["tomorrow", "someday"]);
}

#[tokio::test]
async fn plain_task_edit_and_delete() {
    let w = world().await;
    let mom = mid(MOM);
    let t1 = w
        .tasks
        .create_plain(
            &mom,
            &json!({ "title": "Call the plumber", "due": "2027-01-06" }),
            t(NOW),
        )
        .await
        .unwrap();
    let id = t1.id.as_str();
    let edited = w
        .tasks
        .update_plain(
            &mom,
            id,
            &json!({ "title": "Call the plumber again", "due": null }),
            t(NOW),
        )
        .await
        .unwrap();
    assert_eq!(edited.id, t1.id);
    assert_eq!(edited.title, "Call the plumber again");
    assert!(edited.due.is_none());
    assert!(matches!(
        w.tasks
            .update_plain(&mom, id, &json!({ "assignee": DAD }), t(NOW))
            .await,
        Err(TaskError::Invalid(_))
    ));
    w.tasks.delete_plain(&mom, id).await.unwrap();
    assert!(matches!(
        w.tasks.get(&mom, id).await,
        Err(TaskError::NotFound)
    ));
    // A plugin's task is not a plain task.
    let owner = Subject::parse(MOM).unwrap();
    let pid = w
        .tasks
        .plugin_upsert(&src(&owner, None, DataClass::Personal), &input("x"), t(NOW))
        .await
        .unwrap();
    assert!(matches!(
        w.tasks
            .update_plain(&mom, pid.as_str(), &json!({ "title": "y" }), t(NOW))
            .await,
        Err(TaskError::Denied(_))
    ));
}

#[tokio::test]
async fn events_carry_ids_never_titles_and_go_only_to_the_tasks_plugin() {
    let w = world().await;
    let topics = [
        "task.created",
        "task.completed",
        "task.awaiting-approval",
        "task.approved",
        "task.requested",
    ];
    w.rig.set_plugins(vec![
        manifest("car-care", &topics, None, "sensitive"),
        manifest("watcher", &topics, None, "personal"),
    ]);
    let mom = mid(MOM);
    let owner = Subject::parse(MOM).unwrap();
    // A plugin's task: its events go to that plugin.
    let s = src(&owner, None, DataClass::Sensitive);
    let own = w
        .tasks
        .plugin_upsert(
            &s,
            &json!({ "source_ref": "c1", "title": "Colonoscopy prep", "public_title": "Appointment", "data_class": "sensitive" }),
            t(NOW),
        )
        .await
        .unwrap();
    w.tasks
        .plugin_complete(&s, own.as_str(), t(NOW))
        .await
        .unwrap();
    // Plain tasks: their events go to no plugin.
    let t1 = w
        .tasks
        .create_plain(
            &mom,
            &json!({ "title": "Colonoscopy prep", "data_class": "sensitive", "assignee": KID, "approver": MOM }),
            t(NOW),
        )
        .await
        .unwrap();
    w.tasks
        .complete(&mid(KID), t1.id.as_str(), t(NOW))
        .await
        .unwrap();
    w.tasks.approve(&mom, t1.id.as_str(), t(NOW)).await.unwrap();
    w.rig.bus.process_due().await.unwrap();
    let delivered = w.rig.delivered();
    // Events at the same instant have no fixed order.
    let mut to_car_care: Vec<&str> = delivered
        .iter()
        .filter(|d| d.0 == "car-care")
        .map(|d| d.1.as_str())
        .collect();
    to_car_care.sort_unstable();
    assert_eq!(
        to_car_care,
        ["task.completed", "task.created"],
        "{delivered:?}"
    );
    assert!(delivered.iter().all(|d| d.0 == "car-care"), "{delivered:?}");
    let payloads = w.rig.fakes.payloads.lock().unwrap().clone();
    let text = serde_json::to_string(&payloads).unwrap();
    assert!(!text.contains("Colonoscopy"), "{text}");
    assert!(!text.contains("Appointment"), "{text}");
    assert!(text.contains(own.as_str()));
}

#[derive(Default)]
struct Spy(Mutex<Vec<TaskReminder>>);

impl TaskReminders for Spy {
    fn remind<'a>(&'a self, r: &'a TaskReminder) -> BoxFuture<'a, ()> {
        self.0.lock().unwrap().push(r.clone());
        Box::pin(std::future::ready(()))
    }
}

#[tokio::test]
async fn reminders_use_the_outward_title_and_go_out_once() {
    let w = world().await;
    let spy = Arc::new(Spy::default());
    w.tasks.set_reminders(spy.clone());
    let mom = mid(MOM);
    w.tasks
        .create_plain(
            &mom,
            &json!({ "title": "Therapy at 3", "data_class": "sensitive", "public_title": "Appointment", "due": "2027-01-04T15:00:00-05:00" }),
            t(NOW),
        )
        .await
        .unwrap();
    w.tasks
        .create_plain(
            &mom,
            &json!({ "title": "Later", "due": "2027-02-01" }),
            t(NOW),
        )
        .await
        .unwrap();
    // Not yet due (10:00 UTC is 05:00 in New York).
    assert_eq!(w.tasks.remind_due(t(NOW)).await.unwrap(), 0);
    assert_eq!(
        w.tasks.remind_due(t("2027-01-04T20:00:00Z")).await.unwrap(),
        1
    );
    assert_eq!(
        w.tasks.remind_due(t("2027-01-04T21:00:00Z")).await.unwrap(),
        0
    );
    let sent = spy.0.lock().unwrap().clone();
    assert_eq!(sent.len(), 1);
    assert_eq!(sent[0].title, "Appointment");
    assert_eq!(sent[0].kind, ReminderKind::Due);
    assert_eq!(sent[0].member, mom);
    // A request tells the assignee at once.
    w.tasks
        .create_plain(
            &mom,
            &json!({ "title": "Ask gran", "assignee": GRAN }),
            t(NOW),
        )
        .await
        .unwrap();
    let sent = spy.0.lock().unwrap().clone();
    assert_eq!(sent.last().unwrap().kind, ReminderKind::Request);
    assert_eq!(sent.last().unwrap().member, mid(GRAN));
}

#[tokio::test]
async fn date_only_reminders_fire_at_eight_family_time_across_dst() {
    let w = world().await;
    let spy = Arc::new(Spy::default());
    w.tasks.set_reminders(spy.clone());
    let mom = mid(MOM);
    // New York: EST (UTC-5) before 14 March 2027, EDT (UTC-4) from that day.
    for (title, due) in [("Winter", "2027-01-10"), ("Spring", "2027-03-14")] {
        w.tasks
            .create_plain(&mom, &json!({ "title": title, "due": due }), t(NOW))
            .await
            .unwrap();
    }
    // Midnight and before 08:00 stay quiet; 08:00 EST is 13:00Z.
    assert_eq!(
        w.tasks.remind_due(t("2027-01-10T05:00:00Z")).await.unwrap(),
        0
    );
    assert_eq!(
        w.tasks.remind_due(t("2027-01-10T12:59:00Z")).await.unwrap(),
        0
    );
    assert_eq!(
        w.tasks.remind_due(t("2027-01-10T13:00:00Z")).await.unwrap(),
        1
    );
    // The DST day: 08:00 EDT is 12:00Z, so 12:00Z fires and 11:59Z does not.
    assert_eq!(
        w.tasks.remind_due(t("2027-03-14T11:59:00Z")).await.unwrap(),
        0
    );
    assert_eq!(
        w.tasks.remind_due(t("2027-03-14T12:00:00Z")).await.unwrap(),
        1
    );
    assert_eq!(spy.0.lock().unwrap().len(), 2);
}
