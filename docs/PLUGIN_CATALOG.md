# Plugin Catalogue

All planned plugins, grouped by family. Every plugin is optional and off by default. Numbers in brackets refer to the original idea list in `prompt`.

## 1. Families

| Family | Plugin id | Archetypes | Covers | Wave |
|---|---|---|---|---|
| **Money** | `retirement-tax-planner` | Planner, Advisor | Retirement projection, tax planning [4, 41] | **1** |
| | `spend-bills` | Tracker | Cards and expenses, subscriptions, FSA receipts, utility bills [3, 26, 27, 35] | 2 |
| | `investing` | Advisor, Monitor | Portfolio review, down-market alert [2, 40, 42] | 2 |
| | `savings-goals` | Planner | Big-item saving, general financial plan [14, 15] | 3 |
| | `insurance` | Advisor, Shopper | Car, home, life insurance review and shopping [22] | 3 |
| **Home** | `home-maintenance` | Scheduler | Carpet, fridge, drains, AC filters and service [19, 25, 28, 32, 33] | **1** |
| | `utility-usage` | Tracker | Electricity and water consumption [1] | 2 |
| | `warranty` | Tracker, Reminder | Warranties and expiry [21] | 2 |
| | `garden` | Scheduler | Lawn, trees, flowers, vegetables by climate zone [29] | 3 |
| | `home-improvement` | Planner | Projects, budget, steps [20] | 3 |
| **Vehicles** | `car-care` | Scheduler, Tracker | Battery, tires, services [30, 39] | **1** |
| **Health** | `health-coach` | Coach | Habits, activity, sleep, goals [16] | **1** |
| | `checkups` | Scheduler | Physical, dental, eye appointments [38] | 2 |
| | `fitness-coach` | Coach | Exercise and sports improvement [13] | 2 |
| | `elder-care` | Reminder, Monitor | Medication reminders, refills, daily check-in, doctor contacts (added) | 2 |
| **Growth & Education** | `career-skill-coach` | Coach, Advisor | Career planning for adults, skill building for adults and child [12, 43] | **1** |
| | `school-advisor` | Advisor, Tracker | School progress, guidance [5, 23] | 2 |
| | `college-scholarship` | Advisor | College and scholarship search [11] | 3 |
| | `scouting` | Advisor, Tracker | Rank and badge progress [37] | 3 |
| | `hobbies` | Recommender | Finding and starting hobbies [17] | 3 |
| **Lifestyle** | `event-planner` | Planner | Birthdays, vacations [7, 8] | **1** |
| | `season-pass` | Tracker | Ski and snowboard pass use and value [31] | 3 |
| | `meetups` | Recommender | Local groups and events [18] | 3 |
| | `recommender` | Recommender | Streaming picks, skill-building toys [34, 44] | 3 |
| **Shopping** | `shopper` | Shopper | Product search, gift and bargain modes [6, 24] | **1** |
| **Family life** (added) | `chores-allowance` | Tracker | Chores and allowance for the child | 2 |
| | `meals-grocery` | Planner | Meal plan and grocery list | 3 |
| | `family-calendar` | Scheduler | Shared calendar, carpool | 3 |
| | `document-vault` | Tracker, Reminder | Passport, licence and document expiry | 3 |
| | `emergency-info` | Tracker | Contacts, allergies, key facts | 2 |
| | `digital-wellbeing` | Coach | Screen-time check-ins | 3 |
| | `pet-care` | Scheduler | Vet, food, medication | 3 |
| **Core** (built in, not a plugin) | reviewer | Reporter | Monthly, quarterly, annual reviews [36] | **1** |
| | family feed | — | Milestones, cheers, notes, ask-to-see requests, plugin discovery | **1** |
| | feedback and approval | — | Comments and cheers on shared screens; approver on tasks | **1** |

Wave 1 is the agreed first set: one plugin per family. Waves 2 and 3 are suggested orderings, not commitments.

## 2. Wave 1 plugins

### `home-maintenance` (Home)
- **For:** adults. **Scope:** household. **Data class:** personal.
- **Does:** a list of home items (HVAC, fridge, carpets, drains), each with tasks on an interval or season. Ships a data pack of default intervals. Generates tasks, tracks completion history, publishes `home.task.due` and `home.task.done`.
- **AI use:** none needed. Claims intake text that names a job and confirms a reminder (DECISIONS, WP-4.5).
- **Why first:** simplest full path through store, schedules, tasks, notifications and summary. It is the reference plugin.

### `car-care` (Vehicles)
- **For:** adults. **Scope:** household. **Data class:** personal.
- **Does:** vehicles with mileage and dates; service rules by time or distance (tire rotation, oil, battery age, registration). Publishes `vehicle.service.due`, and `purchase.planned` when a part is due.
- **AI use:** none needed. Claims intake text about a vehicle and confirms a reminder, asking which car when several fit (DECISIONS, WP-4.5).

### `event-planner` (Lifestyle)
- **For:** everyone; child via guardian. **Scope:** member or household, chosen per plan. **Data class:** personal.
- **Does:** birthdays and trips as plans with a date, people, budget and checklist; a checklist item with a date becomes a task (so it reaches Home and calendar sync). Publishes `event.birthday.upcoming` (lead time set per plan, default 21 days, once per birthday per year) and `event.trip.planned` (when a trip is saved or changed). A birthday plan kept by a member reaches that member's `shopper`; a household plan's birthday reaches no member-scope subscriber (DECISIONS 463).
- **AI use:** public research for ideas and itineraries through `decide.research` (age, interests, place, month and a rounded budget; never a name). Works with `decide` unavailable: the starter checklist is always there.

### `shopper` (Shopping)
- **For:** adults; a child keeps a wish list only (audience `everyone`, DECISIONS 520). **Scope:** member. **Data class:** personal. Gift needs are private to the planner (DECISIONS 524).
- **Does:** a need ("gift for a 10-year-old who likes robotics, under $50") becomes a shortlist with reasons. Gift mode reacts to `event.birthday.upcoming`; bargain mode tracks a target price. Publishes `purchase.planned` and `purchase.made`.
- **AI use:** live web research with sources, answered asynchronously; classification of options by Jev or the local model. Ages and interests are sent, never names. Prices are shown as found on a date, not as guaranteed.

### `health-coach` (Health)
- **For:** each member individually; child via guardian with kid-suitable goals. **Scope:** member. **Data class:** sensitive.
- **Does:** a health interview builds the health summary file; rules read it to offer habits; the member picks a few (walking, sleep, water, strength, their own; a child gets active play, water and bedtime); daily or weekly check-ins by intake ("walked 20 minutes") or tap; streaks and weekly progress; a daily check-in task under the generic title "Health check-in". Publishes `health.checkin.missed` (only when the member chooses it; empty payload) and `goal.milestone.reached` (a generic title such as "Habit streak: 30 days"). No single wearable is assumed, so entry is manual or by voice, with an import hook for later. Not medical advice; every screen says so.
- **AI use:** none is needed: ideas and encouragement are rules. Optionally (a setting, default off) the local model rewords one sentence of encouragement; it is asked as `sensitive`, so it never leaves the server, and arrives as `decide.result`. Topic research is not used (DECISIONS 559).
- **Sharing default:** private; grandparents are offered Summary to parents.

### `career-skill-coach` (Growth & Education)
- **For:** parents (career and skills), child (skills only, Kid mode). **Scope:** member. **Data class:** personal. Audience `everyone`; the child sees only the skills path (DECISIONS 581). The child's practice tasks can name a guardian as approver, which the guardian turns on from the child's page (DECISIONS 589).
- **Does:** an interview captures current role, strengths, interests and a target; produces a skill plan with small weekly practice tasks and milestones; tracks weeks of practice in a row by reading `tasks.list` and publishes `goal.milestone.reached` under a generic title (DECISIONS 588, 590). Starter plans for ten skills are built in and are suggestions. For the child: age-suitable skills (typing, coding, an instrument, a sport) with guardian-visible progress.
- **AI use:** public research for learning paths and resources; local model for feedback wording. Research questions are built from the skill, level and an age band only, never a name or typed text; the plugin works with `decide` unavailable.

### `retirement-tax-planner` (Money)
- **For:** adults only. **Scope:** household (each household has its own plan). **Data class:** sensitive.
- **Does:** reads the financial summary file (built by interview or imported), then runs local calculations: retirement projection under a few scenarios, contribution room, withdrawal order, a tax-year estimate and a checklist of dated tax tasks. Yearly limits and brackets come from a data pack that is updated by swapping the pack, not the code. Each pack names its official source and the person who reviewed it; the plugin will not estimate a tax year without a reviewed pack, and an admin task each January prompts the review (tasks are sensitive and leave the server only as "Money reminder"). The checklist dates are the pack's estimated payment dates. The financial summary also gets the plugin's disclaimer. This is a meta-analysis of supplied aggregates, not first-hand account analysis.
- **AI use:** rules and arithmetic locally. Public research for general questions about rules and limits. No figures leave the server.
- **Sharing default:** private; Summary shows status words only.

### Reviewer (core)
- Collects each enabled plugin's `report` section and assembles monthly, quarterly and annual reviews per member and for the family, honouring consent. Wording is tidied by the local model when available.

### Family feed, feedback and approval (core)
- The feed shows milestones (from `goal.milestone.reached`), reactions, short notes between members, and requests to see more. It honours each plugin's sharing level. See DESIGN_SPEC section 7.
- Feedback left on a shared screen is delivered to the plugin as `feedback.received`. Task approval is handled by the core's Tasks service.

## 3. Coverage of plugin kinds in wave 1

Scheduler (home, car), Tracker (car), Planner (events, retirement), Advisor (retirement, career), Coach (health, career), Shopper (shopper), Reporter (reviewer). Recommender and Monitor first appear in wave 2 (`investing` down-market alert) and wave 3.

## 4. Shared event catalogue

Plugins interoperate by publishing and subscribing to these topics. Payloads carry facts, not sensitive figures. New topics are added here first.

| Topic | Published by | Typical subscribers | Payload (personal class unless noted) |
|---|---|---|---|
| `event.birthday.upcoming` | event-planner | shopper | `person` (the plan's own `p_` reference, never a name), `date`, `turning` (only when a birth year is known), `days_ahead`, `plan` |
| `event.trip.planned` | event-planner | shopper, savings-goals, car-care | `plan`, `destination`, `start`, `end` (when set), `travel_mode` (`car`, `plane`, `train`, `bus`, `boat`, `other` or `unknown`) |
| `purchase.planned` | shopper, car-care, home-maintenance | spend-bills, savings-goals | item, category, needed by, and an estimate band when the publisher has one |
| `purchase.made` | shopper | spend-bills, warranty | item, category, date |
| `home.task.due` / `home.task.done` | home-maintenance | reviewer | item, task |
| `vehicle.service.due` / `vehicle.service.done` | car-care | reviewer | vehicle ref, service |
| `health.checkin.missed` | health-coach, elder-care | the core: a notification to every other member who sees the plugin at Summary or more, naming the member only (sensitive for health and money) | none beyond the fact |
| `goal.milestone.reached` | any coach or planner | reviewer, family feed | plugin, goal title |
| `finance.plan.updated` | retirement-tax-planner | reviewer | none beyond the fact (sensitive figures stay in records) |
| `market.drawdown.alert` | investing | savings-goals | index, threshold band (public) |
| `schedule.<plugin>.<name>` | core scheduler | the owning plugin | none |
| `member.plugin.enabled` | core | the plugin itself, when it is newly turned on for a member or household | `plugin` (public). There is no `.disabled` topic: a plugin that is off receives nothing |
| `decide.result` | core gateway | the requesting plugin | request id, tag, ok, text, sources |
| `feedback.received` | core | only the plugin whose screen it was left on, and only if it lists the topic under `subscribes` | `id`, `plugin`, `view`, `subject`, `from`, `kind` (comment or cheer), `at`, and `text` for a comment; a money or health plugin gets no `text` and asks for it through the screen |
| `task.created`, `task.requested`, `task.accepted`, `task.declined`, `task.awaiting-approval`, `task.approved`, `task.sent-back`, `task.completed`, `task.removed` | core tasks | only the plugin that made the task (its `source`), if it subscribes; nothing for a plain task | `task_id`, `source`, `assignee`, `approver`, `state`; never a title |
| `core.plugin.suspended` | core | none (admins are told through the inbox) | `plugin`, `failures`, `window_minutes` (public) |

## 5. Adding or replacing a plugin

1. Add or update its row in section 1 and any new topics in section 4.
2. Copy `plugins/_template`, follow [PLUGIN_SDK.md](PLUGIN_SDK.md).
3. A replacement keeps the same `id` and raises the version; `migrate` carries data forward. A competing implementation uses a new `id`, and the admin chooses which one is available to the family.
