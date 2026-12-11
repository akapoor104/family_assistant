# Data Formats

The fixed formats that plugins and the core exchange. JSON Schemas for each will live in `schemas/` and become authoritative once written.

## 1. Summary files

A **summary file** is a compact, versioned description of one area of a member's or household's life, made of aggregates only. Plugins analyse the summary; they never see the underlying accounts or records. This is the "meta-analysis" input.

**How one is produced**

1. **Interview (default):** a guided question flow in the app builds the file step by step. It can be paused and revised.
2. **Manual edit:** the same data as a form.
3. **Import:** upload a JSON file in this format, produced by any outside tool (for example an assistant that already reviewed the accounts). The import screen shows exactly what was read before saving.

**Rules for every summary file**

- Aggregates and bands only. No account numbers, institution logins, transaction lists, government identifiers or full dates of birth.
- Data class is `sensitive`: stored encrypted, never sent to hosted AI.
- People are referred to by member id, never by name.
- Each import or revision is kept as a new version with its `as_of` date, so plugins can show change over time.

### Common envelope

```json
{
  "format": "family-assistant/summary",
  "kind": "financial",
  "version": 1,
  "as_of": "2026-12-01",
  "scope": "household",
  "owner": "h_home1",
  "source": "interview",
  "members": ["m_parent1", "m_parent2"],
  "data": { }
}
```

| Field | Values |
|---|---|
| `kind` | `financial`, `health` (more kinds may be added: `career`, `education`) |
| `scope` | `household` or `member` |
| `owner` | The household id (`h_`) or member id (`m_`) the file belongs to |
| `source` | `interview`, `manual`, `import` |

### 1.1 Financial summary, version 1

`scope: household`. Amounts are whole US dollars.

```json
{
  "household": {
    "filing_status": "married_joint",
    "state": "CA",
    "dependents": 1
  },
  "people": [
    { "member": "m_parent1", "birth_year": 1971, "target_retirement_age": 65,
      "employment": "employed", "expected_social_security_monthly": 3200, "claim_age": 67 }
  ],
  "income": {
    "gross_annual": 210000,
    "by_type": { "wages": 200000, "interest_dividends": 6000, "other": 4000 }
  },
  "spending": {
    "annual_essential": 85000,
    "annual_discretionary": 30000,
    "expected_retirement_annual": 95000
  },
  "accounts": [
    { "type": "traditional_401k", "owner": "m_parent1", "balance": 620000,
      "annual_contribution": 23000, "employer_match_annual": 8000,
      "allocation": { "stocks": 70, "bonds": 25, "cash": 5 } },
    { "type": "roth_ira", "owner": "m_parent2", "balance": 140000, "annual_contribution": 7000,
      "allocation": { "stocks": 85, "bonds": 15, "cash": 0 } }
  ],
  "debts": [
    { "type": "mortgage", "balance": 310000, "rate_percent": 3.4, "years_left": 17 }
  ],
  "property": [
    { "type": "primary_home", "estimated_value": 900000 }
  ],
  "tax": {
    "last_year": { "tax_year": 2025, "agi": 195000, "federal_tax": 28000, "state_tax": 9000,
                   "deduction": "standard" },
    "withholding_ytd": 24000,
    "estimated_payments_ytd": 0
  },
  "goals": [
    { "label": "Retire at 65", "target_year": 2036 },
    { "label": "College fund", "target_year": 2034, "target_amount": 150000 }
  ],
  "assumptions": { "inflation_percent": 2.5, "return_stocks_percent": 6.5, "return_bonds_percent": 3.5 }
}
```

Account `type` values: `cash`, `taxable_brokerage`, `traditional_401k`, `roth_401k`, `traditional_ira`, `roth_ira`, `hsa`, `education_529`, `pension`, `annuity`, `other`.
Debt `type` values: `mortgage`, `auto`, `student`, `credit_card`, `other`.

All sections except `household` and `people` are optional; a plugin states what it could not compute because a section was missing.

### 1.2 Health summary, version 1

`scope: member`. Built by interview and self-report; no clinical records, no diagnoses required.

```json
{
  "member": "m_grandparent1",
  "birth_year": 1944,
  "activity": { "active_minutes_per_week": 90, "strength_sessions_per_week": 0, "mobility": "walks_unaided" },
  "sleep": { "typical_hours": 6.5, "quality": "fair" },
  "nutrition": { "self_rating": "good", "water_cups_per_day": 5 },
  "measures": { "weight_trend": "stable", "blood_pressure_band": "elevated", "resting_heart_rate_band": "normal" },
  "limitations": ["knee pain on stairs"],
  "routine_care": { "last_physical": "2026-05", "last_dental": "2026-09", "last_eye": "2025-11" },
  "goals": [ { "label": "Walk 20 minutes daily", "priority": 1 } ],
  "preferences": { "checkin_time": "09:00", "tone": "gentle" }
}
```

Measures are bands (`low`, `normal`, `elevated`, `high`), not readings. Every field except `member` is optional. An import hook for wearable exports is reserved for a later version.

## 2. Event envelope

```json
{
  "id": "evt_01J...",
  "topic": "event.birthday.upcoming",
  "owner": "m_parent1",
  "source": "event-planner",
  "data_class": "personal",
  "at": "2026-12-06T07:00:00-08:00",
  "payload": { "person": "m_kid1", "date": "2027-01-15", "turning": 11, "days_ahead": 40 }
}
```

- `owner` is the member whose data the event concerns; consent and enablement are checked against it.
- `data_class` may be `public` or `personal`. Events must not carry `sensitive` payloads; publish the fact and keep the figures in records.
- Delivery is at least once; subscribers must tolerate duplicates (use `id`).
- Asynchronous results arrive as `decide.result`; its payload is shown in [PLUGIN_SDK.md](PLUGIN_SDK.md) section 4.

## 3. Record

What `store.put` saves. Plugins supply `collection`, `id`, `body` and options; the host fills in the rest. `subject` is a member id (`m_`) or a household id (`h_`), according to the plugin's scope.

```json
{
  "plugin": "car-care",
  "collection": "vehicles",
  "id": "v1",
  "subject": "m_parent1",
  "data_class": "personal",
  "private": false,
  "schema": 1,
  "body": { "label": "Family car", "odometer": 44210, "odometer_at": "2026-11-30" },
  "created_at": "...", "updated_at": "..."
}
```

## 4. Task

```json
{
  "id": "tsk_01J...",
  "source": "car-care",
  "source_ref": "v1:tire_rotation",
  "assignee": "m_parent1",
  "title": "Rotate tires — Family car",
  "due": "2027-03-03",
  "recurrence": null,
  "severity": "info",
  "data_class": "personal",
  "public_title": null,
  "approver": null,
  "state": "open",
  "link": { "plugin": "car-care", "view": "vehicle", "params": { "id": "v1" } }
}
```

`source` + `source_ref` identify a task uniquely, so a plugin can upsert without creating duplicates. `recurrence` uses a small set: `daily`, `weekly`, `monthly`, `yearly`, or `every:<n><d|w|m|y>`.

- `data_class` and `public_title`: when a task is `sensitive`, only `public_title` leaves the server (Google Calendar and Tasks, email, push). If it is null the host uses a generic title for the plugin's family, such as "Health reminder".
- `approver`: a member id. The task moves from `open` to `awaiting_approval` when the assignee completes it, and to `done` when the approver confirms. States: `requested` (awaiting the assignee's acceptance), `open`, `awaiting_approval`, `done`, `declined`.

## 5. Summary card and report section

```json
{ "status": "attention", "headline": "Tire rotation due 3 March",
  "metrics": [ { "label": "Open tasks", "value": "2" } ] }
```

```json
{ "period": "2026-Q4", "title": "Vehicles",
  "highlights": ["Oil change done in October"],
  "numbers": [ { "label": "Services completed", "value": "2" } ],
  "next_steps": ["Rotate tires by 3 March"] }
```

`status` is one of `ok`, `attention`, `urgent`, `none`.

## 6. Versioning

- Every format has a `version` or `schema` number. Readers accept the current and previous version.
- Adding optional fields does not raise the version. Renaming, removing or changing meaning does.
- Changes to anything in this file are contract changes (see CLAUDE.md).

## 7. Data pack header

Any file of yearly or reference figures in a plugin's `assets/` starts with this header. The host refuses to load a pack without `source`. `reviewed_by` and `reviewed_on` are both `null` until a person has checked the figures; a plugin reads its pack through `packs.get`, which marks it `reviewed: false`, and must then say the figures are unchecked or refuse what depends on them. (Packs shipped before this used the placeholder `m_unreviewed`; the host reads that as unreviewed too.)

```json
{
  "format": "family-assistant/data-pack",
  "pack": "us-federal-tax",
  "applies_to": "2026",
  "source": [ { "title": "Name of the official publication", "url": "https://..." } ],
  "prepared_on": "2026-12-01",
  "reviewed_by": "m_parent1",
  "reviewed_on": "2026-12-05",
  "data": { }
}
```

A model may draft a pack from the named sources; a person checks it against them and is recorded as the reviewer.

## 8. File reference

What an action receives for an `upload` field, and what `files.info` returns. The file itself is stored encrypted on disk and is never sent to a hosted service.

```json
{ "id": "fil_01J...", "name": "dishwasher-warranty.pdf", "type": "application/pdf",
  "size": 182044, "data_class": "personal", "uploaded_by": "m_parent1", "at": "..." }
```

Limits: 20 MB per file; images, PDF and plain text only.

## 9. Feed item and feedback

```json
{ "id": "fd_01J...", "kind": "milestone", "from": "m_kid1", "to": "family",
  "plugin": "career-skill-coach", "text": "Finished week 4 of typing practice",
  "reactions": [ { "by": "m_grandparent1", "kind": "cheer" } ], "at": "..." }
```

`kind` is `milestone`, `note` or `ask_to_see`. `to` is a member id, a household id or `family`. An `ask_to_see` item carries `plugin`, `level` and `state` (`pending`, `approved`, `declined`).

```json
{ "id": "fb_01J...", "plugin": "career-skill-coach", "view": "plan", "subject": "m_kid1",
  "from": "m_parent1", "kind": "comment", "text": "Great progress this week", "at": "..." }
```
