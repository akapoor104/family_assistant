# Plugin development: from idea to the family's screens

The whole path for a new plugin or a new version of one. The contract is
[PLUGIN_SDK.md](PLUGIN_SDK.md); the rules are [CLAUDE.md](../CLAUDE.md); the
checklist is [IMPLEMENTATION_GUIDE.md §5](IMPLEMENTATION_GUIDE.md#5-checklist-for-every-plugin-package).
Commands on one page: [cheatsheets/plugin-author.md](cheatsheets/plugin-author.md).

## 0. Before writing code

1. **Pick it from the catalogue.** Wave 2 and 3 plugins are in
   [PLUGIN_CATALOG.md](PLUGIN_CATALOG.md); a new idea gets a catalogue row
   first (family, archetypes, audience, scope, data class, events).
2. **Read one plugin of the same shape.** `home-maintenance` is the reference
   for schedulers and trackers; `health-coach` for sensitive data and Kid and
   Senior modes; `shopper` for research; `retirement-tax-planner` for data
   packs and local arithmetic.
3. **Check the contract covers it.** If the plugin needs a host service,
   event topic or screen component that does not exist, stop: write it as a
   contract change request in [DECISIONS.md](DECISIONS.md) (Open items). The
   files `wit/`, `schemas/` and `DATA_FORMATS.md` are frozen (rule 1); the
   change is made on its own, then the plugin.

## 1. Start

```sh
scripts/new-plugin.sh pet-care "Pet care"
```

Copies `plugins/_template` to `plugins/pet-care`, renames the crate
`fa-plugin-pet-care`, sets the manifest's `id`, `name` and `version = "0.1.0"`,
adds it to the workspace and to `Cargo.lock`. Then edit:

| File | What to set |
|---|---|
| `manifest.toml` | `family`, `archetypes`, `audience`, `scope`, `description`, `views`, `safe_fields`, and **the fewest** `services` and the lowest `data_class_max` that work |
| `src/lib.rs` | `render`, `action`, `summary`, and `report` / `handle-event` / `migrate` when needed; one `fa_plugin_sdk::plugin!` |
| `tests/*.json` | Scenarios (below); delete the notes scenario |
| `assets/` | Decision tables and data packs only; delete `summary-status.json` if unused |
| `README.md` | What it does, for the next author |

## 2. The rules as they apply to a plugin

| Rule | In practice |
|---|---|
| 3 Host services only | No `std::fs`, network, `SystemTime`; time from `cx.now`; other plugins only through `peer.summary` |
| 4 No consent code | Never check who may see what; the server decides before your code runs |
| 5 Label data | Every `store::put`, `bus::publish`, `decide` call says `public`, `personal` or `sensitive`; money and health are `sensitive` |
| 6 Sensitive stays local | No sensitive value in event payloads, logs, summary cards or task titles; sensitive tasks get a safe public title |
| 7 AI through the gateway | `decide` only, and a useful answer when it returns `unavailable` |
| 8 Opt-in | Nothing runs until the family turns it on; do not assume any other plugin is on |
| 10 Figures from data packs | A limit, rate or interval that changes yearly lives in `assets/*.json` with `source`, `reviewed_by`, `reviewed_on`; refuse to use an unreviewed pack |

## 3. Test

```sh
scripts/plugin-check.sh pet-care
```

Builds to `wasm32-wasip2`, runs clippy, `fa-cli plugin validate` (manifest,
component, every view in every mode, the summary, asset files) and the
scenarios in `tests/`. CI runs the same script for every plugin.

Scenarios run against an in-memory host, without a server. Cover at least:
first use; a normal action; a scheduled event (`handle-event`); the summary;
two households with separate data when `scope = "household"`; and, from the
second version on, an upgrade through `migrate`. Shape and examples:
`plugins/_template/tests/basic.json` and the reference plugins' `tests/`.

## 4. Review and merge

One pull request with: the plugin folder, its catalogue row (and new event
topics), DECISIONS entries for choices the documents leave open, and nothing
in `wit/`, `schemas/` or other packages. The reviewer goes through
[IMPLEMENTATION_GUIDE §5](IMPLEMENTATION_GUIDE.md#5-checklist-for-every-plugin-package)
and the [security checklist](roles/security.md#reviewing-a-change).
A data pack needs a named human reviewer before the plugin is turned on.

## 5. Deploy

Merged plugins ship inside the server image (`/app/plugins`, listed in
`index.json`). On a host:

```sh
sudo deploy/fa update apply --only app      # new image
deploy/fa plugins list                      # shows pet-care as "not installed"
sudo deploy/fa plugins install pet-care
```

Then an admin approves its permissions (Settings, System) and makes it
available (Settings, Plugins). Members turn it on for themselves.

**Without a new image** (a fix to one plugin, or a plugin not in this
repository): build an installable folder and install it by hand.

```sh
BUNDLE=out scripts/plugin-check.sh pet-care     # out/pet-care/<version>/
scp -r out/pet-care/0.1.1 host:/tmp/
sudo deploy/fa plugins install --from /tmp/0.1.1   # prints the wasm hash to compare
```

## 6. New versions, upgrade and rollback

- **Raise `version`** for every change you ship. The server refuses a version
  it has seen with different code.
- **New permissions** (a service or a higher data class) make the version
  wait for an admin's approval; the old one keeps running.
- **Changed record shapes** go through `migrate(from_version)`. The host
  snapshots the plugin's records first; if `migrate` fails, the old version
  stays live.
- **Rollback** (Settings, System) restores the snapshot; records saved after
  the upgrade are lost, and the admin is told how many first.

## 7. When the contract is not enough

Write the request in DECISIONS (Open items: "Contract change: ..."), with the
plugin that needs it and a workaround if there is one. Several plugins have
done this already (look for "Contract change" there); some are still waiting,
for example a host service that lists the household's members.
