//! Everything that may leave the server in a question: the one place where
//! an outbound request to `decide` is built.
//!
//! The rule (CLAUDE.md rule 6, DECISIONS 520 to 523): a request carries an
//! age, interests, a budget band, a category and the kind of thing wanted,
//! and nothing else. It is built from structured fields, never from a free
//! text field as it was typed. Free text that must be used (interests, an
//! item such as "stand mixer") goes through [`clean_phrase`], which keeps a
//! word only if it is plain lowercase: a capital letter is how a name looks,
//! so capitalised words are left out, as are words that match anything the
//! member entered as a person label, words with digits and symbols around
//! them (emails, phone numbers, addresses) and anything long.
//!
//! The guard in `fa-gateway` also redacts the names of family members, but
//! it cannot know a friend or a teacher (DECISIONS 343), so this is the first
//! line and the request is labelled `public` only because of it.

/// Most interests sent.
pub const MAX_INTERESTS: usize = 6;
/// Most words in one interest or item phrase.
pub const MAX_WORDS: usize = 3;
/// Longest word kept, in characters.
const MAX_WORD_CHARS: usize = 20;

/// The categories a request may name. A category is chosen from this list,
/// never typed, so it cannot carry a name.
pub const CATEGORIES: [&str; 8] = [
    "toys",
    "books",
    "electronics",
    "clothing",
    "home",
    "sports",
    "games",
    "other",
];

/// `category` if it is one of [`CATEGORIES`], else `other`.
#[must_use]
pub fn category_or_other(category: &str) -> &'static str {
    CATEGORIES
        .iter()
        .copied()
        .find(|c| *c == category)
        .unwrap_or("other")
}

/// The lowercase words of the given labels (a person label, a plan name, a
/// member's name), so that [`clean_phrase`] drops them even when typed in
/// lowercase.
#[must_use]
pub fn forbidden_words(labels: &[&str]) -> Vec<String> {
    let mut out = Vec::new();
    for label in labels {
        for word in label.split(|c: char| !c.is_alphanumeric()) {
            let word = word.to_lowercase();
            if word.chars().count() >= 2 && !out.contains(&word) {
                out.push(word);
            }
        }
    }
    out
}

fn is_forbidden(word: &str, forbidden: &[String]) -> bool {
    let plain = [Some(word), word.strip_suffix('s'), word.strip_suffix("es")];
    plain
        .into_iter()
        .flatten()
        .any(|w| forbidden.iter().any(|f| f == w))
}

/// Whether a word, as typed, may be sent: lowercase letters, digits and
/// hyphens only, starting with a letter or a digit, with a letter in it
/// unless it is a short number (an age or a size), and not a label word.
fn keep_word(raw: &str, forbidden: &[String]) -> Option<String> {
    let word = raw.trim_matches(|c: char| ".,;:!?()\"'".contains(c));
    let chars = word.chars().count();
    if chars == 0 || chars > MAX_WORD_CHARS {
        return None;
    }
    let first_ok = word
        .chars()
        .next()
        .is_some_and(|c| c.is_ascii_lowercase() || c.is_ascii_digit());
    let all_ok = word
        .chars()
        .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-');
    if !first_ok || !all_ok {
        return None;
    }
    let digits = word.chars().filter(char::is_ascii_digit).count();
    // Long digit runs look like phone or account numbers.
    if digits > 4 {
        return None;
    }
    if is_forbidden(word, forbidden) {
        return None;
    }
    Some(word.to_owned())
}

/// A short phrase made only of safe words, at most [`MAX_WORDS`] of them,
/// or `""`.
#[must_use]
pub fn clean_phrase(text: &str, forbidden: &[String]) -> String {
    text.split_whitespace()
        .filter_map(|w| keep_word(w, forbidden))
        .take(MAX_WORDS)
        .collect::<Vec<_>>()
        .join(" ")
}

/// A comma separated list of interests, each cleaned, at most
/// [`MAX_INTERESTS`], without repeats.
#[must_use]
pub fn clean_interests(text: &str, forbidden: &[String]) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for part in text.split([',', ';', '\n']) {
        let phrase = clean_phrase(part, forbidden);
        if !phrase.is_empty() && !out.contains(&phrase) {
            out.push(phrase);
        }
        if out.len() == MAX_INTERESTS {
            break;
        }
    }
    out
}

/// A budget as a band, so an exact amount is never sent.
#[must_use]
pub fn budget_band(amount: f64) -> &'static str {
    match amount {
        a if a < 25.0 => "under 25",
        a if a < 50.0 => "25 to 50",
        a if a < 100.0 => "50 to 100",
        a if a < 250.0 => "100 to 250",
        a if a < 500.0 => "250 to 500",
        _ => "over 500",
    }
}

/// The structured fields a gift question is built from. Nothing here is
/// free text as typed: interests are already cleaned, the category is from
/// the fixed list and the band comes from [`budget_band`].
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Brief {
    /// Age the person is or is turning.
    pub age: Option<u32>,
    /// Cleaned interests.
    pub interests: Vec<String>,
    /// A band from [`budget_band`].
    pub budget_band: Option<&'static str>,
    /// One of [`CATEGORIES`], or `None`.
    pub category: Option<&'static str>,
}

/// The research question for a gift. The one function that builds it.
#[must_use]
pub fn gift_question(brief: &Brief) -> String {
    let who = match brief.age {
        Some(age) => format!("a {age}-year-old"),
        None => "someone".to_owned(),
    };
    let mut q = format!("Gift ideas for {who}");
    if !brief.interests.is_empty() {
        q.push_str(&format!(" who likes {}", brief.interests.join(", ")));
    }
    q.push('.');
    if let Some(band) = brief.budget_band {
        q.push_str(&format!(" Budget: {band}."));
    }
    if let Some(category) = brief.category.filter(|c| *c != "other") {
        q.push_str(&format!(" Category: {category}."));
    }
    q.push_str(
        " Suggest a few specific, widely available products with a typical price range and where they are sold. Give sources.",
    );
    q
}

/// The research question for a bargain: a cleaned item phrase and, when
/// there is a target, its band.
#[must_use]
pub fn bargain_question(item: &str, target_band: Option<&str>) -> String {
    let mut q = format!("Current typical prices and good deals for {item}.");
    if let Some(band) = target_band {
        q.push_str(&format!(" Price range of interest: {band}."));
    }
    q.push_str(" Say where it is sold and when the price was seen. Give sources.");
    q
}

#[cfg(test)]
mod tests {
    use super::*;

    fn forbidden() -> Vec<String> {
        forbidden_words(&["Emma", "Emma's 11th birthday", "Aunt Priya"])
    }

    #[test]
    fn capitalised_words_are_left_out() {
        assert_eq!(clean_phrase("Robotics", &[]), "");
        assert_eq!(clean_phrase("robot kits for Emma", &[]), "robot kits for");
        assert_eq!(clean_phrase("lego Technic", &[]), "lego");
    }

    #[test]
    fn label_words_are_left_out_even_in_lowercase() {
        let f = forbidden();
        assert_eq!(clean_phrase("emma", &f), "");
        assert_eq!(clean_phrase("priya", &f), "");
        assert_eq!(clean_phrase("emmas", &f), "");
        assert_eq!(clean_phrase("telescope for emma", &f), "telescope for");
    }

    #[test]
    fn symbols_digits_and_long_words_are_left_out() {
        assert_eq!(clean_phrase("emma@example.com", &[]), "");
        assert_eq!(clean_phrase("call 5551234567 now", &[]), "call now");
        assert_eq!(clean_phrase("emma's", &[]), "");
        assert_eq!(clean_phrase("https://x.test/emma", &[]), "");
        assert_eq!(clean_phrase("abcdefghijklmnopqrstuvwxyz", &[]), "");
    }

    #[test]
    fn phrases_and_lists_are_bounded() {
        assert_eq!(clean_phrase("a b c d e", &[]), "a b c");
        let list = clean_interests("one, two, three, four, five, six, seven, one", &[]);
        assert_eq!(list.len(), MAX_INTERESTS);
        assert_eq!(
            clean_interests("robotics, Minecraft, board games", &[]),
            vec!["robotics".to_owned(), "board games".to_owned()]
        );
    }

    #[test]
    fn the_budget_is_a_band_not_an_amount() {
        assert_eq!(budget_band(49.99), "25 to 50");
        assert_eq!(budget_band(50.0), "50 to 100");
        assert_eq!(budget_band(10_000.0), "over 500");
    }

    #[test]
    fn categories_come_from_the_list() {
        assert_eq!(category_or_other("toys"), "toys");
        assert_eq!(category_or_other("Emma's things"), "other");
    }

    #[test]
    fn a_gift_question_has_age_interests_band_and_category_only() {
        let f = forbidden();
        let brief = Brief {
            age: Some(10),
            interests: clean_interests("robotics, Emma likes lego, minecraft", &f),
            budget_band: Some(budget_band(48.0)),
            category: Some(category_or_other("toys")),
        };
        let q = gift_question(&brief);
        assert!(q.starts_with(
            "Gift ideas for a 10-year-old who likes robotics, likes lego, minecraft."
        ));
        assert!(q.contains("Budget: 25 to 50."));
        assert!(q.contains("Category: toys."));
        assert!(!q.contains("48"));
    }

    #[test]
    fn no_person_label_plan_name_or_member_entered_name_reaches_a_question() {
        // What the member typed: a person label, a plan name, names inside
        // free text fields, in several spellings.
        let labels = ["Emma", "Emma's 11th birthday party", "Nana Priya"];
        let f = forbidden_words(&labels);
        let interests = "Robotics, emma's lego, EMMA, priya loves it, space, Mr Patel's class, nana, kits for emma@example.com";
        let item = "Emma's stand mixer from Priya";
        let brief = Brief {
            age: Some(11),
            interests: clean_interests(interests, &f),
            budget_band: Some(budget_band(60.0)),
            category: Some(category_or_other("Emma")),
        };
        let questions = [
            gift_question(&brief),
            bargain_question(&clean_phrase(item, &f), Some(budget_band(250.0))),
        ];
        for q in &questions {
            let lower = q.to_lowercase();
            for banned in ["emma", "priya", "nana", "patel", "party", "@", "example"] {
                assert!(!lower.contains(banned), "{banned} reached the request: {q}");
            }
        }
        assert_eq!(
            questions[1],
            "Current typical prices and good deals for stand mixer from. Price range of interest: 250 to 500. Say where it is sold and when the price was seen. Give sources."
        );
    }
}
