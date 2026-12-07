# Template plugin

A short list of notes: the smallest plugin that shows every part a plugin
has. Copy it to start a new one. The rules are in
[`docs/PLUGIN_SDK.md`](../../docs/PLUGIN_SDK.md).

```
plugins/_template/
├── Cargo.toml          a cdylib depending on fa-plugin-sdk
├── manifest.toml       identity, permissions (store, log and files), views, summary
├── src/lib.rs          render, action, summary
├── assets/             an example decision table (summary-status.json)
├── tests/basic.json    one scenario: first use, add, finish, summary, delete
└── README.md           this file
```

## Starting a new plugin

```
cp -r plugins/_template plugins/my-plugin
```

Then:

1. In `Cargo.toml`, rename the package (`fa-plugin-my-plugin`), and add
   `"plugins/my-plugin"` to the workspace `members` in the root `Cargo.toml`.
2. In `manifest.toml`, set `id` (`my-plugin`, not `core`), `name`, `family`,
   `archetypes`, `audience`, `scope`, `description`, views and
   `safe_fields`. Ask only for the services you call.
3. Replace the notes code in `src/lib.rs`. Keep one `fa_plugin_sdk::plugin!`
   call.
4. Replace `tests/basic.json` with your own scenarios and delete
   `assets/summary-status.json` unless you use it.

Build and test:

```
cargo build -p fa-plugin-my-plugin --target wasm32-wasip2 --release
cargo run -p fa-cli -- plugin validate plugins/my-plugin
cargo run -p fa-cli -- plugin test plugins/my-plugin
cargo run -p fa-cli -- plugin install plugins/my-plugin --data-dir ./data
```

## Using the decision table

`assets/summary-status.json` is a decision table in the GoRules JSON decision
model (ARCHITECTURE section 3; the engine is confirmed in WP-4.4). To use it,
add `decide` to `services` and `rules` to `decide`, then:

```rust
let status = match decide::rules("summary-status", &json!({ "open": open })) {
    Ok(out) => out["status"].as_str().unwrap_or("attention").to_owned(),
    // Rule 7: every plugin works when decide is unavailable.
    Err(e) if e.is_unavailable() => if open == 0 { "ok" } else { "attention" }.to_owned(),
    Err(e) => return Err(e),
};
```

## Checklist (IMPLEMENTATION_GUIDE section 5)

- [ ] Row in PLUGIN_CATALOG; new event topics added to the event catalogue.
- [ ] Manifest validates; permissions are the minimum needed.
- [ ] `render`, `action`, `summary` implemented; `report` where there is something to report.
- [ ] Every `put`, `publish` and `decide` call labelled with a data class (here `Put::personal()`).
- [ ] Works with `decide` returning `unavailable`.
- [ ] Views read well in Kid and Senior modes, or are hidden there on purpose (`hide_in`).
- [ ] Scenarios cover first use, a normal action, a scheduled event, the summary, and `migrate` once a second version exists.
- [ ] No sensitive values in events, logs or summaries (the summary here gives only a count).
- [ ] `scope` set correctly; household-scoped plugins test two households.
- [ ] Sensitive tasks have a safe public title; slow work uses `pending` and `decide.result`; research shows sources.
- [ ] Yearly figures in a data pack with a source and reviewer header.
