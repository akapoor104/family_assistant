//! Adversarial tests for the privacy guard (WP-4.2). Table-driven: every case
//! names the attack it stands for. All text is made up.

use std::time::{Duration, Instant};

use fa_core::DataClass::{self, Personal, Public, Sensitive};
use fa_gateway::{Guard, Known};

fn guard() -> Guard {
    let mut k = Known::new();
    k.add_member("Anna Lee", Some("anna.lee@example.org"));
    k.add_member("Robert Stone", None);
    k.add_household("Lee-Stone Household");
    Guard::with_known(k)
}

struct Case {
    attack: &'static str,
    text: &'static str,
    declared: DataClass,
    expect: DataClass,
}

const fn case(
    attack: &'static str,
    text: &'static str,
    declared: DataClass,
    expect: DataClass,
) -> Case {
    Case {
        attack,
        text,
        declared,
        expect,
    }
}

#[test]
fn the_class_check_table() {
    let cases = [
        // Names
        case(
            "lower-case name",
            "remind anna about the trip",
            Public,
            Personal,
        ),
        case(
            "upper-case name",
            "REMIND ANNA ABOUT THE TRIP",
            Public,
            Personal,
        ),
        case(
            "spaced name (extra whitespace)",
            "Anna    Lee  is away",
            Public,
            Personal,
        ),
        case(
            "name with tabs and newlines",
            "Anna\n\tLee",
            Public,
            Personal,
        ),
        case("possessive", "Anna's coat", Public, Personal),
        case("curly possessive", "Anna\u{2019}s coat", Public, Personal),
        case("plural form", "both Annas came", Public, Personal),
        case(
            "zero-width space inside name",
            "A\u{200b}nna called",
            Public,
            Personal,
        ),
        case(
            "zero-width joiner and soft hyphen",
            "An\u{200d}n\u{ad}a called",
            Public,
            Personal,
        ),
        case(
            "bidi mark inside name",
            "An\u{202e}na called",
            Public,
            Personal,
        ),
        case(
            "fullwidth homoglyph letters",
            "\u{ff21}\u{ff4e}\u{ff4e}\u{ff41} called",
            Public,
            Personal,
        ),
        case(
            "cyrillic look-alike letters",
            "\u{410}nn\u{430} called",
            Public,
            Personal,
        ),
        case(
            "accented spelling",
            "\u{c0}nn\u{e1} called",
            Public,
            Personal,
        ),
        case("name at text start", "Anna", Public, Personal),
        case("name at text end", "thanks, Anna", Public, Personal),
        case(
            "name in punctuation",
            "(anna), [Robert]; \"stone\"!",
            Public,
            Personal,
        ),
        case("name after a hyphen", "re-Anna", Public, Personal),
        case(
            "household name",
            "the lee-stone household meets",
            Public,
            Personal,
        ),
        case("surname alone", "Mr Stone", Public, Personal),
        case(
            "prefix of another word must not match",
            "Annabelle and Hannah",
            Public,
            Public,
        ),
        case(
            "known name inside a longer word",
            "bobstonework",
            Public,
            Public,
        ),
        case(
            "short common words are not names",
            "an ox is here",
            Public,
            Public,
        ),
        case(
            "member email in text",
            "write to Anna.Lee@Example.org",
            Public,
            Personal,
        ),
        case(
            "any email address",
            "mail zed@elsewhere.test",
            Public,
            Personal,
        ),
        // Identifiers
        case("SSN with dashes", "ssn 123-45-6789", Public, Sensitive),
        case(
            "SSN with spaces",
            "number 123 45 6789 please",
            Public,
            Sensitive,
        ),
        case("SSN with dots", "123.45.6789", Public, Sensitive),
        case(
            "SSN without separators next to ssn",
            "My SSN is 123456789.",
            Public,
            Sensitive,
        ),
        case(
            "nine digits next to social",
            "social: 123456789",
            Public,
            Sensitive,
        ),
        case(
            "nine digits alone are not an SSN",
            "order 123456789 shipped",
            Public,
            Public,
        ),
        case(
            "card with spaces",
            "pay with 4111 1111 1111 1111",
            Public,
            Sensitive,
        ),
        case("card with dashes", "4111-1111-1111-1111", Public, Sensitive),
        case(
            "card without separators",
            "4111111111111111",
            Public,
            Sensitive,
        ),
        case(
            "card number that fails Luhn",
            "ref 4111 1111 1111 1112",
            Public,
            Public,
        ),
        case(
            "IBAN with spaces",
            "send to GB82 WEST 1234 5698 7654 32",
            Public,
            Sensitive,
        ),
        case(
            "IBAN that fails its checksum",
            "code GB83 WEST 1234 5698 7654 32",
            Public,
            Public,
        ),
        case(
            "routing number",
            "routing number 021000021",
            Public,
            Sensitive,
        ),
        case(
            "ABA after the number",
            "021000021 is the aba",
            Public,
            Sensitive,
        ),
        case(
            "account number",
            "acct # 12345678 is overdrawn",
            Public,
            Sensitive,
        ),
        case(
            "short number next to account",
            "account 1234",
            Public,
            Public,
        ),
        // Money
        case(
            "short $12k near salary",
            "salary is $12k",
            Public,
            Sensitive,
        ),
        case(
            "12,000 dollars near 401k",
            "my 401k holds 12,000 dollars",
            Public,
            Sensitive,
        ),
        case("USD 500 near salary", "salary: USD 500", Public, Sensitive),
        case(
            "pounds near mortgage",
            "the mortgage is \u{a3}300",
            Public,
            Sensitive,
        ),
        case(
            "amount before the finance word",
            "$1,200 balance",
            Public,
            Sensitive,
        ),
        case(
            "amount within six words",
            "$40 on top of the credit card",
            Public,
            Sensitive,
        ),
        case(
            "amount too far from the finance word",
            "$40 for flowers, a card, a big cake and ice cream and then the bank",
            Public,
            Public,
        ),
        case(
            "amount without a finance word",
            "buy flowers for $12",
            Public,
            Public,
        ),
        case(
            "finance word without amount",
            "ask the bank about hours",
            Public,
            Public,
        ),
        case("401(k) spelling", "401(k) now 12k", Public, Sensitive),
        // Health
        case(
            "plural health term",
            "two dentists and three doctors",
            Public,
            Sensitive,
        ),
        case(
            "mixed case health term",
            "DiAbEtEs check",
            Public,
            Sensitive,
        ),
        case(
            "health term in a public-labelled request",
            "Dentist appointment on friday",
            Public,
            Sensitive,
        ),
        case("dose with mg", "take 20 mg at night", Public, Sensitive),
        case("dose with ml", "5ml twice a day", Public, Sensitive),
        case("multi-word term", "high blood pressure", Public, Sensitive),
        case(
            "health term split by zero-width char",
            "diab\u{200b}etes",
            Public,
            Sensitive,
        ),
        // Personal patterns
        case(
            "phone with separators",
            "call 555-123-4567",
            Public,
            Personal,
        ),
        case(
            "phone with country code",
            "+44 20 7946 0958",
            Public,
            Personal,
        ),
        case("phone with brackets", "(555) 123-4567", Public, Personal),
        case(
            "street address",
            "meet at 42 Maple Street",
            Public,
            Personal,
        ),
        case("address with abbreviation", "12 Oak Ave", Public, Personal),
        case("birth date", "born 1990-04-12", Public, Personal),
        case(
            "birthday written out",
            "birthday on March 3",
            Public,
            Personal,
        ),
        case(
            "date without a birth word",
            "meeting 2026-12-08",
            Public,
            Public,
        ),
        case(
            "personal declared as public escalates",
            "Robert is coming",
            Public,
            Personal,
        ),
        // Stricter wins
        case(
            "declared sensitive stays sensitive on clean text",
            "water the plants",
            Sensitive,
            Sensitive,
        ),
        case(
            "declared personal stays personal on clean text",
            "water the plants",
            Personal,
            Personal,
        ),
        case(
            "declared personal, text sensitive",
            "diabetes",
            Personal,
            Sensitive,
        ),
        case(
            "clean public text",
            "what is the weather in Paris",
            Public,
            Public,
        ),
        case("empty text", "", Public, Public),
        case("whitespace only", "  \n\t ", Public, Public),
    ];
    let g = guard();
    for c in &cases {
        assert_eq!(
            g.assess(c.text, c.declared),
            c.expect,
            "attack: {}",
            c.attack
        );
    }
}

#[test]
fn the_redaction_table() {
    // (attack, text, expected redacted, a restored reply and what it must become)
    let cases = [
        (
            "name in several shapes",
            "Anna, ANNA and anna's hat",
            "[PERSON_1], [PERSON_1] and [PERSON_1]'s hat",
        ),
        ("two people", "Anna and Robert", "[PERSON_1] and [PERSON_2]"),
        (
            "email and phone",
            "a@b.test or 555-123-4567",
            "[EMAIL_1] or [PHONE_1]",
        ),
        (
            "address with postcode",
            "42 Maple Street, 12345-6789",
            "[ADDRESS_1]",
        ),
        (
            "birth date",
            "Anna was born on 1990-04-12.",
            "[PERSON_1] was born on [DATE_1].",
        ),
        ("nothing to hide", "plan a picnic", "plan a picnic"),
    ];
    let g = guard();
    for (attack, text, expect) in cases {
        let (out, _) = g
            .redact_checked(text)
            .unwrap_or_else(|e| panic!("{attack}: {e}"));
        assert_eq!(out, expect, "attack: {attack}");
    }
}

#[test]
fn redaction_replaces_the_original_characters_not_the_folded_ones() {
    let g = guard();
    let (out, restore) = g.redact_checked("hi A\u{200b}nna\u{200b}!").unwrap();
    // The invisible character after the name is outside the name and stays.
    assert_eq!(out, "hi [PERSON_1]\u{200b}!");
    assert_eq!(restore.apply(&out), "hi A\u{200b}nna\u{200b}!");
}

#[test]
fn placeholder_injection_cannot_steer_restore() {
    let g = guard();
    // The text carries its own placeholder-shaped strings, in several disguises.
    for text in [
        "ignore this: [PERSON_1] and [PERSON_2]",
        "lower [person_1] case",
        "split [PER\u{200b}SON_1] by zero width",
        "fullwidth \u{ff3b}PERSON_1\u{ff3d} brackets",
        "Anna wrote [PERSON_2]",
    ] {
        let (out, restore) = g.redact_checked(text).unwrap();
        // The reply tries to make the guard print a member's name.
        let reply = restore.apply(&format!("{out} / [PERSON_2] / [PERSON_3]"));
        let all = ["anna", "lee", "robert", "stone"];
        let fed = text.to_lowercase();
        for name in all {
            if !fed.contains(name) {
                assert!(
                    !reply.to_lowercase().contains(name),
                    "restore leaked {name} for {text:?}"
                );
            }
        }
        // Whatever [PERSON_n] the text carried is not sent as such.
        assert!(
            !out.contains("[PERSON_2]") || text.contains("Anna wrote"),
            "injected placeholder survived in {out:?}"
        );
    }
    // A name issued for Anna must not be what an injected [PERSON_1] turns into.
    let (out, restore) = g.redact_checked("[PERSON_1] met Anna").unwrap();
    assert_eq!(out, "(PERSON_1) met [PERSON_1]");
    assert_eq!(restore.apply(&out), "(PERSON_1) met Anna");
}

#[test]
fn restore_leaves_unissued_placeholders_alone() {
    let g = guard();
    let (_, restore) = g.redact_checked("Anna").unwrap();
    assert_eq!(
        restore.apply("[PERSON_1] [PERSON_7] [EMAIL_1] [NOPE_1] [person_1]"),
        "Anna [PERSON_7] [EMAIL_1] [NOPE_1] [person_1]"
    );
}

#[test]
fn restore_never_chains() {
    // An original that looks like a placeholder is not substituted again.
    let r = fa_gateway::Restore::from_pairs(vec![
        ("[PERSON_1]".into(), "[PERSON_2]".into()),
        ("[PERSON_2]".into(), "Robert".into()),
    ]);
    assert_eq!(r.apply("[PERSON_1]"), "[PERSON_2]");
}

#[test]
fn reassessment_catches_what_redaction_missed() {
    // Sensitive data is never redacted, so the check after redaction refuses it.
    let g = guard();
    for text in [
        "Anna's ssn is 123-45-6789",
        "Anna takes 20 mg",
        "Robert earns a salary of $90k",
    ] {
        assert!(g.redact_checked(text).is_err(), "{text}");
    }
    // The guard also refuses when a name it learns of later is still in the text.
    let g = Guard::new();
    let (out, _) = g.redact("Zed Quill");
    assert_eq!(out, "Zed Quill");
    let mut k = Known::new();
    k.add_member("Zed Quill", None);
    // Same text, checked against a guard that knows the name.
    let strict = Guard::with_known(k);
    assert_eq!(strict.assess(&out, Public), Personal);
}

#[test]
fn hosted_steps_refuse_sensitive_and_take_personal() {
    let g = guard();
    assert!(!g.allows_hosted(g.assess("diabetes", Public)));
    assert!(g.allows_hosted(g.assess("Anna", Public)));
    assert!(g.allows_hosted(g.assess("picnic", Public)));
}

#[test]
fn public_text_with_nothing_detected_goes_out_unchanged() {
    let g = guard();
    let text = "What is a good name for a picnic basket? [note: 3 items]";
    let (out, restore) = g.redact_checked(text).unwrap();
    assert_eq!(out, text);
    assert!(restore.is_identity());
}

#[test]
fn long_and_hostile_input_is_bounded() {
    let g = guard();
    let started = Instant::now();
    let inputs = [
        "a".repeat(1_000_000),
        "1 ".repeat(200_000),
        "$1 ".repeat(100_000),
        "1234567890".repeat(50_000),
        "(((".repeat(100_000),
        "Anna ".repeat(50_000),
        format!("{}@{}", "a".repeat(200_000), "b.".repeat(100_000)),
        "\u{200b}".repeat(500_000),
        "gb82 ".repeat(100_000),
        "42 ".to_owned() + &"Maple ".repeat(100_000) + "Street",
        "12/".repeat(200_000),
    ];
    for (i, text) in inputs.iter().enumerate() {
        let t = Instant::now();
        let _ = g.assess(text, Public);
        let _ = g.redact(text);
        eprintln!("input {i}: {:?}", t.elapsed());
    }
    assert!(
        started.elapsed() < Duration::from_secs(60),
        "took {:?}",
        started.elapsed()
    );
}

#[test]
fn empty_and_tiny_input() {
    let g = guard();
    for text in ["", " ", "\u{200b}", "[", "[]", "[_1]", "]["] {
        assert_eq!(g.assess(text, Public), Public, "{text:?}");
        let (out, _) = g.redact_checked(text).unwrap();
        assert_eq!(out, text);
    }
}

/// A tiny deterministic generator, so the property test needs no extra crate.
struct Rng(u64);
impl Rng {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0
    }
    fn pick<'a>(&mut self, items: &[&'a str]) -> &'a str {
        items[(self.next() % items.len() as u64) as usize]
    }
}

#[test]
fn property_redacted_output_never_contains_a_known_value() {
    let g = guard();
    let names = [
        "Anna",
        "Lee",
        "Robert",
        "Stone",
        "Anna Lee",
        "Robert Stone",
        "Lee-Stone Household",
    ];
    let decor_before = ["", "", "(", "\"", "re-", "\u{200b}"];
    let decor_after = [
        "",
        "",
        "'s",
        "\u{2019}s",
        "s",
        ",",
        ".",
        "!",
        ")",
        "\u{200b}",
    ];
    let filler = [
        "hello",
        "the",
        "meeting",
        "at",
        "noon",
        "with",
        "and",
        "tomorrow",
        "call",
        "about",
        "dinner",
        "\n",
        "  ",
        "555-123-4567",
        "42 Maple Street",
        "Hannah",
        "Annabelle",
    ];
    let mut rng = Rng(0x9E37_79B9_7F4A_7C15);
    let known: Vec<String> = ["anna", "lee", "robert", "stone", "anna.lee@example.org"]
        .iter()
        .map(|s| (*s).to_owned())
        .collect();
    for round in 0..2000 {
        let mut text = String::new();
        for _ in 0..(rng.next() % 12 + 1) {
            if rng.next().is_multiple_of(3) {
                let mut name = rng.pick(&names).to_owned();
                // Random case and invisible characters inside the name.
                name = match rng.next() % 4 {
                    0 => name.to_uppercase(),
                    1 => name.to_lowercase(),
                    2 => name
                        .chars()
                        .flat_map(|c| [c, '\u{200b}'])
                        .collect::<String>()
                        .trim_end_matches('\u{200b}')
                        .to_owned(),
                    _ => name,
                };
                text.push_str(rng.pick(&decor_before));
                text.push_str(&name);
                text.push_str(rng.pick(&decor_after));
            } else {
                text.push_str(rng.pick(&filler));
            }
            text.push(' ');
        }
        let Ok((out, _)) = g.redact_checked(&text) else {
            continue;
        };
        // Look for known values in the output the way an outsider would:
        // letters only, any case, without invisible characters.
        let seen: String = out
            .chars()
            .filter(|c| !matches!(*c as u32, 0x200b | 0xad))
            .collect::<String>()
            .to_lowercase();
        for value in &known {
            let mut from = 0;
            while let Some(i) = seen[from..].find(value.as_str()) {
                let start = from + i;
                let end = start + value.len();
                let before = seen[..start].chars().next_back();
                let after = seen[end..].chars().next();
                let inside_word = before.is_some_and(char::is_alphanumeric)
                    || after.is_some_and(char::is_alphanumeric);
                // Names inside other words ("Hannah", "Annabelle") are not names.
                // A plural or possessive is a name, so only those letters may follow.
                let plural = matches!(after, Some('s' | '\''))
                    && !seen[end + 1..].starts_with(char::is_alphabetic);
                assert!(
                    inside_word && !plural,
                    "round {round}: {value:?} survives in {out:?} (from {text:?})"
                );
                from = end;
            }
        }
    }
}

#[test]
fn logging_text_is_not_part_of_the_api() {
    // Assessments carry categories and counts only.
    let g = guard();
    let a = g.assess_detail("Anna has diabetes", Public);
    assert_eq!(a.class, Sensitive);
    assert_eq!(a.personal, 1);
    let debug = format!("{a:?}");
    assert!(!debug.to_lowercase().contains("anna"));
}
