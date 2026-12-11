//! The decision function on its own, over an in-memory store. The routed
//! outcome of every pairing is in `tests/consent.rs`.

use fa_core::{HouseholdId, MemberId, Mode};
use fa_store::{MasterKey, NewDelegation, NewMember};

use super::*;

fn now() -> fa_core::Timestamp {
    chrono::DateTime::parse_from_rfc3339("2027-01-04T05:00:00Z").unwrap()
}

fn mid(id: &str) -> MemberId {
    MemberId::parse(id).unwrap()
}

fn sub(id: &str) -> Subject {
    Subject::parse(id).unwrap()
}

fn manifest(id: &str, family: &str, scope: &str) -> Manifest {
    Manifest::from_toml(&format!(
        r#"
id = "{id}"
contract = "0.1"
name = "{id}"
version = "1.0.0"
family = "{family}"
archetypes = ["tracker"]
audience = "everyone"
scope = "{scope}"
description = "Test."

[permissions]
services = ["store"]
data_class_max = "personal"

[[views]]
id = "home"
title = "Home"
"#
    ))
    .unwrap()
}

struct Family {
    store: Store,
    general: Manifest,
    health: Manifest,
    money: Manifest,
    home: Manifest,
}

impl Family {
    async fn member(&self, id: &str) -> Member {
        self.store.members().get(&mid(id)).await.unwrap().unwrap()
    }

    async fn level(&self, viewer: &str, subject: &str, m: &Manifest) -> Access {
        level(&self.store, &self.member(viewer).await, &sub(subject), m)
            .await
            .unwrap()
    }

    async fn grant(&self, owner: &str, m: &Manifest, audience: &str, l: ConsentLevel) {
        self.store
            .consent()
            .set(
                &sub(owner),
                &m.id,
                &Audience::parse(audience).unwrap(),
                l,
                &mid("m_mom"),
                now(),
            )
            .await
            .unwrap();
    }
}

/// Parents and child in `h_home`, grandparents in `h_gran`; everything on
/// wherever it may be.
async fn family() -> Family {
    let store = Store::open_in_memory(&MasterKey::from_bytes([2; 32]))
        .await
        .unwrap();
    for (id, role) in [
        ("m_mom", Role::Adult),
        ("m_dad", Role::Admin),
        ("m_kid", Role::Child),
        ("m_gran", Role::Adult),
        ("m_gramps", Role::Adult),
    ] {
        store
            .members()
            .insert(
                NewMember {
                    id: mid(id),
                    name: id.into(),
                    role,
                    mode: Mode::Standard,
                    birth_year: None,
                    email: None,
                },
                now(),
            )
            .await
            .unwrap();
    }
    for g in ["m_mom", "m_dad"] {
        store
            .relations()
            .link_guardian(&mid(g), &mid("m_kid"), now())
            .await
            .unwrap();
    }
    for (h, members) in [
        ("h_home", &["m_mom", "m_dad", "m_kid"][..]),
        ("h_gran", &["m_gran", "m_gramps"][..]),
    ] {
        let h = HouseholdId::parse(h).unwrap();
        store
            .households()
            .insert(&h, h.as_str(), now())
            .await
            .unwrap();
        for m in members {
            store
                .households()
                .add_member(&h, &mid(m), now())
                .await
                .unwrap();
        }
    }
    let f = Family {
        general: manifest("general", "growth", "member"),
        health: manifest("health", "health", "member"),
        money: manifest("money", "money", "member"),
        home: manifest("home", "home", "household"),
        store,
    };
    for m in [&f.general, &f.health, &f.money, &f.home] {
        f.store
            .enablement()
            .make_available(&m.id, &mid("m_dad"), now())
            .await
            .unwrap();
        for s in [
            "m_mom", "m_dad", "m_kid", "m_gran", "m_gramps", "h_home", "h_gran",
        ] {
            if crate::enablement::eligible(&f.store, m, &sub(s))
                .await
                .unwrap()
            {
                f.store
                    .enablement()
                    .enable(&m.id, &sub(s), &mid("m_dad"), now())
                    .await
                    .unwrap();
            }
        }
    }
    f
}

use ConsentLevel::{Full, Private, Summary};

#[tokio::test]
async fn off_is_private_even_for_the_owner() {
    let f = family().await;
    // A money plugin is never on for a child.
    assert_eq!(f.level("m_kid", "m_kid", &f.money).await, Access::OFF);
    f.store
        .enablement()
        .disable(&f.general.id, &sub("m_mom"))
        .await
        .unwrap();
    assert_eq!(f.level("m_mom", "m_mom", &f.general).await, Access::OFF);
    f.grant("m_mom", &f.general, "everyone", Full).await;
    assert_eq!(f.level("m_dad", "m_mom", &f.general).await, Access::OFF);
}

#[tokio::test]
async fn owners_and_household_adults_see_everything_unaudited() {
    let f = family().await;
    let a = f.level("m_mom", "m_mom", &f.money).await;
    assert_eq!((a.level, a.basis), (Full, Basis::Owner));
    assert_eq!(a.visibility(), Visibility::Owner);
    assert!(a.may_act() && a.audit_via().is_none());
    let a = f.level("m_dad", "h_home", &f.home).await;
    assert_eq!((a.level, a.basis), (Full, Basis::HouseholdAdult));
    assert!(a.may_act() && a.audit_via().is_none());
    // An explicit Private for one of its members reaches the child, not the adults.
    f.grant("h_home", &f.home, "m_kid", Private).await;
    f.grant("h_home", &f.home, "m_mom", Private).await;
    assert_eq!(f.level("m_mom", "h_home", &f.home).await.level, Full);
    assert_eq!(f.level("m_kid", "h_home", &f.home).await.level, Private);
}

#[tokio::test]
async fn fixed_rules_cannot_be_overridden_by_any_grant() {
    let f = family().await;
    // Guardians: Full whatever the child's grants say.
    for audience in ["m_mom", "h_home", "parents", "adults", "everyone"] {
        f.grant("m_kid", &f.general, audience, Private).await;
    }
    let a = f.level("m_mom", "m_kid", &f.general).await;
    assert_eq!((a.level, a.basis), (Full, Basis::Guardian));
    assert_eq!(a.visibility(), Visibility::Owner);
    assert!(a.may_act());
    assert_eq!(a.audit_via(), Some(AuditVia::Guardian));

    // Money: a child sees at most Summary, status words only, whatever is granted.
    for audience in ["m_kid", "h_home", "everyone"] {
        f.grant("m_mom", &f.money, audience, Full).await;
    }
    let a = f.level("m_kid", "m_mom", &f.money).await;
    assert_eq!(a.level, Summary);
    assert!(a.status_words_only && !a.may_act());
    // Household money too.
    let joint = manifest("joint", "money", "household");
    f.store
        .enablement()
        .make_available(&joint.id, &mid("m_dad"), now())
        .await
        .unwrap();
    f.store
        .enablement()
        .enable(&joint.id, &sub("h_home"), &mid("m_dad"), now())
        .await
        .unwrap();
    assert_eq!(f.level("m_kid", "h_home", &joint).await.level, Private);
    f.grant("h_home", &joint, "m_kid", Full).await;
    let a = f.level("m_kid", "h_home", &joint).await;
    assert_eq!(a.level, Summary);
    assert!(a.status_words_only);
    // An adult granted Full is not capped.
    f.grant("m_mom", &f.money, "m_gran", Full).await;
    let a = f.level("m_gran", "m_mom", &f.money).await;
    assert_eq!(a.level, Full);
    assert!(!a.status_words_only);
}

#[tokio::test]
async fn the_most_specific_audience_wins_then_the_highest() {
    let f = family().await;
    let g = &f.general;
    f.grant("m_gran", g, "everyone", Full).await;
    assert_eq!(f.level("m_mom", "m_gran", g).await.level, Full);
    f.grant("m_gran", g, "adults", Summary).await;
    assert_eq!(f.level("m_mom", "m_gran", g).await.level, Summary);
    // The child is not an adult: `everyone` still applies.
    assert_eq!(f.level("m_kid", "m_gran", g).await.level, Full);
    f.grant("m_gran", g, "parents", Private).await;
    assert_eq!(f.level("m_mom", "m_gran", g).await.level, Private);
    f.grant("m_gran", g, "h_home", Summary).await;
    assert_eq!(f.level("m_mom", "m_gran", g).await.level, Summary);
    assert_eq!(f.level("m_kid", "m_gran", g).await.level, Summary);
    f.grant("m_gran", g, "m_mom", Full).await;
    let a = f.level("m_mom", "m_gran", g).await;
    assert_eq!((a.level, a.basis), (Full, Basis::Grant));
    assert_eq!(a.visibility(), Visibility::OthersView);
    assert!(!a.may_act());
    assert_eq!(a.audit_via(), Some(AuditVia::Grant));
    assert_eq!(f.level("m_dad", "m_gran", g).await.level, Summary);
    // A member excluded by name while everyone else sees it.
    f.grant("m_gran", g, "m_dad", Private).await;
    assert_eq!(f.level("m_dad", "m_gran", g).await.level, Private);
    // Two audiences at the same tier: the higher level.
    f.grant("m_mom", g, "parents", Summary).await;
    f.grant("m_mom", g, "grandparents", Full).await;
    assert_eq!(f.level("m_gran", "m_mom", g).await.level, Full);
}

#[tokio::test]
async fn parents_and_grandparents_come_from_guardian_links_and_households() {
    let f = family().await;
    for (id, parent, grandparent) in [
        ("m_mom", true, false),
        ("m_dad", true, false),
        ("m_kid", false, false),
        ("m_gran", false, true),
        ("m_gramps", false, true),
    ] {
        let m = f.member(id).await;
        assert_eq!(is_parent(&f.store, &m).await.unwrap(), parent, "{id}");
        assert_eq!(
            is_grandparent(&f.store, &m).await.unwrap(),
            grandparent,
            "{id}"
        );
    }
    // A grandparent living with the child is not read as one (stricter).
    f.store
        .households()
        .add_member(
            &HouseholdId::parse("h_home").unwrap(),
            &mid("m_gran"),
            now(),
        )
        .await
        .unwrap();
    assert!(
        !is_grandparent(&f.store, &f.member("m_gran").await)
            .await
            .unwrap()
    );
}

#[tokio::test]
async fn defaults_follow_the_design_spec_table() {
    let f = family().await;
    let cases: &[(&str, &str, &Manifest, ConsentLevel)] = &[
        // Adult, money and health: Private.
        ("m_dad", "m_mom", &f.money, Private),
        ("m_dad", "m_mom", &f.health, Private),
        // Grandparent health: the "Summary to parents" suggestion is not a default.
        ("m_mom", "m_gran", &f.health, Private),
        // Adult, other plugins: Full to adults of their household, Summary to everyone else.
        ("m_dad", "m_mom", &f.general, Full),
        ("m_kid", "m_mom", &f.general, Summary),
        ("m_gran", "m_mom", &f.general, Summary),
        ("m_gramps", "m_gran", &f.general, Full),
        // Household home: Summary to its children, Private to the other household.
        ("m_kid", "h_home", &f.home, Summary),
        ("m_gran", "h_home", &f.home, Private),
        ("m_mom", "h_gran", &f.home, Private),
        // Child: Full to guardians (fixed), Summary to grandparents, else Private.
        ("m_mom", "m_kid", &f.general, Full),
        ("m_gran", "m_kid", &f.general, Summary),
        ("m_gran", "m_kid", &f.health, Summary),
    ];
    for (viewer, subject, m, want) in cases {
        let a = f.level(viewer, subject, m).await;
        assert_eq!(a.level, *want, "{viewer} on {subject} in {}", m.id);
    }
}

#[tokio::test]
async fn delegates_act_until_the_grant_is_withdrawn() {
    let f = family().await;
    f.store
        .delegations()
        .grant(
            NewDelegation {
                id: "dlg_1".into(),
                owner: mid("m_gran"),
                delegate: mid("m_mom"),
                plugin: f.health.id.clone(),
            },
            now(),
        )
        .await
        .unwrap();
    let a = f.level("m_mom", "m_gran", &f.health).await;
    assert_eq!((a.level, a.basis), (Full, Basis::Delegate));
    assert!(a.may_act());
    assert_eq!(a.visibility(), Visibility::OthersView);
    assert_eq!(a.audit_via(), Some(AuditVia::Delegate));
    // Only for that plugin.
    assert_eq!(f.level("m_mom", "m_gran", &f.money).await.level, Private);
    assert!(f.store.delegations().revoke("dlg_1", now()).await.unwrap());
    let a = f.level("m_mom", "m_gran", &f.health).await;
    assert_eq!((a.level, a.basis), (Private, Basis::Default));
    assert!(!a.may_act());
}

#[test]
fn money_cards_for_children_keep_status_words_only() {
    let card = json!({
        "status": "attention",
        "headline": "$1,240 over budget, 3 bills due",
        "metrics": [{ "label": "Spent", "value": "$4,100" }]
    });
    let out = status_words_only(&card);
    assert_eq!(
        out,
        json!({ "status": "attention", "headline": "Needs a look" })
    );
    assert!(!out.to_string().chars().any(|c| c.is_ascii_digit()));
    for (status, word) in [
        ("ok", "On track"),
        ("urgent", "Needs attention now"),
        ("none", "Nothing to show"),
        ("odd", "Nothing to show"),
    ] {
        let out = status_words_only(&json!({ "status": status, "headline": "12" }));
        assert_eq!(out["headline"], word);
    }
    fa_contract::validate(fa_contract::Schema::SummaryCard, &out).unwrap();
}

#[tokio::test]
async fn cross_member_delivery_needs_full_consent() {
    let f = family().await;
    let g = &f.general;
    let (mom, dad) = (sub("m_mom"), sub("m_dad"));
    assert!(delivery_allowed(&f.store, g, &mom, &mom).await.unwrap());
    // Same household adults get Full by default; the grandparent only Summary.
    assert!(delivery_allowed(&f.store, g, &mom, &dad).await.unwrap());
    assert!(
        !delivery_allowed(&f.store, g, &mom, &sub("m_gran"))
            .await
            .unwrap()
    );
    f.grant("m_mom", g, "m_gran", Full).await;
    assert!(
        delivery_allowed(&f.store, g, &mom, &sub("m_gran"))
            .await
            .unwrap()
    );
    f.grant("m_mom", g, "m_dad", Summary).await;
    assert!(!delivery_allowed(&f.store, g, &mom, &dad).await.unwrap());
    // Never for a plugin that is off for the owner, or to a household.
    assert!(
        !delivery_allowed(&f.store, &f.money, &sub("m_kid"), &sub("m_kid"))
            .await
            .unwrap()
    );
    assert!(
        !delivery_allowed(&f.store, g, &mom, &sub("h_home"))
            .await
            .unwrap()
    );
}

#[test]
fn a_manifest_category_overrides_the_family_reading() {
    use fa_contract::Category;
    let mut m = manifest("p", "money", "member");
    assert_eq!(PluginKind::of(&m), PluginKind::Money);
    m.category = Some(Category::General);
    assert_eq!(PluginKind::of(&m), PluginKind::General);
    assert!(!crate::enablement::is_money(&m));
    let mut h = manifest("q", "wellbeing", "member");
    assert_eq!(PluginKind::of(&h), PluginKind::General);
    h.category = Some(Category::Health);
    assert_eq!(PluginKind::of(&h), PluginKind::Health);
    h.category = Some(Category::Money);
    assert!(crate::enablement::is_money(&h));
}
