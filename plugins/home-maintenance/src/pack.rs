//! The default-intervals data pack.
//!
//! Yearly and reference figures never live in code (CLAUDE.md rule 10). The
//! intervals for common home items are in `assets/default-intervals.json`,
//! whose header names the official sources and the person who reviewed
//! them. A plugin cannot read its own `assets/` folder at run time (it has
//! no file access, and only `decide.rules` reads decision tables), so the
//! file is compiled into the component with `include_str!`. The file on
//! disk is still the single source: the host and `fa-cli plugin validate`
//! read the same one.
//!
//! The pack ships *unreviewed*. The data pack schema requires a reviewer
//! and a review date and has no "pending" value, so the shipped file uses
//! the placeholder reviewer [`UNREVIEWED`]. The plugin treats that
//! placeholder as "not reviewed by a person": it says so wherever it
//! offers the defaults, and never claims otherwise.

use fa_plugin_sdk::prelude::*;

use crate::model::Schedule;

/// The pack as shipped.
const RAW: &str = include_str!("../assets/default-intervals.json");

/// The placeholder `reviewed_by` of a pack no person has checked.
pub const UNREVIEWED: &str = "m_unreviewed";

/// A care task the pack suggests for a kind of item.
#[derive(Debug, Clone, PartialEq)]
pub struct PresetTask {
    pub title: String,
    pub schedule: Schedule,
    /// Where the figure comes from, in a sentence.
    pub basis: String,
}

/// A kind of item the pack knows (a furnace, a dryer, ...).
#[derive(Debug, Clone, PartialEq)]
pub struct Preset {
    pub key: String,
    pub name: String,
    pub tasks: Vec<PresetTask>,
}

/// The parsed pack.
#[derive(Debug, Clone, PartialEq)]
pub struct Pack {
    /// Whether a person has checked the figures against the sources.
    pub reviewed: bool,
    /// Season name to `MM-DD`, the day a seasonal job falls due.
    pub seasons: Vec<(String, String)>,
    pub presets: Vec<Preset>,
}

impl Pack {
    /// The pack compiled into this component.
    pub fn load() -> Result<Self> {
        Self::parse(RAW)
    }

    /// Parses pack text. Fails (rather than guessing) if it is malformed.
    pub fn parse(text: &str) -> Result<Self> {
        let bad = |what: &str| Error::failed(format!("default intervals pack: {what}"));
        let pack: Value = text.parse().map_err(|_| bad("not JSON"))?;
        if pack["format"] != "family-assistant/data-pack" {
            return Err(bad("wrong format"));
        }
        let reviewed = pack["reviewed_by"]
            .as_str()
            .is_some_and(|who| who != UNREVIEWED && !who.is_empty());
        let data = &pack["data"];
        let seasons = data["seasons"]
            .as_object()
            .ok_or_else(|| bad("no seasons"))?
            .iter()
            .filter_map(|(k, v)| Some((k.clone(), v.as_str()?.to_owned())))
            .collect();
        let mut presets = Vec::new();
        for item in data["items"].as_array().ok_or_else(|| bad("no items"))? {
            let mut tasks = Vec::new();
            for t in item["tasks"].as_array().ok_or_else(|| bad("no tasks"))? {
                let schedule = Schedule::from_json(t).ok_or_else(|| bad("bad schedule"))?;
                tasks.push(PresetTask {
                    title: t["title"].as_str().ok_or_else(|| bad("no title"))?.into(),
                    schedule,
                    basis: t["basis"].as_str().unwrap_or("").into(),
                });
            }
            presets.push(Preset {
                key: item["key"].as_str().ok_or_else(|| bad("no key"))?.into(),
                name: item["name"].as_str().ok_or_else(|| bad("no name"))?.into(),
                tasks,
            });
        }
        Ok(Self {
            reviewed,
            seasons,
            presets,
        })
    }

    /// The preset with this key.
    pub fn preset(&self, key: &str) -> Option<&Preset> {
        self.presets.iter().find(|p| p.key == key)
    }

    /// `MM-DD` on which `season` starts.
    pub fn season_start(&self, season: &str) -> Option<&str> {
        self.seasons
            .iter()
            .find(|(name, _)| name == season)
            .map(|(_, day)| day.as_str())
    }

    /// The notice to show wherever the defaults are offered, or `None`
    /// once a person has reviewed the pack.
    pub fn notice(&self) -> Option<Value> {
        if self.reviewed {
            return None;
        }
        Some(ui::callout(
            "disclaimer",
            "The suggested intervals are general starting points. No person has checked them yet, so follow your appliance manuals first and change any interval that does not fit.",
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shipped_pack_parses_and_is_marked_unreviewed() {
        let pack = Pack::load().unwrap();
        assert!(!pack.reviewed);
        assert!(pack.notice().is_some());
        assert!(pack.preset("hvac").is_some_and(|p| p.tasks.len() == 3));
        assert_eq!(pack.season_start("spring"), Some("04-01"));
        for p in &pack.presets {
            assert!(!p.tasks.is_empty(), "{} has no tasks", p.key);
            assert!(p.tasks.iter().all(|t| !t.basis.is_empty()));
        }
    }

    #[test]
    fn a_named_reviewer_clears_the_notice() {
        let text = RAW.replace(UNREVIEWED, "m_parent1");
        let pack = Pack::parse(&text).unwrap();
        assert!(pack.reviewed);
        assert!(pack.notice().is_none());
    }

    #[test]
    fn malformed_pack_fails() {
        assert!(Pack::parse("{}").is_err());
        assert!(Pack::parse("nope").is_err());
    }
}
