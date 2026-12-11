# Architecture reviewer guide

You judge whether a change fits the shape of the system and keeps its
promises: one process, one database, plugins as data behind one contract.
Cheat sheet: [cheatsheets/architecture.md](../cheatsheets/architecture.md).

## The system in five sentences

1. One Rust binary (`fa-server`) with one SQLite file serves a SvelteKit web
   app and hosts WebAssembly plugins ([ARCHITECTURE §1–§2](../ARCHITECTURE.md#1-shape-of-the-system)).
2. Plugins are sandboxed components that describe screens as data and reach
   the world only through host services ([§3–§4](../ARCHITECTURE.md#3-the-plugin-runtime), [PLUGIN_SDK](../PLUGIN_SDK.md)).
3. Every read of plugin data passes one consent decision in `fa-server`
   ([§6](../ARCHITECTURE.md#6-consent-enforcement)).
4. Every AI call passes the decision ladder in `fa-gateway`: rules, local
   model, Jev, cloud, with a privacy guard and a budget ([§7](../ARCHITECTURE.md#7-the-decision-ladder-fa-gateway)).
5. The same image runs on a desktop, a Raspberry Pi or a VM; a backup moves
   the family between them ([§10](../ARCHITECTURE.md#10-hosting-phases), [ROADMAP](../ROADMAP.md)).

## Reading path

| Order | Read | For |
|---|---|---|
| 1 | [DESIGN_SPEC §1, §4, §5, §9](../DESIGN_SPEC.md) | What it must do, and must not |
| 2 | [ARCHITECTURE](../ARCHITECTURE.md), all; §5 data flows twice | The shape |
| 3 | [PLUGIN_SDK §1–§5](../PLUGIN_SDK.md) and `wit/` | The contract |
| 4 | [DATA_FORMATS](../DATA_FORMATS.md) | Records, events, summary files |
| 5 | [DECISIONS](../DECISIONS.md): skim the headings, then the open "Contract change" items | Where the design moved, and what is pending |

## Map: crates and what they own

| Crate | Owns | Must not |
|---|---|---|
| `fa-core` | Ids, roles, consent levels, data classes, event envelope | depend on anything but serde |
| `fa-contract` | Embedded schemas and WIT, validators, typed manifest | read files at run time |
| `fa-store` | SQLite, migrations, records, encryption, audit | know about HTTP |
| `fa-host` | Wasmtime runtime, registry, hot-swap, host services | decide consent |
| `fa-bus` | Events, scheduler, tasks | call models |
| `fa-gateway` | Decision ladder, privacy guard, budget, adapters | be bypassed (rule 7) |
| `fa-notify`, `fa-google` | Inbox, email, push, Calendar, Tasks, Drive | send sensitive titles |
| `fa-intake` | Text and voice routing | transcribe outside the house |
| `fa-server` | HTTP API, sessions, **consent**, the binary | — |
| `fa-cli` | Admin tool: setup, backup, restore, plugins, checks | run as a server |
| `fa-plugin-sdk` | What plugins import | — |

## Constraints to hold every change to

The ten hard rules ([docs/README](../README.md#the-ten-hard-rules-in-one-line-each)),
especially: frozen contract (1), no new infrastructure without a decision (9),
one consent point (4), one AI path (7). "Prefer the simpler design, the
stricter data class and the smaller change" (CLAUDE.md).

## Review checklist

- [ ] Does it change `wit/`, `schemas/` or `DATA_FORMATS.md`? Then it is a
      contract change: its own pull request, a DECISIONS entry, a contract
      version note.
- [ ] Does it add a process, port, service, queue or cache? Rule 9: a
      decision entry with the reason (example: Caddy, DECISIONS 902).
- [ ] Does any new path reach plugin data without `fa-server`'s consent check?
- [ ] Does any new code call a model service outside `fa-gateway`?
      (`fa-cli ai check` uses the gateway's adapters only to list models:
      DECISIONS 923.)
- [ ] Does it stay inside the package it claims (IMPLEMENTATION_GUIDE §4)?
- [ ] Does a plugin still work when `decide` answers `unavailable`?
- [ ] Is every deviation from the documents recorded in DECISIONS?

## Pending architecture work

The open "Contract change" items in [DECISIONS](../DECISIONS.md#open-items):
a member-listing host service, a manifest `category`, member `generation`,
API routes added since 0.1 not yet in `api.openapi.yaml`, a hub `Display`
viewer, unreviewed data packs marked by the host. Each names the plugin or
package waiting on it.
