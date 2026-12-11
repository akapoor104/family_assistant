# Design Spec

What the Family Assistant must do and how it should behave. How it is built is in [ARCHITECTURE.md](ARCHITECTURE.md).

## 1. Goals and non-goals

**Goals**

- One place where each family member plans, tracks, gets coached and gets reminded, through plugins they choose.
- Members can see how each other are doing, within the limits each person sets.
- Plugins work together: an event in one can trigger work in another.
- Uniform input, output, monitoring and reporting across all plugins.
- New or improved plugins can be added or swapped while the system runs.

**Non-goals (for now)**

- More than one family per installation.
- Holding bank logins or connecting to banks directly.
- Native mobile apps. The web app is installable (PWA) and works on Android and Chrome.
- A voice app on Google Nest Hub. Google ended third-party voice apps in 2023; see section 8.
- Languages other than English.

## 2. People, roles and modes

A **role** controls what someone may do. A **mode** controls how the interface looks. They are independent.

| Role | Who | Can do |
|---|---|---|
| Admin | One or both parents | Everything an adult can, plus: invite members, enable plugins for the family, approve plugin installs, set budgets, manage backups, enrol devices |
| Adult | Parents, grandparents | Enable plugins for themselves, own their data, set their sharing |
| Child | Under 13 | Use plugins a guardian enabled for them; cannot enable money plugins; guardians see their data |

| Mode | Intended for | Differences |
|---|---|---|
| Standard | Parents | Full density |
| Kid | The child | Fewer choices per screen, friendly language, progress and streaks, no money figures |
| Senior | Grandparents | Larger text and touch targets, high contrast, one main action per screen, voice button always visible |
| Hub | A cast or wall display | Read-only, glanceable, summary-level content only |

Any member may pick any mode except Kid-role accounts, whose mode is set by a guardian.

**Households.** A family is made of one or more households. This family has two: parents and child in one home, grandparents in another. Some data belongs to a person (health, career); some belongs to a household (home, vehicles, joint finances). Each plugin declares which it uses. Household data is owned jointly by that household's adults.

**Acting for someone else.** Guardians can always act for their child. An adult can grant another adult a *delegate* permission for one plugin (for example, a parent entering check-ups for a grandparent). Delegate actions are logged, shown to the owner, and can be withdrawn at any time.

## 3. Login

- **Adults:** Google sign-in. Only email addresses on the family allow-list can sign in. The first admin is set at install time.
- **Child (under 13):** a profile created by a guardian, with a PIN. PIN login works only on devices an admin has enrolled. Five wrong attempts lock the profile until a guardian unlocks it. When the child turns 13 a guardian may convert the profile to Google sign-in.
- **PIN for adults:** an admin may allow PIN login on enrolled devices for any member (useful for grandparents on a home tablet). Off by default.
- **Sessions:** kept on the server; the browser holds only an opaque cookie. Sensitive actions (changing sharing, approving plugins, restore) require a recent Google sign-in.

## 4. Plugins are opt-in

- Nothing is enabled at install except the core (home, tasks, inbox, settings, reviewer).
- Enabling has two steps: an admin makes a plugin **available to the family**, then each member **turns it on for themselves** (a guardian does this for the child).
- Plugins that work on household data (home, vehicles, joint finances) are turned on per household by one of its adults.
- A plugin that is off shows no menu entry, sends nothing, collects nothing and receives no events.
- Turning a plugin off stops it at once. The member chooses to keep or delete its data.
- A plugin may declare an audience (for example "adults only"); the core enforces it.

## 5. Consent and sharing

The owner of data decides who sees it.

**Three levels, set per plugin and per audience**

| Level | Others see |
|---|---|
| Private | Nothing; not even that the plugin is in use |
| Summary | A status line and a few headline numbers the plugin defines as safe (for example "on track", "3 of 4 workouts this week") |
| Full | Everything in that plugin |

An **audience** is a single member, a household, a group (parents, grandparents, adults) or everyone.

**Per-item override:** any record can be marked private, which hides it even from audiences with Full.

**Defaults** (each member can change their own)

| Owner | Plugin kind | Default for others |
|---|---|---|
| Adult | Money, health | Private |
| Adult | Events, shopping, career and skills | Full to adults of their household, Summary to everyone else |
| Household | Home, vehicles | Full to that household's adults, Summary to its children, Private to the other household |
| Household | Money | Owned by that household's adults; Private to everyone else |
| Grandparent | Health | Summary to parents (suggested at setup, must be confirmed by the grandparent) |
| Child | Everything | Full to guardians, Summary to grandparents |

Household data is owned jointly: either adult of the household can change its sharing, and the other is told.

**Rules that cannot be overridden**

- A child's data is always visible to guardians.
- Money plugins are never visible to a Child role above Summary, and Summary for money shows status words only, never amounts.
- Every view of someone else's Full data is written to an audit log the owner can read.
- Plugins never perform consent checks themselves; the core decides what a plugin is asked to show (see ARCHITECTURE section 6).

## 6. Uniform input

- **Intake box** on every screen: type or speak a sentence ("remind me to rotate the tires in March", "I walked 30 minutes"). The system works out which plugin it belongs to and shows a confirmation card before saving anything. If something is missing it asks one short follow-up question. Input is always recorded for the member who is signed in; shared tablets have a quick profile switch.
- **Voice:** a microphone button. Audio is recorded in the browser and transcribed by a speech model on the home server, so speech never goes to an outside service. The browser's own speech recognition is not used. Where no local speech model is reachable, the button is hidden.
- **Forms:** each plugin's own screens, built from the shared components, so they look and behave alike.
- **Interviews:** guided question-and-answer flows for building up a profile (finances, health, career). Answers can be saved, resumed and revised.
- **File import:** summary files in the formats defined in [DATA_FORMATS.md](DATA_FORMATS.md).
- **Attachments:** photos and files (receipts, warranty cards, documents) can be attached wherever a plugin offers an upload field. They are stored encrypted on the home server and included in backups.

## 7. Uniform output, monitoring and reporting

- **Home (Today):** tasks due, reminders, and one summary card per enabled plugin.
- **Family view:** the summary cards other members have shared with you.
- **Tasks:** one list across all plugins, each task assigned to a member, with due date and recurrence.
- **Inbox:** every notification, whatever other channel also carried it.
- **Reviews:** monthly, quarterly and annual roll-ups assembled from each plugin's report section, per member and for the family.
- **Monitoring:** plugins raise alerts through the same notification path, with a severity (info, action needed, urgent).

### Family feed

A built-in, family-only feed for communication and discovery. It is part of the core, not a plugin.

- **Milestones:** when a plugin reports a milestone, it appears in the feed for everyone the owner shares that plugin with at Summary or above.
- **Cheers and notes:** members can react to a feed item or send a short note to another member or household. There is no messaging outside the family. Guardians can read their child's notes.
- **Ask to see:** a member can ask another for a higher sharing level on a plugin; the owner approves or declines, and nothing changes until they do.
- **Discovery:** everyone can browse the plugins available to the family. A member can mark their use of a plugin as *discoverable*, which lets others see that they use it without seeing any data. This is off by default.

### Feedback and approval

- **Feedback:** anyone with Full access to a screen can leave a comment or cheer on it. The core shows this under the screen and tells the plugin, so no plugin has to build it.
- **Approval:** a task can name an approver (for example a guardian for a child's practice task). It is complete only when the approver confirms.

## 8. Notifications and Google surfaces

| Channel | Use | Phase |
|---|---|---|
| In-app inbox | Everything | First |
| Email | Digests, action-needed items | First |
| Web push | Time-sensitive reminders on phones | First |
| Google Calendar and Tasks | Dated tasks and events, so they appear on Android and Nest Hub without extra work | First |
| Hub dashboard | A castable read-only page for a Nest Hub or spare screen | Later |
| SMS | Urgent alerts only; has a per-message cost | Later, optional |

Each member sets channels per severity, quiet hours, and whether to get a daily digest instead of individual messages. Calendar and Tasks sync is per member and requested only when they turn it on.

**Sensitive items on outside channels.** Tasks and notifications carry a data class. A sensitive one (health, money) leaves the server only under a generic title such as "Health reminder", with a link back to the app; this applies to Google Calendar and Tasks, email, web push and SMS. A member may choose to show full titles on their own Google Calendar, for their own items only.

## 9. AI use, privacy and cost

- Every plugin tries, in order: built-in rules, the local model on the home server, a cheap hosted decision model (Jev), and only then a cloud LLM (Claude, OpenAI or Gemini).
- Data is labelled **public**, **personal** or **sensitive**. Sensitive data (financial, health) is only ever processed by the first two steps. Personal data has names and identifiers replaced before it goes to a hosted service. Only public questions (general research) go out unchanged.
- **Live research** (products, prices, events, scholarships, insurance options) uses a cloud LLM with web search, for public questions only. Answers list their sources. Research has its own share of the budget because it costs more per request.
- One monthly budget for all hosted AI, $20 by default. At 80% the admin is warned. At 100% hosted steps switch off until the next month and plugins fall back to rules and the local model.
- Every plugin must work, in a reduced form, with all AI steps unavailable.
- Advice plugins (money, health, career) show a standing notice that output is informational, not professional advice.

## 10. Security requirements

- All access over HTTPS; the home server is reached through a tunnel, with no open router ports.
- Plugins run sandboxed and can only use services their manifest requests and an admin approved.
- Sensitive records are encrypted at rest. Secrets (API keys, tokens) are stored encrypted and never shown to plugins.
- No sensitive data in logs.
- Rate limits on login and PIN attempts.
- An admin can export all of a member's data and delete it. Both cover the member's plugin records, files, tasks, notifications, feed items and feedback. After a deletion the audit log keeps its entries about the member and one saying they were deleted, so the family can still see who did what; those entries name actions, never content. Backups made earlier keep the data until they expire.
- State-changing requests are protected against cross-site forgery.
- Encryption keys are kept outside the database. The backup can be written by the server but only opened with a recovery key that is not stored on it.
- At least two admins are recommended. If every admin is locked out, a new admin can be granted from the server's own console.
- Devices marked as shared keep no offline copy of anyone's data, and signing out clears what a device has cached.

## 11. Backup and hosting

- Automatic encrypted backup every night to a local disk, then to Google Drive. Restore is tested as part of setup.
- Hosting moves in phases, easiest first: home server (Framework Desktop), then an optional Raspberry Pi variant, then a cloud server. Moving between them is backup on one, restore on the other.
- A System screen for admins shows plugin states, last backup, AI spend, the local model and speech servers, and anything waiting or failed.
- A plugin that keeps failing is suspended automatically and the admins are told; other plugins carry on.
- Upgrading the core is: back up, start the new version, check health; rolling back is the previous version plus that backup.

## 12. Non-functional targets

| Area | Target |
|---|---|
| Page response on home network | Under 300 ms for plugin screens that use no AI |
| Plugin swap | No restart; in-progress requests finish on the old version |
| Recovery | Lose at most 24 hours of data; restore in under 1 hour |
| Accessibility | WCAG 2.1 AA; Senior mode at 1.3× text size or more |
| Running cost | Hosted AI at or under the monthly cap; everything else on free tiers where available |
| Raspberry Pi variant | All features except the local model and voice, unless it can reach the home server for them |

## 13. Acceptance scenarios

1. A grandparent on a tablet in Senior mode says "remind me about my eye appointment on the 14th", confirms the card, and the event shows on the Nest Hub via Google Calendar.
2. The child logs in by PIN on the family tablet, sees only kid-suitable plugins, and cannot open any money plugin.
3. A parent turns on Health Coach, sets sharing to Summary for the other parent, and the other parent sees a status line but no details.
4. An admin drops a new version of a plugin into the plugins folder, approves it in Settings, and it is live without a restart; rollback restores the previous version.
5. With the internet disconnected, home maintenance, car care, tasks and the local-model coaches still work.
6. The monthly AI budget reaches its cap; hosted AI stops, the admin is told, and plugins keep working in reduced form.
7. The server disk is replaced; the admin restores last night's backup from Google Drive and everyone's data is back.
8. A family without a car never sees Car Care anywhere in the interface.
9. The parents' Home Maintenance and the grandparents' Home Maintenance hold separate items; neither household sees the other's unless it chooses to share.
10. A health reminder appears on the member's Google Calendar as "Health reminder" with no detail, and in the app with its full title.
11. A birthday is 40 days away; Shopper returns a sourced shortlist a few minutes later without the member waiting on a spinner, and no name left the server.
12. The child marks a practice task done; it shows as awaiting approval until a guardian confirms, and the guardian's cheer appears in the child's feed.
