# Family Assistant

A self-hosted, web-based assistant for one family, spanning kids, parents and grandparents. A small Rust core hosts hot-swappable WebAssembly plugins (planners, coaches, advisors, trackers, schedulers, shoppers, recommenders, monitors, reporters) behind one uniform way to enter data, see results, get reminders and review progress.

**Status:** milestones M0 to M8 are built and merged: the core, the first eight plugins, the decision ladder, reviews and polish, and deployment on a home server, a Raspberry Pi and a cloud VM. Further plugin waves (W2+) come one at a time. See [docs/ROADMAP.md](docs/ROADMAP.md).

## Start here

| You want to… | Read |
|---|---|
| Run it for a family (desktop, Raspberry Pi 5, cloud VM, or a local trial) | [docs/operations/GETTING_STARTED.md](docs/operations/GETTING_STARTED.md), then `sudo deploy/fa doctor` |
| Review it (architecture, security and privacy, release) or develop it | [docs/README.md](docs/README.md): a guide and a one-page cheat sheet per role |
| Write a plugin | [docs/PLUGIN_DEVELOPMENT.md](docs/PLUGIN_DEVELOPMENT.md); `scripts/new-plugin.sh my-plugin "My plugin"` |

## Principles

1. **Opt-in everything.** Every plugin is off by default. A family with no pet, carpool or screen-time need never sees those features.
2. **Private by default.** Members own their data and choose what others see: nothing, a summary, or everything.
3. **Sensitive data stays home.** Financial and health data never leaves the home server, and speech is transcribed there. Cloud AI is used only for general research.
4. **Cheap to run.** Rules first, local model second, cloud AI last, under a hard monthly cap ($20 by default).
5. **Simple flows.** One contract between core and plugins, one event bus, one intake box, one screen vocabulary.
6. **Swappable.** A plugin is one `.wasm` file plus a manifest. Install, upgrade or roll back without restarting.

## Documents

| Document | What it covers |
|---|---|
| [docs/DESIGN_SPEC.md](docs/DESIGN_SPEC.md) | Who uses it, what it must do, roles, consent, login, notifications, interface modes |
| [docs/ARCHITECTURE.md](docs/ARCHITECTURE.md) | Components, data flows, plugin runtime, decision ladder, security, hosting, backup |
| [docs/PLUGIN_SDK.md](docs/PLUGIN_SDK.md) | The plugin contract: manifest, exports, host services, screen schema, archetypes |
| [docs/PLUGIN_CATALOG.md](docs/PLUGIN_CATALOG.md) | Plugin families, the first eight plugins, later waves, shared events |
| [docs/DATA_FORMATS.md](docs/DATA_FORMATS.md) | Summary files (financial, health), event envelope, records, tasks |
| [docs/ROADMAP.md](docs/ROADMAP.md) | Milestones and hosting phases |
| [docs/IMPLEMENTATION_GUIDE.md](docs/IMPLEMENTATION_GUIDE.md) | Work packages sized for Claude Code subagents, with model suggestions |
| [docs/DECISIONS.md](docs/DECISIONS.md) | Decisions agreed during design, and open items |
| [docs/operations/](docs/operations/GETTING_STARTED.md) | Getting started, maintenance and troubleshooting for operators |
| [docs/roles/](docs/README.md), [docs/cheatsheets/](docs/README.md) | Guides and one-page cheat sheets by role |
| [CLAUDE.md](CLAUDE.md) | Standing rules for anyone (or any model) implementing this |

## Layout

```
family_assistant/
├── Cargo.toml              Rust workspace
├── wit/                    plugin contract (frozen; see CLAUDE.md)
├── schemas/                JSON Schemas: manifest, view, event, summary files
├── crates/
│   ├── fa-core/            shared types: ids, roles, consent, events, data classes
│   ├── fa-store/           SQLite, migrations, record store, encryption, audit log
│   ├── fa-host/            WebAssembly runtime, plugin registry, hot-swap, host services
│   ├── fa-bus/             event bus, scheduler, tasks
│   ├── fa-gateway/         decision ladder: rules, local model, Jev, cloud LLMs, budget, privacy guard
│   ├── fa-notify/          in-app inbox, email, web push, Google Calendar and Tasks
│   ├── fa-intake/          shared text and voice intake router
│   ├── fa-server/          HTTP API, Google login, sessions, serves the web app (the binary)
│   ├── fa-plugin-sdk/      what plugin authors import
│   └── fa-cli/             admin tool: backup, restore, plugin install, validate, list; AI check
├── plugins/
│   ├── _template/          copy this to start a plugin
│   └── <plugin-id>/        one folder per plugin
├── web/                    SvelteKit app (PWA)
├── deploy/                 Dockerfile, Compose files, `fa` (init, doctor, update, ...)
├── scripts/                CI checks, plugin scripts, image pins, docs link check
└── docs/
```

## The family this is first built for

Two households: two parents (mid 50s) with one child (10, turning 11 in January 2027), and two grandparents (late 70s to mid 80s) in a separate home. English only. Home server: a Framework Desktop (Ryzen AI Max+ 395, 128 GB) running Ubuntu, which also runs the local language and speech models.
