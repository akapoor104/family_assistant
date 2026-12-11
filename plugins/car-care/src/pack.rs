//! The default-intervals data pack.
//!
//! Figures for car services live in `assets/default-intervals.json`, whose
//! header names the sources and the person who reviewed them (CLAUDE.md
//! rule 10). The host reads it for the plugin (`packs.get`), checks it
//! against the data pack schema and says whether a person has reviewed it.
//!
//! The pack ships *unreviewed* (`reviewed_by` is `null`). The plugin says
//! so wherever it offers the defaults and never claims a person checked
//! them.

use fa_plugin_sdk::prelude::*;

/// The pack's name under `assets/`.
const NAME: &str = "default-intervals";

/// A service the pack suggests for every vehicle.
#[derive(Debug, Clone, PartialEq)]
pub struct PackService {
    pub key: String,
    pub title: String,
    /// Months after the service is done (or the vehicle added), if any.
    pub months: Option<u32>,
    /// Distance interval in km and in miles, if any.
    pub km: Option<i64>,
    pub miles: Option<i64>,
    /// A vehicle date the service hangs off, and the months after it.
    pub anchor: Option<(String, u32)>,
    /// The part the service replaces, if it is a part (item, category).
    pub part: Option<(String, String)>,
}

/// The parsed pack.
#[derive(Debug, Clone, PartialEq)]
pub struct Pack {
    /// Whether a person has checked the figures against the sources.
    pub reviewed: bool,
    pub services: Vec<PackService>,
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
        let mut services = Vec::new();
        for s in pack["data"]["services"]
            .as_array()
            .ok_or_else(|| bad("no services"))?
        {
            let key = s["key"].as_str().ok_or_else(|| bad("no key"))?;
            let title = s["title"].as_str().ok_or_else(|| bad("no title"))?;
            let months = match &s["time"] {
                Value::Null => None,
                t if t["unit"] == "months" => Some(
                    t["count"]
                        .as_u64()
                        .and_then(|n| u32::try_from(n).ok())
                        .filter(|n| *n >= 1)
                        .ok_or_else(|| bad("bad time count"))?,
                ),
                _ => return Err(bad("time must be in months")),
            };
            let (km, miles) = match &s["distance"] {
                Value::Null => (None, None),
                d => (
                    Some(d["km"].as_i64().ok_or_else(|| bad("bad km"))?),
                    Some(d["miles"].as_i64().ok_or_else(|| bad("bad miles"))?),
                ),
            };
            let anchor = match &s["anchor"] {
                Value::Null => None,
                a => Some((
                    a["field"]
                        .as_str()
                        .ok_or_else(|| bad("no anchor field"))?
                        .to_owned(),
                    a["months"]
                        .as_u64()
                        .and_then(|n| u32::try_from(n).ok())
                        .ok_or_else(|| bad("bad anchor months"))?,
                )),
            };
            let part = match &s["part"] {
                Value::Null => None,
                p => Some((
                    p["item"]
                        .as_str()
                        .ok_or_else(|| bad("no part item"))?
                        .to_owned(),
                    p["category"]
                        .as_str()
                        .ok_or_else(|| bad("no part category"))?
                        .to_owned(),
                )),
            };
            if months.is_none() && km.is_none() && anchor.is_none() {
                return Err(bad("a service needs a time, a distance or an anchor"));
            }
            services.push(PackService {
                key: key.to_owned(),
                title: title.to_owned(),
                months,
                km,
                miles,
                anchor,
                part,
            });
        }
        Ok(Self { reviewed, services })
    }

    /// The notice to show wherever the defaults are offered, or `None`
    /// once a person has reviewed the pack.
    pub fn notice(&self) -> Option<Value> {
        if self.reviewed {
            return None;
        }
        Some(ui::callout(
            "disclaimer",
            "The suggested services and intervals are general starting points. No person has checked them yet, so follow each vehicle's owner's manual first and change any interval that does not fit.",
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const RAW: &str = include_str!("../assets/default-intervals.json");

    /// The shipped file as the host returns it: `reviewed` added.
    fn hosted(text: &str, reviewed: bool) -> Value {
        let mut pack: Value = text.parse().unwrap();
        pack["reviewed"] = Value::Bool(reviewed);
        pack
    }

    #[test]
    fn shipped_pack_parses_and_is_marked_unreviewed() {
        let file: Value = RAW.parse().unwrap();
        assert!(file["reviewed_by"].is_null() && file["reviewed_on"].is_null());
        let pack = Pack::parse(&hosted(RAW, false)).unwrap();
        assert!(!pack.reviewed);
        assert!(pack.notice().is_some());
        let keys: Vec<&str> = pack.services.iter().map(|s| s.key.as_str()).collect();
        assert_eq!(
            keys,
            [
                "oil_change",
                "tire_rotation",
                "brake_check",
                "battery_check",
                "registration_renewal"
            ]
        );
        let battery = pack
            .services
            .iter()
            .find(|s| s.key == "battery_check")
            .unwrap();
        assert_eq!(battery.anchor, Some(("battery_installed".into(), 48)));
        assert!(battery.part.is_some());
    }

    #[test]
    fn a_reviewed_pack_clears_the_notice() {
        let pack = Pack::parse(&hosted(RAW, true)).unwrap();
        assert!(pack.reviewed);
        assert!(pack.notice().is_none());
    }

    #[test]
    fn malformed_pack_fails() {
        assert!(Pack::parse(&json!({})).is_err());
        let no_rule = RAW.replace(
            r#""anchor": { "field": "battery_installed", "months": 48 }"#,
            r#""anchor": null"#,
        );
        assert!(Pack::parse(&hosted(&no_rule, false)).is_err());
    }
}
