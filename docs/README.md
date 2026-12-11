# Documentation: start here

Find your role, read its guide, keep its cheat sheet open. Each guide is a
short reading path into the reference documents below, plus that role's
checklist; the cheat sheet is one page of commands with examples.

| You are… | You look after… | Guide | Cheat sheet |
|---|---|---|---|
| **Operator** (family admin, infrastructure) | Installing, checking, updating, backing up and fixing a host | [roles/operator.md](roles/operator.md) | [cheatsheets/operator.md](cheatsheets/operator.md) |
| **Architecture reviewer** | The shape of the system, its contract and its limits | [roles/architecture.md](roles/architecture.md) | [cheatsheets/architecture.md](cheatsheets/architecture.md) |
| **Security and privacy reviewer** | Data classes, consent, keys, exposure, accepted risks | [roles/security.md](roles/security.md) | [cheatsheets/security.md](cheatsheets/security.md) |
| **Plugin author** | A plugin from first copy to the family's screens | [PLUGIN_DEVELOPMENT.md](PLUGIN_DEVELOPMENT.md) | [cheatsheets/plugin-author.md](cheatsheets/plugin-author.md) |
| **Core developer** | The Rust crates, the web app, CI | [roles/developer.md](roles/developer.md) | [cheatsheets/developer.md](cheatsheets/developer.md) |
| **Release and QA** | Test layers, acceptance, shipping an upgrade | [roles/release.md](roles/release.md) | [cheatsheets/release.md](cheatsheets/release.md) |

**Running a host for the first time?** [operations/GETTING_STARTED.md](operations/GETTING_STARTED.md)
picks the host (desktop, Raspberry Pi 5, cloud VM or a local trial) and gets
you from nothing to a family member signing in.

## Reference documents

| Document | What it covers | Read by |
|---|---|---|
| [DESIGN_SPEC.md](DESIGN_SPEC.md) | Who uses it, what it must do, roles, consent, login, acceptance scenarios | everyone, once |
| [ARCHITECTURE.md](ARCHITECTURE.md) | Components, data flows, plugin runtime, decision ladder, security, hosting | architecture, security, developers |
| [PLUGIN_SDK.md](PLUGIN_SDK.md) | The plugin contract: manifest, exports, host services, screens | plugin authors, architecture |
| [PLUGIN_CATALOG.md](PLUGIN_CATALOG.md) | Plugin families, the first eight plugins, later waves, shared events | plugin authors |
| [DATA_FORMATS.md](DATA_FORMATS.md) | Summary files, event envelope, records, tasks (frozen) | plugin authors, security |
| [ROADMAP.md](ROADMAP.md) | Milestones and hosting phases | everyone |
| [IMPLEMENTATION_GUIDE.md](IMPLEMENTATION_GUIDE.md) | Work packages, model tiers, the plugin checklist | developers, plugin authors |
| [DECISIONS.md](DECISIONS.md) | Every decision with its reason, and the open items | reviewers |
| [../deploy/README.md](../deploy/README.md) | Deployment reference: every step in detail, by topic | operators |
| [operations/MAINTENANCE.md](operations/MAINTENANCE.md) | What to do daily, weekly, monthly, yearly, and how updates work | operators |
| [operations/TROUBLESHOOTING.md](operations/TROUBLESHOOTING.md) | Every `deploy/fa doctor` check id, what it means and the fix | operators |
| [operations/VERIFICATION.md](operations/VERIFICATION.md) | What CI proves, and the checklist of what only you can verify on real machines | operators, release |
| [../CLAUDE.md](../CLAUDE.md) | The ten hard rules and the commands, for anyone (or any model) changing code | developers, plugin authors |

## The ten hard rules, in one line each

Full text in [CLAUDE.md](../CLAUDE.md). Every role's checklist refers to these.

1. Contract files (`wit/`, `schemas/`, `DATA_FORMATS.md`) are frozen.
2. Stay in your package.
3. Plugins use host services only.
4. Consent is decided in `fa-server` only.
5. Every record, event and `decide` call is labelled `public`, `personal` or `sensitive`.
6. Sensitive data stays local.
7. All AI calls go through `fa-gateway`.
8. Everything is opt-in.
9. No new infrastructure without a decision entry.
10. Yearly figures come from reviewed data packs, never from memory.
