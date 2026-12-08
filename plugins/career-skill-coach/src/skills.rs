//! The built-in starter plans: one per skill.
//!
//! They are suggestions, not advice, and they hold no yearly figures (so
//! CLAUDE.md rule 10 does not apply): a skill, a few small weekly practice
//! tasks with a suggested length, and a few milestones. They are what the
//! plugin falls back on when `decide` is unavailable, which is also the
//! normal case (DECISIONS 585). Nothing here is ever sent anywhere except
//! the skill's `label`, which is how a research question names the skill.

/// How a milestone is reached.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MilestoneKind {
    /// The member says so.
    Manual,
    /// Reached by itself after this many weeks of practice in a row.
    Streak(u32),
}

/// One weekly practice item of a starter plan.
#[derive(Debug, Clone, Copy)]
pub struct Practice {
    pub title: &'static str,
    /// Suggested minutes for an adult or an older child.
    pub minutes: u32,
}

/// One milestone of a starter plan.
#[derive(Debug, Clone, Copy)]
pub struct Milestone {
    pub label: &'static str,
    pub kind: MilestoneKind,
}

/// A skill the plugin has a starter plan for.
#[derive(Debug)]
pub struct Skill {
    pub key: &'static str,
    /// Plain label, also used in research questions and event titles.
    pub label: &'static str,
    /// Words for a child ("Typing", "Coding", "Music", "Sport").
    pub child_label: &'static str,
    pub child_ok: bool,
    pub practice: &'static [Practice],
    pub milestones: &'static [Milestone],
    /// Words that mean this skill in intake text (lowercase).
    pub words: &'static [&'static str],
}

const fn p(title: &'static str, minutes: u32) -> Practice {
    Practice { title, minutes }
}
const fn m(label: &'static str) -> Milestone {
    Milestone {
        label,
        kind: MilestoneKind::Manual,
    }
}
const fn s(label: &'static str, weeks: u32) -> Milestone {
    Milestone {
        label,
        kind: MilestoneKind::Streak(weeks),
    }
}

pub const SKILLS: &[Skill] = &[
    Skill {
        key: "typing",
        label: "typing",
        child_label: "Typing",
        child_ok: true,
        practice: &[p("Typing lesson", 15), p("Typing game", 10)],
        milestones: &[
            s("Two weeks of practice in a row", 2),
            m("Type your name and a sentence without looking at the keys"),
            s("Four weeks of practice in a row", 4),
            m("Type a whole page"),
        ],
        words: &["typing", "typed", "keyboard", "touch typing"],
    },
    Skill {
        key: "coding",
        label: "coding",
        child_label: "Coding",
        child_ok: true,
        practice: &[p("Coding lesson", 30), p("Build something small", 20)],
        milestones: &[
            s("Two weeks of practice in a row", 2),
            m("Finish a first small program"),
            s("Four weeks of practice in a row", 4),
            m("Show a project to someone"),
        ],
        words: &["coding", "code", "programming", "scratch", "python"],
    },
    Skill {
        key: "instrument",
        label: "playing a musical instrument",
        child_label: "Music",
        child_ok: true,
        practice: &[
            p("Practise your instrument", 20),
            p("Play a piece you know", 10),
        ],
        milestones: &[
            s("Two weeks of practice in a row", 2),
            m("Learn a first whole piece"),
            s("Four weeks of practice in a row", 4),
            m("Play for your family"),
        ],
        words: &[
            "piano",
            "guitar",
            "violin",
            "drums",
            "flute",
            "ukulele",
            "music",
            "instrument",
            "trumpet",
            "cello",
            "singing",
        ],
    },
    Skill {
        key: "sport",
        label: "a sport",
        child_label: "Sport",
        child_ok: true,
        practice: &[p("Practise your sport", 30), p("Warm-up and drills", 15)],
        milestones: &[
            s("Two weeks of practice in a row", 2),
            m("Learn a new move or skill"),
            s("Four weeks of practice in a row", 4),
            m("Play in a game or event"),
        ],
        words: &[
            "soccer",
            "football",
            "basketball",
            "swimming",
            "swim",
            "tennis",
            "baseball",
            "sport",
            "running",
            "gymnastics",
            "karate",
        ],
    },
    Skill {
        key: "communication",
        label: "workplace communication and public speaking",
        child_label: "Speaking",
        child_ok: false,
        practice: &[
            p("Practise a short talk or message", 20),
            p("Read about clear writing", 15),
        ],
        milestones: &[
            s("Three weeks of practice in a row", 3),
            m("Give a short talk to a small group"),
            m("Write a clear one-page summary of your work"),
        ],
        words: &["speaking", "presentation", "writing", "communication"],
    },
    Skill {
        key: "leadership",
        label: "leading and managing a team",
        child_label: "Leading",
        child_ok: false,
        practice: &[
            p("Read or listen about leading a team", 20),
            p("Try one idea at work", 20),
        ],
        milestones: &[
            s("Three weeks of practice in a row", 3),
            m("Ask for feedback from someone you work with"),
            m("Lead one small project"),
        ],
        words: &["leadership", "management", "managing"],
    },
    Skill {
        key: "data",
        label: "spreadsheets and data skills",
        child_label: "Data",
        child_ok: false,
        practice: &[
            p("Follow a spreadsheet or data lesson", 30),
            p("Practise on your own example", 20),
        ],
        milestones: &[
            s("Three weeks of practice in a row", 3),
            m("Build a small report from a table"),
            m("Teach someone a trick you learned"),
        ],
        words: &["spreadsheet", "excel", "data", "analysis", "sql"],
    },
    Skill {
        key: "language",
        label: "learning a language",
        child_label: "Languages",
        child_ok: false,
        practice: &[p("Language lesson", 20), p("Speak or listen", 15)],
        milestones: &[
            s("Four weeks of practice in a row", 4),
            m("Hold a short conversation"),
            m("Read a short article"),
        ],
        words: &[
            "spanish", "french", "german", "language", "mandarin", "hindi", "japanese",
        ],
    },
    Skill {
        key: "study",
        label: "studying for a qualification",
        child_label: "Study",
        child_ok: false,
        practice: &[p("Study session", 45), p("Review your notes", 20)],
        milestones: &[
            s("Four weeks of practice in a row", 4),
            m("Finish the first unit"),
            m("Take a practice test"),
        ],
        words: &[
            "study",
            "studied",
            "course",
            "exam",
            "certificate",
            "certification",
        ],
    },
    Skill {
        key: "job_search",
        label: "finding the next role",
        child_label: "Jobs",
        child_ok: false,
        practice: &[
            p("Update your profile or résumé", 30),
            p("Reach out to one person", 20),
        ],
        milestones: &[
            s("Three weeks of practice in a row", 3),
            m("Have a first conversation about a role"),
            m("Apply for a role you like"),
        ],
        words: &["resume", "résumé", "interview", "networking", "job"],
    },
];

/// The skill with this key.
#[must_use]
pub fn skill(key: &str) -> Option<&'static Skill> {
    SKILLS.iter().find(|s| s.key == key)
}

/// The skills a path may choose from.
pub fn for_path(child: bool) -> impl Iterator<Item = &'static Skill> {
    SKILLS.iter().filter(move |s| !child || s.child_ok)
}

/// The suggested minutes, shortened for a younger child.
#[must_use]
pub fn minutes_for(base: u32, age: Option<u32>) -> u32 {
    match age {
        Some(a) if a <= 8 => (base * 2 / 3).div_ceil(5) * 5,
        _ => base,
    }
}

/// The age band a research question may name, never the age itself.
#[must_use]
pub fn age_band(age: u32) -> &'static str {
    match age {
        0..=8 => "5 to 8",
        9..=12 => "9 to 12",
        _ => "13 to 17",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_skill_has_practice_and_milestones_and_unique_keys() {
        for (i, s) in SKILLS.iter().enumerate() {
            assert!(!s.practice.is_empty() && s.practice.len() <= 3, "{}", s.key);
            assert!(s.milestones.len() >= 3, "{}", s.key);
            assert!(SKILLS.iter().skip(i + 1).all(|o| o.key != s.key));
        }
        assert_eq!(for_path(true).count(), 4);
    }

    #[test]
    fn a_younger_child_gets_shorter_practice() {
        assert_eq!(minutes_for(15, Some(7)), 10);
        assert_eq!(minutes_for(30, Some(7)), 20);
        assert_eq!(minutes_for(20, Some(8)), 15);
        assert_eq!(minutes_for(15, Some(9)), 15);
        assert_eq!(minutes_for(15, None), 15);
    }

    #[test]
    fn bands_hide_the_age() {
        assert_eq!(age_band(6), "5 to 8");
        assert_eq!(age_band(10), "9 to 12");
        assert_eq!(age_band(15), "13 to 17");
    }
}
