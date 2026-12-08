//! The privacy guard (ARCHITECTURE section 7, "Privacy guard").
//!
//! An independent check of the plugin's label, and redaction for hosted steps.
//!
//! - [`Guard::assess`] returns the stricter of the plugin's declared class and
//!   the guard's own pattern check ([`detect`]).
//! - [`Guard::allows_hosted`] says whether text of that class may go to a
//!   hosted service (Jev, cloud LLM): `public` and `personal` (after
//!   redaction), never `sensitive`.
//! - [`Guard::redact`] swaps personal values for typed placeholders and
//!   returns a [`Restore`] that swaps them back in the answer.
//!   [`Guard::redact_checked`] also re-assesses the redacted text and refuses
//!   if anything is still detected (fail closed); the ladder uses it.
//!
//! The guard knows the family's names and email addresses ([`Known`]), which
//! it reads from the store through a [`KnownSource`] and caches for a short
//! time. Nothing here ever logs text, spans or values, only counts by type.

mod detect;
mod normalize;

use std::collections::{BTreeMap, BTreeSet};
use std::sync::{Arc, Mutex, OnceLock, RwLock};
use std::time::{Duration, Instant};

use fa_core::DataClass;
use fa_store::Store;
use regex::Regex;

pub use detect::Sensitive;
use detect::{Kind, scan};
use normalize::Norm;

use crate::provider::BoxFuture;

/// How long the guard trusts what it loaded about the family.
pub const KNOWN_TTL: Duration = Duration::from_secs(10);

/// Household names that are everyday words: matching them would turn nearly
/// every text personal. A household called "Home" is not hidden (DECISIONS
/// 331).
const GENERIC_HOUSEHOLD_WORDS: &[&str] = &[
    "home",
    "house",
    "household",
    "family",
    "main",
    "primary",
    "grandparents",
    "grandma",
    "grandpa",
    "parents",
    "kids",
    "children",
    "mom",
    "dad",
    "us",
    "ours",
    "our home",
    "my home",
];

/// The identifiers the server tells the guard about: member names and their
/// parts, and household names. Email addresses of members are kept for
/// checks; the pattern rules catch any address anyway.
#[derive(Debug, Clone, Default)]
pub struct Known {
    names: Vec<String>,
    emails: Vec<String>,
}

impl Known {
    /// Nothing known.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Adds a member: the display name, each part of it (two letters or
    /// more), and the email address.
    pub fn add_member(&mut self, display_name: &str, email: Option<&str>) {
        let full = Norm::new(display_name).text;
        if full.chars().count() >= 2 {
            self.names.push(full.clone());
        }
        for part in full.split(|c: char| c.is_whitespace() || c == '-' || c == '.' || c == ',') {
            let part = part.trim_matches(|c: char| !c.is_alphanumeric());
            if part.chars().count() >= 2 {
                self.names.push(part.to_owned());
            }
        }
        if let Some(email) = email {
            let e = Norm::new(email).text;
            if !e.is_empty() {
                self.emails.push(e);
            }
        }
        self.tidy();
    }

    /// Adds a household name, unless it is an everyday word (see
    /// `GENERIC_HOUSEHOLD_WORDS`).
    pub fn add_household(&mut self, name: &str) {
        let n = Norm::new(name).text;
        if n.chars().count() < 3 || GENERIC_HOUSEHOLD_WORDS.contains(&n.as_str()) {
            return;
        }
        self.names.push(n);
        self.tidy();
    }

    fn tidy(&mut self) {
        let set: BTreeSet<String> = std::mem::take(&mut self.names).into_iter().collect();
        self.names = set.into_iter().collect();
        self.names.sort_by_key(|n| std::cmp::Reverse(n.len()));
        self.emails.sort();
        self.emails.dedup();
    }

    /// Folded names to look for, longest first.
    pub(crate) fn names(&self) -> impl Iterator<Item = &str> {
        self.names.iter().map(String::as_str)
    }

    /// Every folded value the guard hides: names and email addresses.
    #[must_use]
    pub fn values(&self) -> Vec<String> {
        self.names.iter().chain(&self.emails).cloned().collect()
    }

    /// Whether nothing is known.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.names.is_empty() && self.emails.is_empty()
    }
}

/// Where the guard reads the family's identifiers from.
pub trait KnownSource: Send + Sync + std::fmt::Debug {
    /// Loads the current identifiers. The error is a short reason, never text.
    fn load(&self) -> BoxFuture<'_, Result<Known, String>>;
}

/// Reads members and households from the store.
#[derive(Debug, Clone)]
pub struct StoreKnown(pub Store);

impl KnownSource for StoreKnown {
    fn load(&self) -> BoxFuture<'_, Result<Known, String>> {
        Box::pin(async move {
            let members = self.0.members().list().await.map_err(|e| e.to_string())?;
            let households = self
                .0
                .households()
                .list()
                .await
                .map_err(|e| e.to_string())?;
            let mut known = Known::new();
            for m in &members {
                known.add_member(&m.name, m.email.as_deref());
            }
            for h in &households {
                known.add_household(&h.name);
            }
            Ok(known)
        })
    }
}

/// The redacted text could not be made safe.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum Refused {
    /// The check after redaction still found personal or sensitive data.
    #[error("redaction left something detectable")]
    StillDetected,
}

/// What the pattern rules found, as counts and categories only.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Assessment {
    /// The stricter of the declared class and the detected one.
    pub class: DataClass,
    /// Sensitive categories found.
    pub sensitive: BTreeSet<Sensitive>,
    /// How many personal values were found.
    pub personal: usize,
}

/// Swaps placeholders in a hosted answer back to the real values.
#[derive(Debug, Clone, Default)]
pub struct Restore {
    pairs: Vec<(String, String)>,
}

impl Restore {
    /// A restore that changes nothing.
    #[must_use]
    pub fn identity() -> Self {
        Self::default()
    }

    /// A restore for `(placeholder, original)` pairs.
    #[must_use]
    pub fn from_pairs(pairs: Vec<(String, String)>) -> Self {
        Self { pairs }
    }

    /// `text` with every placeholder the guard issued replaced by its
    /// original, in one pass (an original is never searched again). A
    /// placeholder the guard did not issue is left as it is.
    #[must_use]
    pub fn apply(&self, text: &str) -> String {
        if self.pairs.is_empty() {
            return text.to_owned();
        }
        static PLACEHOLDER: OnceLock<Regex> = OnceLock::new();
        let re = PLACEHOLDER
            .get_or_init(|| Regex::new(r"\[[A-Z]+_[0-9]+\]").expect("a built-in pattern compiles"));
        re.replace_all(text, |c: &regex::Captures<'_>| {
            let found = &c[0];
            self.pairs
                .iter()
                .find(|(p, _)| p == found)
                .map_or_else(|| found.to_owned(), |(_, original)| original.clone())
        })
        .into_owned()
    }

    /// Whether any placeholder was issued.
    #[must_use]
    pub fn is_identity(&self) -> bool {
        self.pairs.is_empty()
    }
}

#[derive(Debug)]
struct State {
    known: RwLock<Arc<Known>>,
    source: Option<Arc<dyn KnownSource>>,
    loaded_at: Mutex<Option<Instant>>,
    ttl: Duration,
}

/// The privacy guard. Cheap to clone; clones share what they know.
#[derive(Debug, Clone)]
pub struct Guard {
    state: Arc<State>,
}

impl Default for Guard {
    fn default() -> Self {
        Self::new()
    }
}

impl Guard {
    /// A guard that knows nobody (pattern rules only). Tests and tools.
    #[must_use]
    pub fn new() -> Self {
        Self::build(Known::new(), None)
    }

    /// A guard with a fixed list of identifiers.
    #[must_use]
    pub fn with_known(known: Known) -> Self {
        Self::build(known, None)
    }

    /// A guard that reads identifiers from `source` and refreshes them every
    /// [`KNOWN_TTL`]. Until the first load succeeds it lets nothing go to a
    /// hosted service (fail closed).
    #[must_use]
    pub fn with_source(source: Arc<dyn KnownSource>) -> Self {
        Self::build(Known::new(), Some(source))
    }

    /// A guard that reads identifiers from the store.
    #[must_use]
    pub fn with_store(store: Store) -> Self {
        Self::with_source(Arc::new(StoreKnown(store)))
    }

    fn build(known: Known, source: Option<Arc<dyn KnownSource>>) -> Self {
        Self {
            state: Arc::new(State {
                known: RwLock::new(Arc::new(known)),
                source,
                loaded_at: Mutex::new(None),
                ttl: KNOWN_TTL,
            }),
        }
    }

    /// Replaces what the guard knows.
    pub fn set_known(&self, known: Known) {
        *self
            .state
            .known
            .write()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = Arc::new(known);
        *self.lock_loaded() = Some(Instant::now());
    }

    /// Makes the next [`refresh`](Self::refresh) reload, whatever the age of
    /// the cache. Call it when members or households change.
    pub fn invalidate(&self) {
        if self.state.source.is_some() {
            // Keep the old list in use, but treat it as stale.
            let mut loaded = self.lock_loaded();
            if let Some(t) = *loaded {
                *loaded = Some(t.checked_sub(self.state.ttl * 2).unwrap_or(t));
            }
        }
    }

    fn lock_loaded(&self) -> std::sync::MutexGuard<'_, Option<Instant>> {
        self.state
            .loaded_at
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    /// Reloads the family's identifiers if the cache is older than the TTL.
    /// A failed load keeps the old list (a warning, no detail of the data).
    pub async fn refresh(&self) {
        let Some(source) = &self.state.source else {
            return;
        };
        let stale = self
            .lock_loaded()
            .is_none_or(|t| t.elapsed() >= self.state.ttl);
        if !stale {
            return;
        }
        match source.load().await {
            Ok(known) => self.set_known(known),
            Err(reason) => tracing::warn!(reason, "privacy guard could not reload the family list"),
        }
    }

    fn ready(&self) -> bool {
        self.state.source.is_none() || self.lock_loaded().is_some()
    }

    fn known(&self) -> Arc<Known> {
        Arc::clone(
            &self
                .state
                .known
                .read()
                .unwrap_or_else(std::sync::PoisonError::into_inner),
        )
    }

    /// The class `text` is treated as: the stricter of the plugin's
    /// `declared` label and the guard's own check.
    #[must_use]
    pub fn assess(&self, text: &str, declared: DataClass) -> DataClass {
        self.assess_detail(text, declared).class
    }

    /// Like [`assess`](Self::assess), with the categories found.
    #[must_use]
    pub fn assess_detail(&self, text: &str, declared: DataClass) -> Assessment {
        let found = scan(text, &self.known());
        let detected = if !found.sensitive.is_empty() {
            DataClass::Sensitive
        } else if !found.personal.is_empty() {
            DataClass::Personal
        } else {
            DataClass::Public
        };
        let class = declared.stricter(detected);
        if class > declared {
            // Categories and counts only, never text.
            tracing::debug!(
                sensitive = ?found.sensitive,
                personal = found.personal.len(),
                "privacy guard raised the class"
            );
        }
        Assessment {
            class,
            sensitive: found.sensitive,
            personal: found.personal.len(),
        }
    }

    /// Whether text assessed as `class` may go to a hosted service, once
    /// redacted. Sensitive never may; neither may anything while the guard
    /// has not yet loaded the family list.
    #[must_use]
    pub fn allows_hosted(&self, class: DataClass) -> bool {
        class != DataClass::Sensitive && self.ready()
    }

    /// `text` with personal values swapped for placeholders, and the way
    /// back. Text that already looks like a placeholder is neutralised first
    /// (its square brackets become parentheses), so the answer cannot be
    /// steered into restoring a value. Use [`redact_checked`](Self::redact_checked)
    /// before sending anything out.
    #[must_use]
    pub fn redact(&self, text: &str) -> (String, Restore) {
        let known = self.known();
        let found = scan(text, &known);
        let norm = &found.norm;

        enum Edit {
            Hide(Kind),
            Neutralise,
        }
        let mut edits: Vec<(usize, usize, Edit)> = found
            .personal
            .iter()
            .map(|s| (s.start, s.end, Edit::Hide(s.kind)))
            .collect();
        for (s, e) in detect::placeholder_like(norm) {
            if !found.personal.iter().any(|p| p.start < e && s < p.end) {
                edits.push((s, e, Edit::Neutralise));
            }
        }
        edits.sort_by_key(|(s, ..)| *s);

        let mut out = String::with_capacity(text.len());
        let mut cursor = 0;
        let mut issued: BTreeMap<(Kind, String), String> = BTreeMap::new();
        let mut counts: BTreeMap<Kind, usize> = BTreeMap::new();
        let mut pairs = Vec::new();
        for (s, e, edit) in edits {
            let (os, oe) = norm.original_range(s, e);
            let os = os.max(cursor);
            if oe <= os {
                continue;
            }
            out.push_str(&text[cursor..os]);
            cursor = oe;
            match edit {
                Edit::Neutralise => {
                    let inner = norm.text[s + 1..e - 1].to_uppercase();
                    out.push('(');
                    out.push_str(&inner);
                    out.push(')');
                }
                Edit::Hide(kind) => {
                    let key = (kind, norm.text[s..e].to_owned());
                    let placeholder = issued.entry(key).or_insert_with(|| {
                        let n = counts.entry(kind).or_insert(0);
                        *n += 1;
                        let p = format!("[{}_{n}]", kind.tag());
                        pairs.push((p.clone(), text[os..oe].to_owned()));
                        p
                    });
                    out.push_str(placeholder);
                }
            }
        }
        out.push_str(&text[cursor..]);
        if !counts.is_empty() {
            tracing::debug!(
                summary = %counts
                    .iter()
                    .map(|(k, n)| format!("{n} {}", k.tag().to_lowercase()))
                    .collect::<Vec<_>>()
                    .join(", "),
                "privacy guard redacted"
            );
        }
        (out, Restore::from_pairs(pairs))
    }

    /// [`redact`](Self::redact), then check the result again. If anything
    /// personal or sensitive is still detected the text is refused.
    pub fn redact_checked(&self, text: &str) -> Result<(String, Restore), Refused> {
        let (redacted, restore) = self.redact(text);
        if self.assess(&redacted, DataClass::Public) == DataClass::Public {
            Ok((redacted, restore))
        } else {
            tracing::debug!("privacy guard refused: redaction left something detectable");
            Err(Refused::StillDetected)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn family() -> Guard {
        let mut k = Known::new();
        k.add_member("Anna Lee", Some("Anna@Example.org"));
        k.add_household("The Lee Home");
        k.add_household("Home");
        Guard::with_known(k)
    }

    #[test]
    fn the_stricter_class_wins() {
        let g = family();
        assert_eq!(g.assess("plain text", DataClass::Public), DataClass::Public);
        assert_eq!(
            g.assess("plain text", DataClass::Sensitive),
            DataClass::Sensitive
        );
        assert_eq!(g.assess("ask Anna", DataClass::Public), DataClass::Personal);
        assert_eq!(
            g.assess("my diabetes", DataClass::Public),
            DataClass::Sensitive
        );
    }

    #[test]
    fn hosted_never_takes_sensitive() {
        let g = family();
        assert!(g.allows_hosted(DataClass::Public));
        assert!(g.allows_hosted(DataClass::Personal));
        assert!(!g.allows_hosted(DataClass::Sensitive));
    }

    #[test]
    fn redacts_and_restores() {
        let g = family();
        let (out, restore) = g.redact("Anna's mail is anna@example.org, call Anna Lee.");
        assert_eq!(out, "[PERSON_1]'s mail is [EMAIL_1], call [PERSON_2].");
        assert_eq!(
            restore.apply("Tell [PERSON_1] ([EMAIL_1]); [PERSON_9] too"),
            "Tell Anna (anna@example.org); [PERSON_9] too"
        );
    }

    #[test]
    fn everyday_household_names_are_not_known() {
        let g = family();
        assert_eq!(
            g.assess("we are at home", DataClass::Public),
            DataClass::Public
        );
        assert_eq!(
            g.assess("the lee home is cold", DataClass::Public),
            DataClass::Personal
        );
    }

    #[test]
    fn restore_is_one_pass() {
        let r = Restore::from_pairs(vec![
            ("[PERSON_1]".into(), "[PERSON_2]".into()),
            ("[PERSON_2]".into(), "Bob".into()),
        ]);
        assert_eq!(r.apply("[PERSON_1] [PERSON_2]"), "[PERSON_2] Bob");
    }

    #[tokio::test]
    async fn a_guard_with_a_source_fails_closed_until_it_loads() {
        #[derive(Debug)]
        struct Bad;
        impl KnownSource for Bad {
            fn load(&self) -> BoxFuture<'_, Result<Known, String>> {
                Box::pin(async { Err("down".to_owned()) })
            }
        }
        #[derive(Debug)]
        struct Good;
        impl KnownSource for Good {
            fn load(&self) -> BoxFuture<'_, Result<Known, String>> {
                Box::pin(async {
                    let mut k = Known::new();
                    k.add_member("Bob Stone", None);
                    Ok(k)
                })
            }
        }
        let bad = Guard::with_source(Arc::new(Bad));
        bad.refresh().await;
        assert!(!bad.allows_hosted(DataClass::Public));
        let good = Guard::with_source(Arc::new(Good));
        assert!(!good.allows_hosted(DataClass::Public));
        good.refresh().await;
        assert!(good.allows_hosted(DataClass::Public));
        assert_eq!(
            good.assess("hi bob", DataClass::Public),
            DataClass::Personal
        );
    }
}
