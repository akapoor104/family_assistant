//! The plugin manifest (`manifest.toml`, PLUGIN_SDK section 2).

use std::collections::BTreeSet;

use fa_core::{DataClass, Mode, PluginId};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::{ContractError, Schema, Version, is_supported_contract, validate};

/// Topic prefixes only the core publishes.
const CORE_TOPIC_PREFIXES: &[&str] = &[
    "schedule.",
    "decide.",
    "feedback.",
    "member.",
    "task.",
    "core.",
];

/// Shortest schedule interval, in minutes.
const MIN_SCHEDULE_MINUTES: u64 = 15;

/// Who a plugin is for.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Audience {
    /// Any member.
    Everyone,
    /// Adults only.
    Adults,
    /// Children, with a guardian managing.
    GuardianManaged,
}

/// How the core treats a plugin's data (`category` in the manifest).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Category {
    /// Never on for a child; Private by default.
    Money,
    /// Private by default; a guardian may turn it on for a child.
    Health,
    /// Neither.
    General,
}

/// Who owns a plugin's data, and so what `ctx.subject` is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Scope {
    /// A member id.
    Member,
    /// A household id.
    Household,
    /// Either, as the member chose when creating the item.
    Both,
}

/// A host service a plugin may call.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Service {
    /// Records.
    Store,
    /// Publishing events.
    Bus,
    /// Tasks.
    Tasks,
    /// Notifications.
    Notify,
    /// The decision ladder.
    Decide,
    /// Other plugins' summaries.
    Peer,
    /// Allow-listed web requests.
    Web,
    /// Diagnostic lines. Always allowed, whether listed or not.
    Log,
    /// Attachments.
    Files,
    /// The plugin's own data packs. Always allowed, whether listed or not.
    Packs,
    /// The members `ctx.subject` concerns: ids, names, roles, guardians.
    Members,
}

impl Service {
    /// The name used in manifests and in the WIT.
    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Store => "store",
            Self::Bus => "bus",
            Self::Tasks => "tasks",
            Self::Notify => "notify",
            Self::Decide => "decide",
            Self::Peer => "peer",
            Self::Web => "web",
            Self::Log => "log",
            Self::Files => "files",
            Self::Packs => "packs",
            Self::Members => "members",
        }
    }
}

/// A kind of `decide` request.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DecideKind {
    /// Decision tables.
    Rules,
    /// Choose one option.
    Classify,
    /// Text generation (asynchronous).
    Generate,
    /// Web research (asynchronous).
    Research,
}

/// A stored credential the host attaches to requests for one host.
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct WebCredential {
    /// Host name the credential is for.
    pub host: String,
    /// Name of the stored secret.
    pub secret: String,
}

/// `[permissions]`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Permissions {
    /// Host services the plugin may call.
    pub services: Vec<Service>,
    /// Hosts the web service may reach.
    #[serde(default)]
    pub web_hosts: Vec<String>,
    /// Credentials the host attaches.
    #[serde(default)]
    pub web_credentials: Vec<WebCredential>,
    /// Highest data class the plugin stores.
    pub data_class_max: DataClass,
    /// `decide` request kinds.
    #[serde(default)]
    pub decide: Vec<DecideKind>,
    /// Plugins whose summary this one may read.
    #[serde(default)]
    pub peers: Vec<PluginId>,
}

impl Permissions {
    /// Whether the plugin may call `service`. `log` is always allowed.
    #[must_use]
    pub fn allows(&self, service: Service) -> bool {
        matches!(service, Service::Log | Service::Packs) || self.services.contains(&service)
    }

    /// Every permission as a short string, for comparing versions and for
    /// showing an admin what a version asks for.
    #[must_use]
    pub fn items(&self) -> BTreeSet<String> {
        let mut items = BTreeSet::new();
        for s in &self.services {
            if !matches!(s, Service::Log | Service::Packs) {
                items.insert(format!("service:{}", s.as_str()));
            }
        }
        for h in &self.web_hosts {
            items.insert(format!("web_host:{h}"));
        }
        for c in &self.web_credentials {
            items.insert(format!("web_credential:{}:{}", c.host, c.secret));
        }
        for d in &self.decide {
            let name = serde_json::to_value(d)
                .ok()
                .and_then(|v| v.as_str().map(str::to_owned))
                .unwrap_or_default();
            items.insert(format!("decide:{name}"));
        }
        for p in &self.peers {
            items.insert(format!("peer:{p}"));
        }
        // A class implies every less strict one, so a version that keeps or
        // lowers the class asks for nothing new.
        for class in [DataClass::Personal, DataClass::Sensitive] {
            if self.data_class_max >= class {
                let name = if class == DataClass::Personal {
                    "personal"
                } else {
                    "sensitive"
                };
                items.insert(format!("data_class:{name}"));
            }
        }
        items
    }
}

/// `[events]`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Events {
    /// Topics the plugin may publish.
    #[serde(default)]
    pub publishes: Vec<String>,
    /// Topics delivered to `handle-event`.
    #[serde(default)]
    pub subscribes: Vec<String>,
}

/// One `[[schedules]]` entry. Fires `schedule.<plugin>.<name>`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Schedule {
    /// Name, unique within the plugin.
    pub name: String,
    /// Interval such as `1d`, `6h`, `30m` or `2w`.
    pub every: String,
    /// Local time of day, for intervals of a day or more.
    #[serde(default)]
    pub at: Option<String>,
}

impl Schedule {
    /// The interval in minutes.
    #[must_use]
    pub fn every_minutes(&self) -> Option<u64> {
        let (number, unit) = self.every.split_at(self.every.len().checked_sub(1)?);
        let n: u64 = number.parse().ok()?;
        let factor = match unit {
            "m" => 1,
            "h" => 60,
            "d" => 60 * 24,
            "w" => 60 * 24 * 7,
            _ => return None,
        };
        n.checked_mul(factor)
    }
}

/// One `[[intents]]` entry, used by intake routing.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Intent {
    /// Example phrases.
    #[serde(default)]
    pub examples: Vec<String>,
    /// Keywords.
    #[serde(default)]
    pub keywords: Vec<String>,
}

/// One `[[views]]` entry.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ViewDecl {
    /// View id passed to `render`.
    pub id: String,
    /// Title shown in navigation.
    pub title: String,
    /// Modes the view is not offered in.
    #[serde(default)]
    pub hide_in: Vec<Mode>,
}

/// `[summary]`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SummaryDecl {
    /// What Summary-level sharing may show.
    #[serde(default)]
    pub safe_fields: Vec<String>,
}

/// A checked manifest.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Manifest {
    /// Plugin id.
    pub id: PluginId,
    /// Contract version, `MAJOR.MINOR`.
    pub contract: String,
    /// Display name.
    pub name: String,
    /// Plugin version.
    pub version: Version,
    /// Plugin family.
    pub family: String,
    /// How the core treats its data; read from `family` when absent.
    #[serde(default)]
    pub category: Option<Category>,
    /// Archetypes.
    pub archetypes: Vec<String>,
    /// Who it is for.
    pub audience: Audience,
    /// Who owns its data.
    pub scope: Scope,
    /// One-line description.
    pub description: String,
    /// What it may do.
    pub permissions: Permissions,
    /// Topics.
    #[serde(default)]
    pub events: Events,
    /// Recurring triggers.
    #[serde(default)]
    pub schedules: Vec<Schedule>,
    /// Intake routing hints.
    #[serde(default)]
    pub intents: Vec<Intent>,
    /// Views `render` accepts; the first is the home view.
    pub views: Vec<ViewDecl>,
    /// Summary-safe fields.
    #[serde(default)]
    pub summary: SummaryDecl,
}

impl Manifest {
    /// Reads and checks a `manifest.toml`: TOML syntax, the JSON Schema, the
    /// contract version, and the rules in [`Manifest::check`].
    pub fn from_toml(text: &str) -> Result<Self, ContractError> {
        let value: Value = toml::from_str(text).map_err(|e| ContractError::Parse {
            what: "manifest.toml",
            message: e.message().to_owned(),
        })?;
        Self::from_json(&value)
    }

    /// Checks a manifest already read into JSON.
    pub fn from_json(value: &Value) -> Result<Self, ContractError> {
        validate(Schema::Manifest, value)?;
        let manifest: Self =
            serde_json::from_value(value.clone()).map_err(|e| ContractError::Parse {
                what: "manifest",
                message: e.to_string(),
            })?;
        if !is_supported_contract(&manifest.contract) {
            return Err(ContractError::UnsupportedContract(manifest.contract));
        }
        manifest.check()?;
        Ok(manifest)
    }

    /// The rules the schema cannot express.
    fn check(&self) -> Result<(), ContractError> {
        let fail = |m: String| Err(ContractError::Manifest(m));
        if self.id.as_str() == "core" {
            return fail("the id \"core\" is reserved for the core's own events".into());
        }
        let p = &self.permissions;
        let needs = |list_empty: bool, service: Service, what: &str| {
            if !list_empty && !p.allows(service) {
                return fail(format!(
                    "{what} is set but services lacks \"{}\"",
                    service.as_str()
                ));
            }
            if list_empty && p.allows(service) && service != Service::Log {
                return fail(format!(
                    "services has \"{}\" but {what} is empty",
                    service.as_str()
                ));
            }
            Ok(())
        };
        needs(p.decide.is_empty(), Service::Decide, "permissions.decide")?;
        needs(
            p.web_hosts.is_empty(),
            Service::Web,
            "permissions.web_hosts",
        )?;
        needs(p.peers.is_empty(), Service::Peer, "permissions.peers")?;
        if !self.events.publishes.is_empty() && !p.allows(Service::Bus) {
            return fail("events.publishes is set but services lacks \"bus\"".into());
        }
        for c in &p.web_credentials {
            if !p.web_hosts.contains(&c.host) {
                return fail(format!(
                    "web credential for {} names a host not in web_hosts",
                    c.host
                ));
            }
        }
        if p.peers.contains(&self.id) {
            return fail("a plugin cannot list itself as a peer".into());
        }

        for topic in &self.events.publishes {
            if CORE_TOPIC_PREFIXES.iter().any(|pre| topic.starts_with(pre)) {
                return fail(format!("{topic} is a core topic and cannot be published"));
            }
        }

        let own_prefix = format!("schedule.{}.", self.id);
        let mut names = BTreeSet::new();
        for s in &self.schedules {
            if !names.insert(s.name.as_str()) {
                return fail(format!("schedule {} is listed twice", s.name));
            }
            let minutes = s.every_minutes().unwrap_or(0);
            if minutes < MIN_SCHEDULE_MINUTES {
                return fail(format!(
                    "schedule {} runs more often than every 15m",
                    s.name
                ));
            }
            if s.at.is_some() && minutes < 60 * 24 {
                return fail(format!(
                    "schedule {} sets `at` but runs more often than daily",
                    s.name
                ));
            }
            let topic = format!("{own_prefix}{}", s.name);
            if !self.events.subscribes.contains(&topic) {
                return fail(format!(
                    "schedule {} needs {topic} under subscribes",
                    s.name
                ));
            }
        }
        for topic in &self.events.subscribes {
            if let Some(rest) = topic.strip_prefix("schedule.") {
                match rest.strip_prefix(&format!("{}.", self.id)) {
                    Some(name) if names.contains(name) => {}
                    Some(name) => {
                        return fail(format!("subscribes to {topic} but has no schedule {name}"));
                    }
                    None => {
                        return fail(format!("subscribes to another plugin's schedule {topic}"));
                    }
                }
            }
        }

        let mut views = BTreeSet::new();
        for v in &self.views {
            if !views.insert(v.id.as_str()) {
                return fail(format!("view {} is listed twice", v.id));
            }
        }
        Ok(())
    }

    /// Permissions this manifest has that `installed` does not: what an
    /// admin must approve before this version replaces it.
    #[must_use]
    pub fn new_permissions(&self, installed: &Manifest) -> Vec<String> {
        let old = installed.permissions.items();
        self.permissions
            .items()
            .into_iter()
            .filter(|item| !old.contains(item))
            .collect()
    }

    /// The topic a schedule fires.
    #[must_use]
    pub fn schedule_topic(&self, schedule: &Schedule) -> String {
        format!("schedule.{}.{}", self.id, schedule.name)
    }

    /// The view `name`, if declared.
    #[must_use]
    pub fn view(&self, name: &str) -> Option<&ViewDecl> {
        self.views.iter().find(|v| v.id == name)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const CAR_CARE: &str = include_str!("../../../schemas/examples/manifest/valid-car-care.toml");

    fn edit(from: &str, to: &str) -> Result<Manifest, ContractError> {
        assert!(CAR_CARE.contains(from), "fixture lacks {from:?}");
        Manifest::from_toml(&CAR_CARE.replacen(from, to, 1))
    }

    #[test]
    fn reads_the_documented_example() {
        let m = Manifest::from_toml(CAR_CARE).unwrap();
        assert_eq!(m.id.as_str(), "car-care");
        assert_eq!(m.version.to_string(), "0.1.0");
        assert_eq!(m.scope, Scope::Household);
        assert_eq!(m.permissions.data_class_max, DataClass::Personal);
        assert!(m.permissions.allows(Service::Tasks));
        assert!(m.permissions.allows(Service::Log));
        assert!(!m.permissions.allows(Service::Web));
        assert_eq!(m.schedules[0].every_minutes(), Some(1440));
        assert_eq!(m.schedule_topic(&m.schedules[0]), "schedule.car-care.daily");
        assert_eq!(m.view("vehicle").unwrap().title, "Vehicle detail");
    }

    #[test]
    fn refuses_inconsistent_manifests() {
        let cases = [
            (
                "contract    = \"0.1\"",
                "contract    = \"0.9\"",
                "unsupported contract",
            ),
            (
                "decide    = [\"rules\", \"classify\"]",
                "decide    = []",
                "decide is empty",
            ),
            ("\"decide\"]", "\"log\"]", "services lacks \"decide\""),
            (
                "web_hosts = []",
                "web_hosts = [\"api.example.com\"]",
                "lacks \"web\"",
            ),
            (
                "\"vehicle.service.done\"",
                "\"schedule.car-care.weekly\"",
                "core topic",
            ),
            (
                "subscribes = [\"schedule.car-care.daily\"]",
                "subscribes = []",
                "needs schedule.car-care.daily",
            ),
            (
                "subscribes = [\"schedule.car-care.daily\"]",
                "subscribes = [\"schedule.car-care.daily\", \"schedule.shopper.daily\"]",
                "another plugin's schedule",
            ),
            ("every = \"1d\"", "every = \"10m\"", "every 15m"),
            ("every = \"1d\"", "every = \"6h\"", "sets `at`"),
            (
                "peers     = []",
                "peers     = [\"car-care\"]",
                "lacks \"peer\"",
            ),
        ];
        for (from, to, expect) in cases {
            let err = edit(from, to).unwrap_err().to_string();
            assert!(err.contains(expect), "{to:?}: {err}");
        }
    }

    #[test]
    fn refuses_unknown_keys_and_bad_toml() {
        assert!(matches!(
            edit("[summary]", "[summary]\nextra = 1").unwrap_err(),
            ContractError::Schema { .. }
        ));
        assert!(matches!(
            Manifest::from_toml("id = ").unwrap_err(),
            ContractError::Parse { .. }
        ));
    }

    #[test]
    fn new_permissions_lists_only_additions() {
        let old = Manifest::from_toml(CAR_CARE).unwrap();
        assert!(old.new_permissions(&old).is_empty());
        let new = edit(
            "services  = [\"store\", \"tasks\", \"notify\", \"bus\", \"decide\"]",
            "services  = [\"store\", \"tasks\", \"notify\", \"bus\", \"decide\", \"web\"]",
        );
        // web needs hosts too
        assert!(new.is_err());
        let new = Manifest::from_toml(
            &CAR_CARE
                .replacen("\"decide\"]", "\"decide\", \"web\"]", 1)
                .replacen("web_hosts = []", "web_hosts = [\"api.example.com\"]", 1)
                .replacen(
                    "data_class_max = \"personal\"",
                    "data_class_max = \"sensitive\"",
                    1,
                )
                .replacen(
                    "decide    = [\"rules\", \"classify\"]",
                    "decide    = [\"rules\"]",
                    1,
                ),
        )
        .unwrap();
        assert_eq!(
            new.new_permissions(&old),
            [
                "data_class:sensitive",
                "service:web",
                "web_host:api.example.com"
            ]
        );
        // Going back asks for nothing new.
        assert!(
            old.new_permissions(&new)
                .contains(&"decide:classify".to_owned())
        );
        assert_eq!(old.new_permissions(&new).len(), 1);
    }
}
