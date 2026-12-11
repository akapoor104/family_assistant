# Roadmap

Milestones are ordered so that each one ends with something the family can use or an admin can verify. Work packages for each are in [IMPLEMENTATION_GUIDE.md](IMPLEMENTATION_GUIDE.md).

## Milestones

| | Milestone | Ends with | Hosting |
|---|---|---|---|
| **M0** | Skeleton | Sign in with Google from a phone, through the tunnel, to an empty Home screen. Nightly local backup and a tested restore. CI running on GitHub. | H1 |
| **M1** | Plugin runtime | The contract (`wit/`, `schemas/`, including the web API spec) frozen at 0.1. Attachments stored and backed up. The template plugin loads, renders a screen, saves a record, and is hot-swapped to a new version and rolled back. | H1 |
| **M2** | Core services | Members, households, roles, delegates, enrolled devices and PIN login, enablement, consent levels, audit log, event bus, scheduler, tasks, inbox, email and web push. Generic titles for sensitive items on outside channels. System screen and automatic plugin suspension. Kid and Senior modes on core screens. | H1 |
| **M3** | First two plugins | `home-maintenance` and `car-care` in daily use. Google Calendar and Tasks sync. Backup to Google Drive. | H1 |
| **M4** | Decision ladder and intake | Rules, local model, Jev and one cloud LLM behind the gateway, with privacy guard and budget cap. Asynchronous generation and live web research. Intake box with text and locally transcribed voice, routing to the two plugins. | H1 |
| **M5** | Planners and coaches | `event-planner`, `shopper`, `health-coach`, `career-skill-coach`, `retirement-tax-planner`. Interviews and summary files. The birthday → gift chain works end to end. | H1 |
| **M6** | Reviews, feed and polish | Monthly, quarterly, annual reviews. Family feed, feedback and task approval. Family view. Hub dashboard. Accessibility pass. Member export and delete. | H1 |
| **M7** | Raspberry Pi variant (optional) | ARM64 images; restore from an H1 backup onto a Pi; local model off or remote. | H2 |
| **M8** | Cloud variant | Same stack on a small VM; restore from backup; tunnel optional. | H3 |
| **M9** | Operations and onboarding | One command to prepare, check and update a host (desktop, Pi, cloud, local trial); plugins carried in the image; a plugin scaffold and check run in CI; guides and cheat sheets per role | H1–H3 |
| **W2+** | Further plugin waves | Wave 2 and 3 plugins from the catalogue, one at a time, by family priority. | any |

## Dependencies

```
M0 → M1 → M2 → M3 → M4 → M5 → M6
                 └────────────→ M7, M8 (any time after M3)
```

M4 can start in parallel with M3 once M2 is done; the gateway does not depend on the first plugins.

## What each milestone proves

- **M0:** hosting, login, backup. The riskiest setup items are found early (tunnel, Google consent screen status, token lifetime).
- **M1:** the central bet, hot-swappable WebAssembly plugins with screens as data. If this proves too costly, the fallback is compiled-in plugins behind the same contract, decided here and nowhere later.
- **M2:** privacy model before any real data exists.
- **M3:** the whole path with two simple, AI-free plugins.
- **M4:** cost and privacy controls before any plugin that wants AI.
- **M5:** sensitive data handling and cross-plugin events.

## Items to settle before or during M0

| Item | Owner |
|---|---|
| Domain name and Cloudflare Tunnel hostname | Admin |
| Google Cloud project: pick the user type at creation ("Personal" if offered; otherwise External, published to production and never left in Testing); allow-listed emails | Admin |
| Email sending method (provider or SMTP account) | Admin |
| Backup disk and recovery key sheet | Admin |
| Local language model and speech model, and whether they run in containers or directly on Ubuntu (depends on GPU access from containers) | Decided at M4: Ollama and speaches in an opt-in Compose profile, host install as fallback; GPU use still to verify on the hardware (DECISIONS 430-439) |
| TypeSafe (Jev) API key: self-serve, pay as you go, from console.typesafe.ai | Admin, before M4 |
| Cloud LLM API key(s), which provider is the default, and that it offers web search | Default decided at M4: Anthropic, `claude-haiku-5-5`, with web search (DECISIONS 307, 450); the key is the admin's |
| Rules engine: GoRules ZEN engine is MIT-licensed with a Rust crate; confirm it fits | Decided at M4: a small evaluator of the same JDM format instead (DECISIONS 370) |
