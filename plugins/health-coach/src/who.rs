//! Who the screen is for: the presentation and the goals that fit.
//!
//! A child may use the plugin alone (Kid mode) or a guardian may set it up
//! for them (the viewer is the guardian, the subject the child). Either way
//! the habits offered are the kid-suitable ones and the words are friendly:
//! the profile is a child's when the viewer is a child or in Kid mode, when
//! the member's settings say so, or when the health file shows a birth year
//! that makes them under 13.

use fa_plugin_sdk::prelude::*;
use fa_plugin_sdk::summary_files::health::Health;

use crate::coach::{Audience, Voice};
use crate::model::Settings;

/// The age below which the profile is a child's.
const CHILD_UNDER: i32 = 13;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Who {
    /// A child's profile: kid-suitable habits, friendly words, no measures.
    pub kid: bool,
    /// Senior mode: larger, simpler, fewer items.
    pub senior: bool,
    pub voice: Voice,
    pub audience: Audience,
}

impl Who {
    pub fn new(cx: &Ctx, settings: &Settings, health: Option<&Health>) -> Self {
        let year: Option<i32> = cx.today().get(..4).and_then(|y| y.parse().ok());
        let young = match (year, health.and_then(|h| h.birth_year)) {
            (Some(now), Some(born)) => now - i32::from(born) < CHILD_UNDER,
            _ => false,
        };
        let kid = cx.mode == "kid" || cx.role == "child" || settings.kid || young;
        let senior = cx.mode == "senior";
        let tone = health
            .and_then(|h| h.preferences.as_ref())
            .and_then(|p| p.tone)
            .map(|t| t.as_str());
        Self {
            kid,
            senior,
            voice: Voice::pick(tone, kid),
            audience: if kid {
                Audience::Child
            } else if senior {
                Audience::Senior
            } else {
                Audience::Adult
            },
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cx(mode: &str, role: &str) -> Ctx {
        Ctx {
            viewer: "m_a1".into(),
            subject: "m_a1".into(),
            role: role.into(),
            mode: mode.into(),
            now: "2027-01-04T08:00:00Z".into(),
            timezone: "UTC".into(),
        }
    }

    #[test]
    fn a_child_is_a_child_by_mode_role_setting_or_age() {
        let s = Settings::default();
        assert!(Who::new(&cx("kid", "child"), &s, None).kid);
        assert!(Who::new(&cx("standard", "child"), &s, None).kid);
        assert!(!Who::new(&cx("standard", "adult"), &s, None).kid);
        let marked = Settings { kid: true, ..s };
        let w = Who::new(&cx("standard", "adult"), &marked, None);
        assert!(w.kid);
        assert_eq!(w.voice, Voice::Kid);
        assert_eq!(w.audience, Audience::Child);
    }

    #[test]
    fn senior_mode_is_a_senior_adult() {
        let w = Who::new(&cx("senior", "adult"), &Settings::default(), None);
        assert!(w.senior && !w.kid);
        assert_eq!(w.audience, Audience::Senior);
        assert_eq!(w.voice, Voice::Gentle);
    }
}
