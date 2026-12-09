# Plugin author cheat sheet

Guide: [PLUGIN_DEVELOPMENT.md](../PLUGIN_DEVELOPMENT.md). Contract:
[PLUGIN_SDK.md](../PLUGIN_SDK.md). Checklist: IMPLEMENTATION_GUIDE §5.

## Start, build, check

```sh
scripts/new-plugin.sh pet-care "Pet care"   # copy of _template, renamed, in the workspace
scripts/plugin-check.sh pet-care            # build wasm, clippy, validate, scenarios
scripts/plugin-check.sh                     # every plugin (what CI runs)
BUNDLE=~/bundle scripts/plugin-check.sh pet-care   # + an installable copy in ~/bundle
```

One step at a time:

```sh
cargo build -p fa-plugin-pet-care --target wasm32-wasip2 --release
cargo run -p fa-cli -- plugin validate plugins/pet-care
cargo run -p fa-cli -- plugin test plugins/pet-care
```

## Manifest essentials (`manifest.toml`)

```toml
id = "pet-care"            # lower-case, hyphens; never "core"
contract = "0.1"
version = "0.1.0"          # raise it for every change you ship: same version + new code is refused
scope = "household"        # or "member"
[permissions]
services = ["store", "tasks"]   # only what you call
data_class_max = "personal"     # "sensitive" for money or health
```

## In code

```rust
// Label everything (rule 5); money and health use the sensitive form.
store::put("pets", &id, &body, Put::personal())?;
let open = store::query("pets", &Filter::new().eq("done", false).limit(1000))?.len();
// Work when the AI is unavailable (rule 7).
let status = match decide::rules("summary-status", &json!({ "open": open })) {
    Ok(out) => out["status"].as_str().unwrap_or("attention").to_owned(),
    Err(e) if e.is_unavailable() => if open == 0 { "ok" } else { "attention" }.to_owned(),
    Err(e) => return Err(e),
};
// Time only from cx.now (rule 3): no files, network or clock of your own.
```

## Scenario test (`tests/*.json`), the shape

```json
{ "name": "first use, then add",
  "ctx": { "viewer": "m_parent1", "subject": "m_parent1", "now": "2027-01-04T08:15:00-08:00", "timezone": "America/Los_Angeles" },
  "steps": [
    { "call": "render", "view": "home",
      "expect": { "contains": [ { "type": "empty", "title": "No pets yet" } ] } },
    { "call": "action", "name": "add_pet", "payload": { "name": "Rex" },
      "expect": { "result": { "ok": true },
                  "records": [ { "collection": "pets", "data_class": "personal" } ] } },
    { "call": "summary", "expect": { "result": { "status": "ok" } } }
  ] }
```

Cover: first use, a normal action, a scheduled event, the summary, two
households (household scope), and an upgrade through `migrate` once a second
version exists. Copy real step shapes from `plugins/_template/tests/basic.json`.

## Ship

```sh
scripts/plugin-check.sh pet-care && cargo fmt --all
# PR: plugin folder + PLUGIN_CATALOG row + DECISIONS entries; nothing in wit/ or schemas/
# after merge, on the host:
sudo deploy/fa update apply --only app     # new image carries the plugin
sudo deploy/fa plugins install pet-care    # then approve in Settings, System
```

Hot fix without a new image: `BUNDLE=out scripts/plugin-check.sh pet-care`,
copy `out/pet-care/0.1.1/` to the host, `sudo deploy/fa plugins install --from DIR`.

## Never

Sensitive values in events, logs, summaries or task titles · a provider SDK or
HTTP call to a model · a consent check in the plugin · a tax or limit figure
typed from memory (data pack with source and reviewer) · editing `wit/` or
`schemas/` (report the need instead).
