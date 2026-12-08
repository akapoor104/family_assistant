//! The only place a question or prompt for `decide` is built.
//!
//! Questions are made from a fixed template and values that come from fixed
//! tables: the skill's built-in label, a level word and an age band. No
//! text the member typed (role, strengths, interests, target, a name) and
//! no exact age ever goes in, so there is nothing to redact (DECISIONS 586).
//! Every research request is labelled `public`; the encouragement prompt is
//! `personal` and meant for the local model only.

use crate::model::Plan;

/// The phrase for a level.
fn level_phrase(level: &str) -> &'static str {
    match level {
        "good" => "who is already fairly good at it",
        "some" => "who knows the basics",
        _ => "who is just starting",
    }
}

/// Who the learner is: an age band for a child, never an exact age.
fn learner(plan: &Plan) -> String {
    match (plan.is_child(), plan.age) {
        (true, Some(age)) => format!("a child aged {}", crate::skills::age_band(age)),
        (true, None) => "a school-age child".to_owned(),
        (false, _) => "an adult".to_owned(),
    }
}

/// The research question for a plan: learning paths and resources.
#[must_use]
pub fn research_question(plan: &Plan) -> Option<String> {
    let skill = plan.skill()?;
    Some(format!(
        "Learning paths and good free or low-cost resources for {}, for {} {}. \
         Suggest a few well-regarded courses, books, apps or programs, what each \
         costs and about how long it takes. Give sources.",
        skill.label,
        learner(plan),
        level_phrase(&plan.level),
    ))
}

/// The prompt for one warm sentence of encouragement (adult path). It holds
/// the skill's built-in label and three counts.
#[must_use]
pub fn encouragement_prompt(plan: &Plan) -> Option<String> {
    let skill = plan.skill()?;
    Some(format!(
        "Write one short, warm sentence of encouragement, under 25 words, for someone \
         learning {} who has practised {} weeks in a row and reached {} of {} milestones. \
         Do not give advice about money, health or jobs.",
        skill.label,
        plan.streak_weeks,
        plan.reached(),
        plan.milestones.len(),
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{self, ADULT, CHILD};
    use crate::skills;

    fn plan(path: &str) -> Plan {
        let skill = skills::skill("typing").unwrap();
        Plan {
            id: "p1".into(),
            skill: "typing".into(),
            path: path.into(),
            level: "some".into(),
            age: Some(10),
            target: "Become team lead at Mercy Hospital".into(),
            milestones: model::starter_milestones(skill, "Become team lead at Mercy Hospital"),
            ..Plan::default()
        }
    }

    #[test]
    fn a_child_question_names_an_age_band_and_nothing_typed() {
        let q = research_question(&plan(CHILD)).unwrap();
        assert_eq!(
            q,
            "Learning paths and good free or low-cost resources for typing, for a child aged 9 to 12 who knows the basics. Suggest a few well-regarded courses, books, apps or programs, what each costs and about how long it takes. Give sources."
        );
        assert!(!q.contains("10"));
    }

    #[test]
    fn an_adult_question_has_no_target_role_or_name() {
        let mut p = plan(ADULT);
        p.skill = "leadership".into();
        let q = research_question(&p).unwrap();
        assert!(q.contains("an adult who knows the basics"));
        for banned in ["Mercy", "Hospital", "team lead", "Become"] {
            assert!(!q.contains(banned), "{banned} in {q}");
        }
        p.skill = "nothing".into();
        assert_eq!(research_question(&p), None);
    }

    #[test]
    fn the_prompt_has_counts_and_the_built_in_skill_only() {
        let mut p = plan(ADULT);
        p.streak_weeks = 3;
        let q = encouragement_prompt(&p).unwrap();
        assert!(q.contains("typing who has practised 3 weeks in a row and reached 0 of 5"));
        assert!(!q.contains("Mercy"));
    }
}
