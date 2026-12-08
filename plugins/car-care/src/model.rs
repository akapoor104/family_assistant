//! What the plugin stores, and the helpers that read and write it.
//!
//! Three collections and a counter, all for the household (`ctx.subject`)
//! and all `personal`:
//!
//! | Collection | Id | Holds |
//! |---|---|---|
//! | `vehicles` | `v1`, `v2`, ... | A name, the unit, the latest odometer reading, the first reading and dates |
//! | `services` | `s1`, ... | One service rule of one vehicle, and when it is next due |
//! | `history` | `h1`, ... | One line per completed service, kept after the service is removed |
//! | `meta` | `counter` | The next number for ids |
//!
//! Nothing that identifies a vehicle is stored: no registration plate, no
//! VIN. The name is what the household calls it ("the family car").
//!
//! The host's `tasks` service holds the reminders. Each service has one
//! task, found again by its `source_ref` (`service:<id>`). The service
//! record is the source of truth for the due date.

use fa_plugin_sdk::prelude::*;

use crate::dates::Date;
use crate::due::{self, Basis, Odometer};
use crate::pack::Pack;

pub const VEHICLES: &str = "vehicles";
pub const SERVICES: &str = "services";
pub const HISTORY: &str = "history";
const META: &str = "meta";

/// Topic published when a service has come due (PLUGIN_CATALOG section 4).
pub const TOPIC_DUE: &str = "vehicle.service.due";
/// Topic published when a service has been done.
pub const TOPIC_DONE: &str = "vehicle.service.done";
/// Topic published when a part is due to be bought (battery, and so on).
pub const TOPIC_PURCHASE: &str = "purchase.planned";

/// Most records of each collection a query reads.
pub const QUERY_LIMIT: u32 = 1000;

/// Which odometer unit a vehicle uses. Fixed when the vehicle is added.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Unit {
    Km,
    Miles,
}

impl Unit {
    pub fn parse(text: &str) -> Option<Self> {
        match text {
            "km" => Some(Self::Km),
            "miles" => Some(Self::Miles),
            _ => None,
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Km => "km",
            Self::Miles => "miles",
        }
    }
}

/// A vehicle the household looks after.
#[derive(Debug, Clone, PartialEq)]
pub struct Vehicle {
    pub id: String,
    pub name: String,
    pub unit: Unit,
    /// The latest odometer reading.
    pub odometer: i64,
    /// `YYYY-MM-DD`, the day of the latest reading.
    pub read_on: String,
    /// The first reading the plugin was given, and its day.
    pub first_odometer: i64,
    pub first_on: String,
    pub purchased: Option<String>,
    pub battery_installed: Option<String>,
    pub registration_expiry: Option<String>,
}

impl Vehicle {
    fn from_record(r: &Record) -> Option<Self> {
        let text = |f: &str| r.body.get(f).and_then(Value::as_str).map(str::to_owned);
        let opt = |f: &str| text(f).filter(|s| !s.is_empty());
        Some(Self {
            id: r.id.clone(),
            name: text("name")?,
            unit: Unit::parse(&text("unit")?)?,
            odometer: r.body.get("odometer")?.as_i64()?,
            read_on: text("read_on")?,
            first_odometer: r.body.get("first_odometer")?.as_i64()?,
            first_on: text("first_on")?,
            purchased: opt("purchased"),
            battery_installed: opt("battery_installed"),
            registration_expiry: opt("registration_expiry"),
        })
    }

    fn body(&self) -> Value {
        json!({
            "name": self.name,
            "unit": self.unit.as_str(),
            "odometer": self.odometer,
            "read_on": self.read_on,
            "first_odometer": self.first_odometer,
            "first_on": self.first_on,
            "purchased": self.purchased,
            "battery_installed": self.battery_installed,
            "registration_expiry": self.registration_expiry,
        })
    }

    /// The odometer as the due-date arithmetic needs it. `None` only if a
    /// stored date is malformed.
    pub fn odometer(&self) -> Option<Odometer> {
        Some(Odometer {
            reading: self.odometer,
            read_on: Date::parse(&self.read_on)?,
            first: self.first_odometer,
            first_on: Date::parse(&self.first_on)?,
        })
    }

    /// The vehicle date a service is anchored to, by its field name.
    fn date_field(&self, field: &str) -> Option<&str> {
        match field {
            "battery_installed" => self.battery_installed.as_deref(),
            "registration_expiry" => self.registration_expiry.as_deref(),
            _ => None,
        }
    }
}

/// A service anchored to a vehicle date: `months` after that date.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Anchor {
    pub field: String,
    pub months: u32,
}

/// The part a service replaces, for `purchase.planned`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Part {
    pub item: String,
    pub category: String,
}

/// One service rule of one vehicle.
#[derive(Debug, Clone, PartialEq)]
pub struct Service {
    pub id: String,
    pub vehicle: String,
    /// A data pack key, or `custom`.
    pub key: String,
    pub title: String,
    pub months: Option<u32>,
    /// Distance interval, in the vehicle's unit.
    pub distance: Option<i64>,
    pub anchor: Option<Anchor>,
    pub part: Option<Part>,
    /// `YYYY-MM-DD` the time and distance count from: the day it was
    /// added or last done.
    pub base_date: String,
    /// The odometer on that day, for a distance rule.
    pub base_odo: Option<i64>,
    pub last_done: Option<String>,
    /// The computed due date; `None` while it cannot be estimated.
    pub next_due: Option<String>,
    /// The due date `vehicle.service.due` was last published for.
    pub notified_due: Option<String>,
    /// The adult who added the service; a task needs one.
    pub assignee: String,
}

impl Service {
    fn from_record(r: &Record) -> Option<Self> {
        let text = |f: &str| r.body.get(f).and_then(Value::as_str).map(str::to_owned);
        let anchor = match r.body.get("anchor") {
            Some(a) if !a.is_null() => Some(Anchor {
                field: a["field"].as_str()?.to_owned(),
                months: u32::try_from(a["months"].as_u64()?).ok()?,
            }),
            _ => None,
        };
        let part = match r.body.get("part") {
            Some(p) if !p.is_null() => Some(Part {
                item: p["item"].as_str()?.to_owned(),
                category: p["category"].as_str()?.to_owned(),
            }),
            _ => None,
        };
        Some(Self {
            id: r.id.clone(),
            vehicle: text("vehicle")?,
            key: text("key")?,
            title: text("title")?,
            months: r
                .body
                .get("months")
                .and_then(Value::as_u64)
                .and_then(|n| u32::try_from(n).ok()),
            distance: r.body.get("distance").and_then(Value::as_i64),
            anchor,
            part,
            base_date: text("base_date")?,
            base_odo: r.body.get("base_odo").and_then(Value::as_i64),
            last_done: text("last_done"),
            next_due: text("next_due"),
            notified_due: text("notified_due"),
            assignee: text("assignee").unwrap_or_default(),
        })
    }

    fn body(&self) -> Value {
        json!({
            "vehicle": self.vehicle,
            "key": self.key,
            "title": self.title,
            "months": self.months,
            "distance": self.distance,
            "anchor": self.anchor.as_ref().map(|a| json!({ "field": a.field, "months": a.months })),
            "part": self.part.as_ref().map(|p| json!({ "item": p.item, "category": p.category })),
            "base_date": self.base_date,
            "base_odo": self.base_odo,
            "last_done": self.last_done,
            "next_due": self.next_due,
            "notified_due": self.notified_due,
            "assignee": self.assignee,
        })
    }

    /// The task's `source_ref`.
    pub fn source_ref(&self) -> String {
        format!("service:{}", self.id)
    }

    /// Whether the rule is counted by time or distance (so the task's
    /// recurrence can roll it on). Anchored rules move by upsert instead.
    pub fn is_pure_time(&self) -> bool {
        self.months.is_some() && self.distance.is_none() && self.anchor.is_none()
    }

    /// Whether a registration renewal is entered by hand (never by a tick).
    pub fn needs_new_date(&self) -> bool {
        self.anchor
            .as_ref()
            .is_some_and(|a| a.field == "registration_expiry")
    }

    /// Whether the due date is before `today`.
    pub fn is_overdue(&self, today: &str) -> bool {
        self.next_due.as_deref().is_some_and(|d| d < today)
    }

    /// The basis the due date is worked out from.
    pub fn basis(&self, vehicle: &Vehicle) -> Option<Basis> {
        if let Some(anchor) = &self.anchor {
            let anchor_date = vehicle.date_field(&anchor.field).and_then(Date::parse);
            return Some(Basis::Anchored {
                anchor: anchor_date,
                months: anchor.months,
            });
        }
        Some(Basis::Interval {
            base: Date::parse(&self.base_date)?,
            base_odo: self.base_odo,
            months: self.months,
            distance: self.distance,
        })
    }

    /// The due date computed now from the vehicle's readings and dates.
    pub fn computed_due(&self, vehicle: &Vehicle) -> Option<String> {
        let basis = self.basis(vehicle)?;
        let odo = vehicle.odometer()?;
        due::next_due(&basis, &odo).map(|d| d.text())
    }
}

/// One line of history.
#[derive(Debug, Clone, PartialEq)]
pub struct Entry {
    pub id: String,
    pub vehicle_id: String,
    pub vehicle_name: String,
    pub title: String,
    pub done_on: String,
    pub note: String,
}

impl Entry {
    fn from_record(r: &Record) -> Self {
        Self {
            id: r.id.clone(),
            vehicle_id: r.str("vehicle").to_owned(),
            vehicle_name: r.str("vehicle_name").to_owned(),
            title: r.str("title").to_owned(),
            done_on: r.str("done_on").to_owned(),
            note: r.str("note").to_owned(),
        }
    }
}

// ----- reading --------------------------------------------------------------

/// Every vehicle, by name. A record that no longer parses is skipped.
pub fn vehicles() -> Result<Vec<Vehicle>> {
    let rows = store::query(VEHICLES, &Filter::new().order_by("name").limit(QUERY_LIMIT))?;
    Ok(rows.iter().filter_map(Vehicle::from_record).collect())
}

/// One vehicle.
pub fn vehicle(id: &str) -> Result<Option<Vehicle>> {
    Ok(store::get(VEHICLES, id)?
        .as_ref()
        .and_then(Vehicle::from_record))
}

/// Every service, soonest due first (services with no estimate last).
pub fn services() -> Result<Vec<Service>> {
    let rows = store::query(SERVICES, &Filter::new().limit(QUERY_LIMIT))?;
    let mut all: Vec<Service> = rows.iter().filter_map(Service::from_record).collect();
    all.sort_by(|a, b| match (&a.next_due, &b.next_due) {
        (Some(x), Some(y)) => x.cmp(y).then_with(|| a.id.cmp(&b.id)),
        (Some(_), None) => std::cmp::Ordering::Less,
        (None, Some(_)) => std::cmp::Ordering::Greater,
        (None, None) => a.id.cmp(&b.id),
    });
    Ok(all)
}

/// The services of one vehicle.
pub fn services_of(vehicle: &str) -> Result<Vec<Service>> {
    Ok(services()?
        .into_iter()
        .filter(|s| s.vehicle == vehicle)
        .collect())
}

/// One service.
pub fn service(id: &str) -> Result<Option<Service>> {
    Ok(store::get(SERVICES, id)?
        .as_ref()
        .and_then(Service::from_record))
}

/// The most recent history, newest first, optionally of one vehicle.
pub fn history(vehicle: Option<&str>, limit: u32) -> Result<Vec<Entry>> {
    let mut filter = Filter::new()
        .order_by_desc("done_on")
        .order_by_desc("$created_at")
        .limit(limit);
    if let Some(vehicle) = vehicle {
        filter = filter.eq("vehicle", vehicle);
    }
    let rows = store::query(HISTORY, &filter)?;
    Ok(rows.iter().map(Entry::from_record).collect())
}

// ----- writing --------------------------------------------------------------

/// The next free id with this prefix (`v`, `s`, `h`). Plugins have no random
/// source or clock, so ids come from a counter record.
pub fn next_id(prefix: &str) -> Result<String> {
    let next = store::get(META, "counter")?
        .and_then(|r| r.body.get("next").and_then(Value::as_u64))
        .unwrap_or(1);
    store::put(
        META,
        "counter",
        &json!({ "next": next + 1 }),
        Put::personal(),
    )?;
    Ok(format!("{prefix}{next}"))
}

/// Writes a vehicle record.
pub fn save_vehicle(vehicle: &Vehicle) -> Result<()> {
    store::put(VEHICLES, &vehicle.id, &vehicle.body(), Put::personal())
}

/// Writes a service record.
pub fn save_service(service: &Service) -> Result<()> {
    store::put(SERVICES, &service.id, &service.body(), Put::personal())
}

/// Removes a service and its task. History stays.
pub fn remove_service(service: &Service) -> Result<()> {
    remove_task(service);
    store::delete(SERVICES, &service.id)?;
    Ok(())
}

/// A date as `3 March`, for lists and the summary.
pub fn due_label(date: &str) -> String {
    Date::parse(date).map_or_else(|| date.to_owned(), crate::dates::label)
}

/// Removes a vehicle with its services and their tasks. History stays.
pub fn remove_vehicle(vehicle: &Vehicle) -> Result<()> {
    for service in services_of(&vehicle.id)? {
        remove_service(&service)?;
    }
    store::delete(VEHICLES, &vehicle.id)?;
    Ok(())
}

/// Recomputes the due date of every service of a vehicle, saves any that
/// changed and keeps each task in step. Called whenever a reading or date
/// changes, and by the daily check.
pub fn refresh(vehicle: &Vehicle, services: &mut [Service], vehicle_name: &str) -> Result<()> {
    for service in services.iter_mut() {
        let due = service.computed_due(vehicle);
        if due != service.next_due {
            service.next_due = due;
            service.notified_due = None;
            save_service(service)?;
        }
        sync_task(service, vehicle_name);
    }
    Ok(())
}

/// Marks a service done today. Writes history, moves the rule on, updates
/// the task and tells the bus. Shared by the "Done" button and by the daily
/// check that notices a task ticked off on Home (`via` says which).
///
/// `new_expiry` is required for a registration renewal, which is entered
/// by hand: the registration date moves to it. A battery service that is
/// done moves the battery date to today.
pub fn complete(
    today: &str,
    vehicle: &mut Vehicle,
    service: &mut Service,
    new_expiry: Option<&str>,
    note: &str,
    via: &str,
) -> Result<()> {
    if service
        .anchor
        .as_ref()
        .is_some_and(|a| a.field == "battery_installed")
    {
        vehicle.battery_installed = Some(today.to_owned());
    }
    if service.needs_new_date() {
        let expiry = new_expiry.ok_or_else(|| Error::invalid("a new expiry date is needed"))?;
        vehicle.registration_expiry = Some(expiry.to_owned());
    }
    if service.anchor.is_none() {
        service.base_date = today.to_owned();
        service.base_odo = Some(vehicle.odometer);
    }
    save_vehicle(vehicle)?;

    store::put(
        HISTORY,
        &next_id("h")?,
        &json!({
            "vehicle": vehicle.id, "vehicle_name": vehicle.name, "service": service.id,
            "title": service.title, "done_on": today, "note": note, "via": via,
        }),
        Put::personal(),
    )?;
    service.last_done = Some(today.to_owned());
    service.next_due = service.computed_due(vehicle);
    service.notified_due = None;
    save_service(service)?;
    sync_task(service, &vehicle.name);

    // The records are saved; a bus problem must not make the person redo it.
    let payload = json!({ "vehicle": vehicle.id, "service": service.key, "done_on": today });
    if let Err(e) = bus::publish(TOPIC_DONE, &payload, DataClass::Personal) {
        log::warn(&format!("could not publish {TOPIC_DONE}: {e}"));
    }
    Ok(())
}

// ----- the task service -----------------------------------------------------

/// Creates or updates the service's task. A service with no estimate has
/// no task. The record is already saved, so a task problem is logged and
/// the daily check tries again.
pub fn sync_task(service: &Service, vehicle_name: &str) {
    let Some(due) = service.next_due.as_deref() else {
        remove_task(service);
        return;
    };
    if service.assignee.is_empty() {
        return;
    }
    let title: String = format!("{} ({vehicle_name})", service.title)
        .chars()
        .take(200)
        .collect();
    let mut task = json!({
        "source_ref": service.source_ref(),
        "title": title,
        "due": due,
        "severity": "info",
        // Car upkeep is about the household's vehicles, not about money or health.
        "data_class": "personal",
        "assignee": service.assignee,
        "link": { "plugin": "car-care", "view": "vehicle", "params": { "id": service.vehicle } },
    });
    if service.is_pure_time()
        && let Some(months) = service.months
    {
        task["recurrence"] = json!(format!("every:{months}m"));
    }
    if let Err(e) = tasks::upsert(&task) {
        log::warn(&format!(
            "could not update the task for {}: {e}",
            service.id
        ));
    }
}

/// Removes the service's task, if there is one.
pub fn remove_task(service: &Service) {
    let found = tasks::list(
        &Filter::new()
            .eq("source_ref", service.source_ref())
            .limit(1),
    );
    match found {
        Ok(rows) => {
            if let Some(id) = rows.first().and_then(|t| t["id"].as_str())
                && let Err(e) = tasks::remove(id)
            {
                log::warn(&format!(
                    "could not remove the task for {}: {e}",
                    service.id
                ));
            }
        }
        Err(e) => log::warn(&format!(
            "could not look up the task for {}: {e}",
            service.id
        )),
    }
}

/// Builds the service rules a new vehicle starts with, from the data pack.
/// Interval rules count from `today` at the current odometer. Dated rules
/// (battery, registration) are created with no date when none was given:
/// their due date stays empty until one is entered.
pub fn default_services(
    pack: &Pack,
    vehicle: &Vehicle,
    today: &str,
    who: &str,
) -> Result<Vec<Service>> {
    let mut out = Vec::new();
    for p in &pack.services {
        let distance = match vehicle.unit {
            Unit::Km => p.km,
            Unit::Miles => p.miles,
        };
        let mut service = Service {
            id: next_id("s")?,
            vehicle: vehicle.id.clone(),
            key: p.key.clone(),
            title: p.title.clone(),
            months: p.months,
            distance,
            anchor: p.anchor.as_ref().map(|(field, months)| Anchor {
                field: field.clone(),
                months: *months,
            }),
            part: p.part.as_ref().map(|(item, category)| Part {
                item: item.clone(),
                category: category.clone(),
            }),
            base_date: today.to_owned(),
            base_odo: distance.map(|_| vehicle.odometer),
            last_done: None,
            next_due: None,
            notified_due: None,
            assignee: who.to_owned(),
        };
        service.next_due = service.computed_due(vehicle);
        out.push(service);
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn vehicle() -> Vehicle {
        Vehicle {
            id: "v1".into(),
            name: "Family car".into(),
            unit: Unit::Km,
            odometer: 47_000,
            read_on: "2027-04-04".into(),
            first_odometer: 40_000,
            first_on: "2027-01-04".into(),
            purchased: None,
            battery_installed: Some("2025-03-01".into()),
            registration_expiry: None,
        }
    }

    fn service(anchor: Option<Anchor>, months: Option<u32>, distance: Option<i64>) -> Service {
        Service {
            id: "s1".into(),
            vehicle: "v1".into(),
            key: "tire_rotation".into(),
            title: "Rotate the tires".into(),
            months,
            distance,
            anchor,
            part: None,
            base_date: "2027-01-04".into(),
            base_odo: Some(40_000),
            last_done: None,
            next_due: None,
            notified_due: None,
            assignee: "m_parent1".into(),
        }
    }

    #[test]
    fn a_distance_rule_moves_when_the_odometer_moves() {
        let s = service(None, Some(12), Some(8_000));
        let mut v = vehicle();
        // Before the second reading, only the time rule is known.
        v.odometer = 40_000;
        v.read_on = "2027-01-04".into();
        assert_eq!(s.computed_due(&v).as_deref(), Some("2028-01-04"));
        // 47 000 km after 90 days puts the 48 000 km target 12 days out.
        assert_eq!(s.computed_due(&vehicle()).as_deref(), Some("2027-04-16"));
    }

    #[test]
    fn a_battery_is_dated_from_the_install_date() {
        let s = service(
            Some(Anchor {
                field: "battery_installed".into(),
                months: 48,
            }),
            None,
            None,
        );
        assert_eq!(s.computed_due(&vehicle()).as_deref(), Some("2029-03-01"));
        let mut no_date = vehicle();
        no_date.battery_installed = None;
        assert_eq!(s.computed_due(&no_date), None);
    }

    #[test]
    fn only_a_pure_time_rule_recurs() {
        assert!(service(None, Some(6), None).is_pure_time());
        assert!(!service(None, Some(6), Some(8_000)).is_pure_time());
        assert!(!service(None, None, Some(8_000)).is_pure_time());
    }

    #[test]
    fn unit_round_trips() {
        assert_eq!(Unit::parse("km"), Some(Unit::Km));
        assert_eq!(Unit::parse("miles").map(Unit::as_str), Some("miles"));
        assert_eq!(Unit::parse("furlongs"), None);
    }
}
