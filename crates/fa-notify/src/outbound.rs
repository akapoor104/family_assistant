//! What may leave the server.
//!
//! This is the single place that turns an inbox item into the text an
//! outside channel carries (CLAUDE.md rule 6, DECISIONS 25). Every outside
//! channel (email, web push, the digest, and any future one) must build its
//! message from [`outbound`], never from the item directly.
//!
//! - `public` and `personal` items go out with their title and body.
//! - `sensitive` items go out under a generic title taken from the plugin's
//!   family, with a fixed body and a link back into the app. The item's real
//!   title, body, link parameters and amounts never appear. The one exception
//!   is a `public_title` the sender supplied for that purpose.

use fa_core::DataClass;
use serde::{Deserialize, Serialize};
use serde_json::Value;

/// Fixed body of a sensitive item outside the app.
pub const GENERIC_BODY: &str = "Open Family Assistant to see the details.";

/// Longest body in a push or email, in characters.
const MAX_OUTBOUND_BODY: usize = 300;

/// The text of an item as stored (sealed at rest).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Content {
    /// Full title.
    pub title: String,
    /// Full body.
    pub body: String,
    /// Link object.
    #[serde(default)]
    pub link: Option<Value>,
    /// A title safe to send outside for a sensitive item.
    #[serde(default)]
    pub public_title: Option<String>,
}

/// What an outside channel may carry.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Outbound {
    /// Title or subject.
    pub title: String,
    /// Body text.
    pub body: String,
    /// Where the message leads: the inbox in the app.
    pub url: String,
}

/// The generic title for a plugin family. Unknown families get the plain
/// "Reminder", so a new plugin cannot leak its name or topic.
#[must_use]
pub fn generic_title(category: Option<&str>) -> &'static str {
    match category {
        Some("health") => "Health reminder",
        Some("money") => "Money reminder",
        _ => "Reminder",
    }
}

fn clip(text: &str, max: usize) -> String {
    let clean: String = text
        .chars()
        .map(|c| if c.is_control() && c != '\n' { ' ' } else { c })
        .collect();
    if clean.chars().count() <= max {
        clean
    } else {
        let mut cut: String = clean.chars().take(max.saturating_sub(1)).collect();
        cut.push('…');
        cut
    }
}

/// Builds the outside form of an item. `app_url` is the family's public URL.
#[must_use]
pub fn outbound(
    class: DataClass,
    category: Option<&str>,
    content: &Content,
    app_url: &str,
) -> Outbound {
    let url = format!("{}/inbox", app_url.trim_end_matches('/'));
    match class {
        DataClass::Sensitive => Outbound {
            title: content
                .public_title
                .as_deref()
                .filter(|t| !t.trim().is_empty())
                .map_or_else(|| generic_title(category).to_owned(), |t| clip(t, 100)),
            body: GENERIC_BODY.to_owned(),
            url,
        },
        DataClass::Public | DataClass::Personal => Outbound {
            title: clip(&content.title, 100),
            body: clip(&content.body, MAX_OUTBOUND_BODY),
            url,
        },
    }
}

/// The plain-text email body for one item.
#[must_use]
pub fn email_text(o: &Outbound) -> String {
    format!("{}\n\nOpen the app: {}\n", o.body, o.url)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn content() -> Content {
        Content {
            title: "Rent due: $2,450".into(),
            body: "Account 1234 is overdrawn".into(),
            link: Some(
                serde_json::json!({"plugin":"spend-bills","view":"bill","params":{"id":"b1"}}),
            ),
            public_title: None,
        }
    }

    #[test]
    fn sensitive_items_get_a_generic_title_and_fixed_body() {
        let o = outbound(
            DataClass::Sensitive,
            Some("money"),
            &content(),
            "https://family.example.org/",
        );
        assert_eq!(o.title, "Money reminder");
        assert_eq!(o.body, GENERIC_BODY);
        assert_eq!(o.url, "https://family.example.org/inbox");
        let all = format!("{} {} {}", o.title, o.body, o.url);
        assert!(!all.contains("2,450") && !all.contains("1234") && !all.contains("bill"));
        assert_eq!(generic_title(Some("health")), "Health reminder");
        assert_eq!(generic_title(Some("vehicles")), "Reminder");
        assert_eq!(generic_title(None), "Reminder");
    }

    #[test]
    fn a_vouched_public_title_may_replace_the_generic_one() {
        let mut c = content();
        c.public_title = Some("Pay a bill".into());
        let o = outbound(DataClass::Sensitive, Some("money"), &c, "https://x.org");
        assert_eq!(o.title, "Pay a bill");
        assert_eq!(o.body, GENERIC_BODY);
    }

    #[test]
    fn personal_items_keep_their_title() {
        let c = Content {
            title: "Pick up Sam at 4".into(),
            body: "School gate".into(),
            link: None,
            public_title: None,
        };
        let o = outbound(DataClass::Personal, None, &c, "https://x.org");
        assert_eq!(o.title, "Pick up Sam at 4");
        assert_eq!(o.body, "School gate");
    }
}
