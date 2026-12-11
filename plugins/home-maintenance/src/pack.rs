//! The default-intervals data pack.
//!
//! Yearly and reference figures never live in code (CLAUDE.md rule 10). The
//! intervals for common home items are in `assets/default-intervals.json`,
//! whose header names the official sources and the person who reviewed
//! them. The host reads it for the plugin (`packs.get`), checks it against
//! the data pack schema and says whether a person has reviewed it.
//!
//! The pack ships *unreviewed* (`reviewed_by` is `null`). The plugin says
//! so wherever it offers the defaults, and never claims otherwise.

use fa_plugin_sdk::prelude::*;

use crate::model::Schedule;

/// The pack's name under `assets/`.
const NAME: &str = "default-intervals";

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
    /// The pack, as the host reads it.
    pub fn load() -> Result<Self> {
        Self::parse(&packs::get(NAME)?)
    }

    /// Reads the pack the host returned. Fails (rather than guessing) if it
    /// is malformed.
    pub fn parse(pack: &Value) -> Result<Self> {
        let bad = |what: &str| Error::failed(format!("default intervals pack: {what}"));
        if pack["format"] != "family-assistant/data-pack" {
            return Err(bad("wrong format"));
        }
        let reviewed = packs::is_reviewed(pack);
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

    /// The shipped pack as the host returns it, for unit tests (which run
    /// without a host).
    #[cfg(test)]
    pub fn shipped() -> Self {
        Self::parse(&tests::hosted(false)).unwrap()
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

    const RAW: &str = include_str!("../assets/default-intervals.json");

    /// The shipped file as the host returns it: `reviewed` added.
    pub(super) fn hosted(reviewed: bool) -> Value {
        let mut pack: Value = RAW.parse().unwrap();
        pack["reviewed"] = Value::Bool(reviewed);
        pack
    }

    #[test]
    fn shipped_pack_parses_and_is_marked_unreviewed() {
        let file: Value = RAW.parse().unwrap();
        assert!(file["reviewed_by"].is_null() && file["reviewed_on"].is_null());
        let pack = Pack::parse(&hosted(false)).unwrap();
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
    fn a_reviewed_pack_clears_the_notice() {
        let pack = Pack::parse(&hosted(true)).unwrap();
        assert!(pack.reviewed);
        assert!(pack.notice().is_none());
    }

    #[test]
    fn malformed_pack_fails() {
        assert!(Pack::parse(&json!({})).is_err());
        assert!(Pack::parse(&json!("nope")).is_err());
    }
}
