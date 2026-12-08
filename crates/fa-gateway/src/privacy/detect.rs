//! The pattern rules. Everything here runs on folded text (see `normalize`).
//!
//! All patterns use the `regex` crate, which matches in linear time, so no
//! input can make them backtrack catastrophically. Counted repeats are small
//! and bounded.

use std::collections::BTreeSet;
use std::sync::OnceLock;

use regex::Regex;

use super::Known;
use super::normalize::Norm;

const HEALTH_TERMS: &str = include_str!("../../data/health_terms.txt");

/// A reason text is treated as sensitive. Reasons are categories only.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Sensitive {
    /// A currency amount near an account or finance word.
    Money,
    /// A US social security number.
    Ssn,
    /// A payment card number (Luhn-valid).
    Card,
    /// An IBAN (checksum-valid).
    Iban,
    /// A bank routing number.
    Routing,
    /// A bank account number.
    Account,
    /// A health term or dose.
    Health,
}

/// What kind of personal value a span is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub(crate) enum Kind {
    Person,
    Email,
    Phone,
    Address,
    Date,
}

impl Kind {
    pub(crate) fn tag(self) -> &'static str {
        match self {
            Self::Person => "PERSON",
            Self::Email => "EMAIL",
            Self::Phone => "PHONE",
            Self::Address => "ADDRESS",
            Self::Date => "DATE",
        }
    }
}

/// A personal value: a byte range of the folded text.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Span {
    pub start: usize,
    pub end: usize,
    pub kind: Kind,
}

/// What the rules found in one text.
#[derive(Debug)]
pub(crate) struct Scan {
    pub norm: Norm,
    pub sensitive: BTreeSet<Sensitive>,
    /// Personal spans, sorted, not overlapping.
    pub personal: Vec<Span>,
}

struct Patterns {
    email: Regex,
    phone: Regex,
    ssn: Regex,
    ssn_near: [Regex; 2],
    card: Regex,
    iban: Regex,
    routing: [Regex; 2],
    account: [Regex; 2],
    amount: Regex,
    finance: Regex,
    health: Regex,
    dose: Regex,
    address: Regex,
    zip4: Regex,
    uk_postcode: Regex,
    date: Regex,
    birth: Regex,
    placeholder: Regex,
}

fn re(pattern: &str) -> Regex {
    Regex::new(pattern).expect("a built-in pattern compiles")
}

fn patterns() -> &'static Patterns {
    static P: OnceLock<Patterns> = OnceLock::new();
    P.get_or_init(|| {
        let month = "(?:jan(?:uary)?|feb(?:ruary)?|mar(?:ch)?|apr(?:il)?|may|june?|july?|aug(?:ust)?|\
                     sep(?:t(?:ember)?)?|oct(?:ober)?|nov(?:ember)?|dec(?:ember)?)";
        let mut terms: Vec<&str> = health_terms();
        terms.sort_by_key(|t| std::cmp::Reverse(t.len()));
        let health_alt = terms
            .iter()
            .map(|t| regex::escape(t))
            .collect::<Vec<_>>()
            .join("|");
        Patterns {
            email: re(r"[a-z0-9._%+\-]+@[a-z0-9\-]+(?:\.[a-z0-9\-]+)+"),
            phone: re(
                r"\+[0-9][0-9 ().\-]{6,16}[0-9]|(?:\(|\b)[0-9]{3}\)?[ .\-]?[0-9]{3}[ .\-][0-9]{4}\b|\b[0-9]{3}[ .\-][0-9]{4}\b",
            ),
            ssn: re(r"\b[0-9]{3}[ .\-][0-9]{2}[ .\-][0-9]{4}\b"),
            ssn_near: [
                re(r"\b(?:ssn|social(?: security)?(?: number)?)\b[^0-9]{0,15}[0-9]{9}\b"),
                re(r"\b[0-9]{9}\b[^0-9]{0,15}\b(?:ssn|social)\b"),
            ],
            card: re(r"\b[0-9](?:[ \-]?[0-9]){12,18}\b"),
            iban: re(r"\b[a-z]{2}[0-9]{2}(?: ?[a-z0-9]){11,30}\b"),
            routing: [
                re(r"\b(?:routing|aba)\b[^0-9]{0,20}[0-9]{9}\b"),
                re(r"\b[0-9]{9}\b[^0-9]{0,20}\b(?:routing|aba)\b"),
            ],
            account: [
                re(r"\b(?:account|acct)s?\b[^0-9]{0,20}[0-9](?:[ \-]?[0-9]){5,}"),
                re(r"\b[0-9]{6,}\b ?(?:account|acct)\b"),
            ],
            amount: re(
                r"[$£€] ?[0-9][0-9,]*(?:\.[0-9]+)?(?: ?[km]\b)?|\b[0-9][0-9,]*(?:\.[0-9]+)?(?: ?(?:k|m|million|thousand|grand|dollars?|usd|gbp|eur|euros?|pounds?|bucks))\b|\b(?:usd|gbp|eur) ?[0-9][0-9,]*(?:\.[0-9]+)?",
            ),
            finance: re(
                r"\b(?:accounts?|balances?|salary|salaries|incomes?|pay|pays|paycheck|paychecks|payroll|wages?|pensions?|iras?|roth|mortgages?|loans?|debts?|credit cards?|bank|banks|savings|investments?|portfolio|brokerage|tax|taxes|refunds?|net worth|social security|401k)\b|401 ?\(k\)",
            ),
            health: re(&format!(r"\b(?:{health_alt})(?:s|es)?\b")),
            dose: re(r"\b[0-9]+(?:\.[0-9]+)? ?(?:mg|mcg|ml)\b"),
            address: re(
                r"\b[0-9]{1,6} (?:[a-z0-9.'\-]+ ){1,3}(?:street|st|road|rd|avenue|ave|lane|ln|drive|dr|court|ct|boulevard|blvd|way|place|pl)\b",
            ),
            zip4: re(r"\b[0-9]{5}-[0-9]{4}\b"),
            uk_postcode: re(r"\b[a-z]{1,2}[0-9][a-z0-9]? ?[0-9][a-z]{2}\b"),
            date: re(&format!(
                r"\b[0-9]{{1,2}}[/.\-][0-9]{{1,2}}[/.\-][0-9]{{2,4}}\b|\b[0-9]{{4}}-[0-9]{{2}}-[0-9]{{2}}\b|\b{month}\.? [0-9]{{1,2}}(?:st|nd|rd|th)?(?:,? [0-9]{{4}})?\b|\b[0-9]{{1,2}}(?:st|nd|rd|th)? (?:of )?{month}\b(?:,? [0-9]{{4}})?"
            )),
            birth: re(r"\b(?:born|birthday|birthdate|birth date|date of birth|dob|b-day)\b"),
            placeholder: re(r"\[[a-z]+_[0-9]+\]"),
        }
    })
}

/// The health term list, one lower-case term per line.
pub(crate) fn health_terms() -> Vec<&'static str> {
    HEALTH_TERMS
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty())
        .collect()
}

/// Runs every rule over `text`.
pub(crate) fn scan(text: &str, known: &Known) -> Scan {
    let norm = Norm::new(text);
    let p = patterns();
    let t = norm.text.as_str();
    let mut sensitive = BTreeSet::new();

    if money_near_finance(p, t) {
        sensitive.insert(Sensitive::Money);
    }
    if p.ssn.is_match(t) || p.ssn_near.iter().any(|r| r.is_match(t)) {
        sensitive.insert(Sensitive::Ssn);
    }
    if p.card.find_iter(t).any(|m| luhn_ok(m.as_str())) {
        sensitive.insert(Sensitive::Card);
    }
    if p.iban.find_iter(t).any(|m| iban_ok(m.as_str())) {
        sensitive.insert(Sensitive::Iban);
    }
    if p.routing.iter().any(|r| r.is_match(t)) {
        sensitive.insert(Sensitive::Routing);
    }
    if p.account.iter().any(|r| r.is_match(t)) {
        sensitive.insert(Sensitive::Account);
    }
    if p.health.is_match(t) || p.dose.is_match(t) {
        sensitive.insert(Sensitive::Health);
    }

    let mut spans = Vec::new();
    for m in p.email.find_iter(t) {
        spans.push(Span {
            start: m.start(),
            end: m.end(),
            kind: Kind::Email,
        });
    }
    for m in p.phone.find_iter(t) {
        if m.as_str().bytes().filter(u8::is_ascii_digit).count() >= 7 {
            spans.push(Span {
                start: m.start(),
                end: m.end(),
                kind: Kind::Phone,
            });
        }
    }
    address_spans(p, t, &mut spans);
    date_spans(p, t, &mut spans);
    known_spans(t, known, &mut spans);

    Scan {
        norm,
        sensitive,
        personal: resolve(spans),
    }
}

/// Byte ranges of placeholder-looking text (`[person_1]`) in folded `text`.
pub(crate) fn placeholder_like(norm: &Norm) -> Vec<(usize, usize)> {
    patterns()
        .placeholder
        .find_iter(&norm.text)
        .map(|m| (m.start(), m.end()))
        .collect()
}

/// Sorts spans and drops any that overlap an earlier or longer one.
fn resolve(mut spans: Vec<Span>) -> Vec<Span> {
    spans.sort_by_key(|s| (s.start, std::cmp::Reverse(s.end)));
    let mut out: Vec<Span> = Vec::with_capacity(spans.len());
    for s in spans {
        if out.last().is_none_or(|last| s.start >= last.end) {
            out.push(s);
        }
    }
    out
}

/// Number of words in `gap` (whitespace separated).
fn words(gap: &str) -> usize {
    gap.split_whitespace().count()
}

/// Whether some range of `a` lies within `max_words` words of some range of
/// `b` (either order). Both are sorted and do not overlap, so only the
/// nearest neighbour on each side is checked.
fn near(text: &str, a: &[(usize, usize)], b: &[(usize, usize)], max_words: usize) -> bool {
    for &(a_start, a_end) in a {
        // The first range starting at or after the end of `a`.
        let after = b.partition_point(|&(s, _)| s < a_end);
        if let Some(&(s, _)) = b.get(after)
            && words(&text[a_end..s]) <= max_words
        {
            return true;
        }
        // The last range ending at or before the start of `a`.
        let before = b.partition_point(|&(_, e)| e <= a_start);
        if before > 0 && words(&text[b[before - 1].1..a_start]) <= max_words {
            return true;
        }
    }
    false
}

fn ranges(r: &Regex, t: &str) -> Vec<(usize, usize)> {
    r.find_iter(t).map(|m| (m.start(), m.end())).collect()
}

fn money_near_finance(p: &Patterns, t: &str) -> bool {
    let amounts = ranges(&p.amount, t);
    if amounts.is_empty() {
        return false;
    }
    let terms = ranges(&p.finance, t);
    near(t, &amounts, &terms, 6)
}

fn address_spans(p: &Patterns, t: &str, spans: &mut Vec<Span>) {
    let mut addresses = Vec::new();
    for m in p.address.find_iter(t) {
        addresses.push((m.start(), m.end()));
        spans.push(Span {
            start: m.start(),
            end: m.end(),
            kind: Kind::Address,
        });
    }
    if addresses.is_empty() {
        return;
    }
    // A postcode counts only next to an address: it extends that address.
    for r in [&p.zip4, &p.uk_postcode] {
        for m in r.find_iter(t) {
            let Some(&(a_start, _)) = addresses
                .iter()
                .rev()
                .find(|&&(_, e)| e <= m.start() && m.start() - e <= 60)
            else {
                continue;
            };
            spans.push(Span {
                start: a_start,
                end: m.end(),
                kind: Kind::Address,
            });
        }
    }
}

fn date_spans(p: &Patterns, t: &str, spans: &mut Vec<Span>) {
    let dates = ranges(&p.date, t);
    if dates.is_empty() {
        return;
    }
    let keys = ranges(&p.birth, t);
    for &(s, e) in &dates {
        if near(t, &[(s, e)], &keys, 5) {
            spans.push(Span {
                start: s,
                end: e,
                kind: Kind::Date,
            });
        }
    }
}

fn known_spans(t: &str, known: &Known, spans: &mut Vec<Span>) {
    for name in known.names() {
        let mut from = 0;
        while let Some(i) = t[from..].find(name) {
            let start = from + i;
            let end = start + name.len();
            from = start + name.len().max(1);
            if !t[..start]
                .chars()
                .next_back()
                .is_none_or(|c| !c.is_alphanumeric())
            {
                continue;
            }
            if suffix_ok(&t[end..]) {
                spans.push(Span {
                    start,
                    end,
                    kind: Kind::Person,
                });
            }
        }
    }
}

/// After a name: a word boundary, optionally after a possessive or plural.
fn suffix_ok(rest: &str) -> bool {
    let boundary = |s: &str| s.chars().next().is_none_or(|c| !c.is_alphanumeric());
    boundary(rest)
        || ["'s", "s", "'", "es"]
            .iter()
            .any(|suf| rest.strip_prefix(suf).is_some_and(boundary))
}

/// The Luhn check over the digits of `s`; 13 to 19 digits.
fn luhn_ok(s: &str) -> bool {
    let digits: Vec<u32> = s.chars().filter_map(|c| c.to_digit(10)).collect();
    if !(13..=19).contains(&digits.len()) {
        return false;
    }
    let sum: u32 = digits
        .iter()
        .rev()
        .enumerate()
        .map(|(i, &d)| {
            if i % 2 == 1 {
                let x = d * 2;
                if x > 9 { x - 9 } else { x }
            } else {
                d
            }
        })
        .sum();
    sum.is_multiple_of(10)
}

/// IBAN mod-97 check. The candidate may run on into following words, so
/// every prefix of 15 to 34 characters is tried.
fn iban_ok(s: &str) -> bool {
    let compact: Vec<u8> = s.bytes().filter(|b| *b != b' ').collect();
    (15..=compact.len().min(34)).any(|n| mod97(&compact[..n]) == 1)
}

fn mod97(iban: &[u8]) -> u32 {
    let mut rem = 0u32;
    for &b in iban[4..].iter().chain(&iban[..4]) {
        match b {
            b'0'..=b'9' => rem = (rem * 10 + u32::from(b - b'0')) % 97,
            b'a'..=b'z' => rem = (rem * 100 + u32::from(b - b'a') + 10) % 97,
            _ => return 0,
        }
    }
    rem
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn health_term_file_is_clean() {
        let raw: Vec<&str> = HEALTH_TERMS.lines().collect();
        let mut seen = BTreeSet::new();
        for term in &raw {
            assert!(!term.is_empty(), "no blank lines");
            assert_eq!(*term, term.trim(), "no stray spaces: {term}");
            assert!(
                term.chars()
                    .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == ' ' || c == '-'),
                "lower case letters only: {term}"
            );
            assert!(term.len() >= 2, "too short: {term}");
            assert!(seen.insert(*term), "duplicate: {term}");
        }
        assert!(raw.len() > 100);
        for must in ["diabetes", "prescription", "dentist", "blood pressure"] {
            assert!(seen.contains(must), "{must}");
        }
    }

    #[test]
    fn luhn_and_iban() {
        assert!(luhn_ok("4111 1111 1111 1111"));
        assert!(!luhn_ok("4111 1111 1111 1112"));
        assert!(iban_ok("gb82 west 1234 5698 7654 32"));
        assert!(iban_ok("gb82west12345698765432 and more words"));
        assert!(!iban_ok("gb83west12345698765432"));
    }
}
