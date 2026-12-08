//! The coaching rules: habit ideas from the health summary file, the
//! encouragement text that is always available, and the optional request to
//! the local model for friendlier wording. All of it works with `decide`
//! unavailable (CLAUDE.md rule 7); the model only rewords.
//!
//! Nothing here is medical advice, and nothing here is AI. The ideas are
//! plain comparisons with starting points that only decide which habit to
//! *offer*; the member decides what to keep.

use fa_plugin_sdk::summary_files::health::{Health, Mobility, Rating};

use crate::model::Kind;

// Starting points for offering an idea. They are not guidelines or targets:
// below them the plugin offers a habit, nothing more (DECISIONS 553).
const LOW_ACTIVE_MINUTES_PER_WEEK: u32 = 90;
const SHORT_SLEEP_HOURS: f64 = 7.0;
const LOW_WATER_CUPS: u8 = 6;

/// A habit worth offering, with a gentle reason that quotes no figure.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Suggestion {
    pub kind: Kind,
    pub reason: &'static str,
}

/// Habit ideas from the member's health file. Rules only.
pub fn suggest(h: &Health) -> Vec<Suggestion> {
    let mut out = Vec::new();
    let limited = h
        .activity
        .as_ref()
        .and_then(|a| a.mobility)
        .is_some_and(|m| matches!(m, Mobility::Wheelchair | Mobility::Limited));
    if let Some(a) = &h.activity {
        if a.active_minutes_per_week
            .is_some_and(|m| m < LOW_ACTIVE_MINUTES_PER_WEEK)
            && !limited
        {
            out.push(Suggestion {
                kind: Kind::Walking,
                reason: "Short walks are an easy way to move a little more.",
            });
        }
        if a.strength_sessions_per_week == Some(0) {
            out.push(Suggestion {
                kind: Kind::Strength,
                reason: if limited {
                    "Gentle exercises, seated if you like, can help you stay strong."
                } else {
                    "A couple of gentle strength sessions a week can help you stay strong."
                },
            });
        }
    }
    if let Some(s) = &h.sleep
        && (s.typical_hours.is_some_and(|x| x < SHORT_SLEEP_HOURS)
            || s.quality.is_some_and(|q| q == Rating::Poor))
    {
        out.push(Suggestion {
            kind: Kind::Sleep,
            reason: "A steady sleep routine can make nights easier.",
        });
    }
    if h.nutrition
        .as_ref()
        .and_then(|n| n.water_cups_per_day)
        .is_some_and(|c| c < LOW_WATER_CUPS)
    {
        out.push(Suggestion {
            kind: Kind::Water,
            reason: "Keeping a glass of water close makes it easy to drink more.",
        });
    }
    out
}

/// The habits offered to a child: always the same few (no file is read).
pub fn kid_suggestions() -> Vec<Suggestion> {
    vec![
        Suggestion {
            kind: Kind::Play,
            reason: "Run, jump and play outside!",
        },
        Suggestion {
            kind: Kind::Water,
            reason: "Water helps you feel good all day.",
        },
        Suggestion {
            kind: Kind::Bedtime,
            reason: "Going to bed on time helps you wake up happy.",
        },
    ]
}

/// How the coach sounds.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Voice {
    Gentle,
    Direct,
    Cheerful,
    Kid,
}

impl Voice {
    /// From the health file's tone (`gentle`, `direct`, `cheerful`), or a
    /// child's friendly voice. Gentle when nothing is chosen.
    pub fn pick(tone: Option<&str>, kid: bool) -> Self {
        if kid {
            return Self::Kid;
        }
        match tone {
            Some("direct") => Self::Direct,
            Some("cheerful") => Self::Cheerful,
            _ => Self::Gentle,
        }
    }

    fn word(self) -> &'static str {
        match self {
            Self::Gentle => "gentle and calm",
            Self::Direct => "short and straightforward",
            Self::Cheerful => "cheerful",
            Self::Kid => "friendly and playful, for a young child",
        }
    }
}

/// Where a habit stands, for choosing words.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Situation {
    /// Nothing recorded yet.
    Fresh,
    /// Done today.
    Done { streak: u32 },
    /// A streak is running and today is still open.
    Open { streak: u32 },
    /// A milestone streak was just reached today.
    Milestone { streak: u32 },
    /// It lapsed; a fresh start is welcome.
    Restart,
}

/// The encouragement text that is always available. `unit` is `day(s)` or
/// `week(s)`. It never names the habit.
pub fn message(sit: Situation, voice: Voice, unit: &str) -> String {
    use Situation::{Done, Fresh, Milestone, Open, Restart};
    use Voice::{Cheerful, Direct, Gentle, Kid};
    match (sit, voice) {
        (Fresh, Gentle) => {
            "A small start is a good start. Tap it off when you have done it today.".into()
        }
        (Fresh, Direct) => "Do it today, then tap it off.".into(),
        (Fresh, Cheerful) => "Ready when you are! Tap it off after today's go.".into(),
        (Fresh, Kid) => "Ready to start? Tap the star when you are done!".into(),

        (Done { streak }, v) if streak >= 2 => {
            let tail = format!("That is {streak} {unit} in a row.");
            match v {
                Gentle => format!("Well done. Today is taken care of. {tail}"),
                Direct => format!("Done for today. {tail}"),
                Cheerful => format!("Brilliant, you did it again! {tail}"),
                Kid => format!("Hooray, you did it! {tail}"),
            }
        }
        (Done { .. }, Gentle) => "Well done. Today is taken care of.".into(),
        (Done { .. }, Direct) => "Done for today.".into(),
        (Done { .. }, Cheerful) => "Brilliant, you did it!".into(),
        (Done { .. }, Kid) => "Hooray, you did it!".into(),

        (Open { streak }, Gentle) => {
            format!("You have {streak} {unit} in a row. There is still time today.")
        }
        (Open { streak }, Direct) => format!("{streak} {unit} in a row. Keep it going today."),
        (Open { streak }, Cheerful) => {
            format!("{streak} {unit} in a row! Let's keep it rolling today.")
        }
        (Open { streak }, Kid) => format!("{streak} {unit} in a row! Can you do it today too?"),

        (Milestone { streak }, Gentle) => {
            format!("{streak} {unit} in a row. A real habit is forming.")
        }
        (Milestone { streak }, Direct) => format!("{streak} {unit} in a row. Well done."),
        (Milestone { streak }, Cheerful) => format!("{streak} {unit} in a row! What a star!"),
        (Milestone { streak }, Kid) => format!("{streak} {unit} in a row! You are amazing!"),

        (Restart, Gentle) => "A fresh start is fine. Pick it up whenever you are ready.".into(),
        (Restart, Direct) => "New start. Do it today.".into(),
        (Restart, Cheerful) => "A new start is a good start! Today is a great day for it.".into(),
        (Restart, Kid) => "Let's start again today. You can do it!".into(),
    }
}

/// Who the wording is for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Audience {
    Adult,
    Senior,
    Child,
}

impl Audience {
    fn word(self) -> &'static str {
        match self {
            Self::Adult => "an adult",
            Self::Senior => "an older adult who likes plain, large-print wording",
            Self::Child => "a young child",
        }
    }
}

/// The request for friendlier wording. It goes to `decide.generate` with
/// data class `sensitive`, so the gateway keeps it on the local model. It is
/// built only from fixed words, a streak length and a tone: no habit name
/// the member typed, no measure and no name.
pub fn prompt(
    kind: Kind,
    voice: Voice,
    audience: Audience,
    streak: u32,
    unit: &str,
    done_today: bool,
) -> String {
    format!(
        "Write one short encouraging sentence, under 25 words, for {} who is keeping up {}. \
         Tone: {}. Their current streak is {streak} {unit}. They {} today. \
         Do not give medical advice, do not mention diagnoses, weight or medicine, and do not \
         name the person. Reply with the sentence only.",
        audience.word(),
        kind.word(),
        voice.word(),
        if done_today {
            "have already done it"
        } else {
            "have not done it yet"
        },
    )
}

/// Words that mean the text has drifted into medical territory; wording that
/// contains one is not shown.
const MEDICAL_WORDS: [&str; 12] = [
    "diagnos",
    "cure",
    "medic",
    "prescri",
    "disease",
    "doctor",
    "blood pressure",
    "cholesterol",
    "diabet",
    "weight loss",
    "lose weight",
    "treatment",
];

const MAX_WORDING_CHARS: usize = 200;

/// Cleans text the model wrote, or refuses it: one paragraph, no markup, a
/// sensible length and nothing medical. `None` keeps the rule-based text.
pub fn accept(text: &str) -> Option<String> {
    let first = text.trim().lines().find(|l| !l.trim().is_empty())?.trim();
    let first = first.trim_matches(|c: char| c == '"' || c == '*' || c == '#' || c == '-');
    let first = first.trim();
    if first.is_empty() || first.chars().count() > MAX_WORDING_CHARS {
        return None;
    }
    if first.contains("http") || first.contains('<') || first.contains('[') {
        return None;
    }
    let lower = first.to_lowercase();
    if MEDICAL_WORDS.iter().any(|w| lower.contains(w)) {
        return None;
    }
    Some(first.to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;
    use fa_plugin_sdk::summary_files::health::{Activity, Nutrition, Sleep};

    fn health() -> Health {
        Health {
            member: "m_a1".into(),
            birth_year: None,
            activity: None,
            sleep: None,
            nutrition: None,
            measures: None,
            limitations: Some(vec!["knee pain on stairs".into()]),
            routine_care: None,
            goals: None,
            preferences: None,
        }
    }

    fn kinds(h: &Health) -> Vec<Kind> {
        suggest(h).into_iter().map(|s| s.kind).collect()
    }

    #[test]
    fn low_activity_suggests_walking_and_short_sleep_a_routine() {
        let mut h = health();
        h.activity = Some(Activity {
            active_minutes_per_week: Some(60),
            strength_sessions_per_week: Some(0),
            mobility: Some(Mobility::Unaided),
        });
        h.sleep = Some(Sleep {
            typical_hours: Some(5.5),
            quality: None,
        });
        h.nutrition = Some(Nutrition {
            self_rating: None,
            water_cups_per_day: Some(3),
        });
        assert_eq!(
            kinds(&h),
            vec![Kind::Walking, Kind::Strength, Kind::Sleep, Kind::Water]
        );
    }

    #[test]
    fn nothing_is_suggested_when_the_answers_are_fine_or_missing() {
        assert!(kinds(&health()).is_empty());
        let mut h = health();
        h.activity = Some(Activity {
            active_minutes_per_week: Some(200),
            strength_sessions_per_week: Some(2),
            mobility: None,
        });
        h.sleep = Some(Sleep {
            typical_hours: Some(8.0),
            quality: Some(Rating::Good),
        });
        h.nutrition = Some(Nutrition {
            self_rating: None,
            water_cups_per_day: Some(8),
        });
        assert!(kinds(&h).is_empty());
    }

    #[test]
    fn limited_mobility_gets_gentle_exercise_not_walking() {
        let mut h = health();
        h.activity = Some(Activity {
            active_minutes_per_week: Some(10),
            strength_sessions_per_week: Some(0),
            mobility: Some(Mobility::Wheelchair),
        });
        let s = suggest(&h);
        assert_eq!(s.len(), 1);
        assert_eq!(s[0].kind, Kind::Strength);
        assert!(s[0].reason.contains("seated"));
    }

    #[test]
    fn suggestion_reasons_quote_no_figure_or_limitation() {
        let mut h = health();
        h.activity = Some(Activity {
            active_minutes_per_week: Some(60),
            strength_sessions_per_week: Some(0),
            mobility: Some(Mobility::Unaided),
        });
        h.sleep = Some(Sleep {
            typical_hours: Some(5.5),
            quality: Some(Rating::Poor),
        });
        for s in suggest(&h) {
            assert!(
                !s.reason.chars().any(|c| c.is_ascii_digit()),
                "{}",
                s.reason
            );
            assert!(!s.reason.to_lowercase().contains("knee"));
        }
    }

    #[test]
    fn every_voice_and_situation_has_words_and_names_no_habit() {
        let situations = [
            Situation::Fresh,
            Situation::Done { streak: 1 },
            Situation::Done { streak: 5 },
            Situation::Open { streak: 3 },
            Situation::Milestone { streak: 7 },
            Situation::Restart,
        ];
        for v in [Voice::Gentle, Voice::Direct, Voice::Cheerful, Voice::Kid] {
            for s in situations {
                let m = message(s, v, "days");
                assert!(!m.is_empty());
                for k in Kind::ALL {
                    assert!(!m.to_lowercase().contains(k.as_str()), "{m}");
                }
            }
        }
        assert_eq!(
            message(Situation::Done { streak: 5 }, Voice::Gentle, "days"),
            "Well done. Today is taken care of. That is 5 days in a row."
        );
    }

    #[test]
    fn the_prompt_uses_fixed_words_only() {
        let p = prompt(
            Kind::Custom,
            Voice::Cheerful,
            Audience::Adult,
            4,
            "days",
            false,
        );
        assert!(p.contains("a healthy habit"));
        assert!(p.contains("4 days"));
        assert!(!p.contains("Custom"));
        let p = prompt(Kind::Walking, Voice::Kid, Audience::Child, 0, "days", true);
        assert!(p.contains("young child") && p.contains("walking"));
    }

    #[test]
    fn model_text_is_cleaned_or_refused() {
        assert_eq!(
            accept("\"Nice work, keep it up!\"\n\nExtra lines are dropped."),
            Some("Nice work, keep it up!".to_owned())
        );
        assert_eq!(accept("   "), None);
        assert_eq!(accept(&"x".repeat(300)), None);
        assert_eq!(accept("This will lower your blood pressure."), None);
        assert_eq!(accept("Ask your doctor about it."), None);
        assert_eq!(accept("See https://example.org"), None);
    }
}
