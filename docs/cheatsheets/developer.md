# Developer cheat sheet

Guide: [roles/developer.md](../roles/developer.md). Rules: [CLAUDE.md](../../CLAUDE.md).

## Build and check

```sh
scripts/check.sh                                   # fmt --check, clippy -D warnings, tests (as CI)
cargo test -p fa-gateway                           # one crate
cargo test -p fa-cli plugin_list                   # tests matching a name
CARGO_INCREMENTAL=0 cargo build --workspace        # lighter on disk
cd web && npm ci && npm run check && npm test      # web app
cd web && npm run e2e:build && npm run e2e         # browser suite
scripts/plugin-check.sh                            # every plugin
scripts/check-docs.sh                              # links and anchors in docs
```

## Run locally

```sh
head -c 32 /dev/urandom > /tmp/fa.key && chmod 600 /tmp/fa.key
FA_PUBLIC_URL=http://localhost:8080 FA_MASTER_KEY_FILE=/tmp/fa.key \
  FA_ADMIN_EMAIL=you@example.org cargo run -p fa-server
# or the whole stack in Docker, this machine only:
sudo deploy/fa init desktop --local && sudo deploy/fa start
```

## The image and deploy scripts

```sh
docker build -f deploy/Dockerfile -t family-assistant/fa-server:local .   # includes /app/plugins
deploy/smoke-test.sh                               # build + start + health (needs Docker)
docker compose -f deploy/compose.yaml --env-file deploy/.env.example config -q   # no daemon needed
bash -n deploy/fa deploy/lib/*.sh                  # syntax; shellcheck runs in CI
scripts/pin-images.sh --check                      # third-party pins still match their tags
scripts/pin-images.sh                              # re-pin after changing a tag in compose*.yaml
```

## fa-cli, from a checkout

```sh
cargo run -p fa-cli -- --help
cargo run -p fa-cli -- plugin validate plugins/car-care
cargo run -p fa-cli -- plugin list --data-dir ./data --key-file /tmp/fa.key --bundle /path/to/bundle
FA_LOCAL_MODEL_URL=http://localhost:11434/v1 FA_LOCAL_MODEL=llama3.2 cargo run -p fa-cli -- ai check
```

## Recording a decision

Add a row to the package's section in `docs/DECISIONS.md`:

```
| 936 | What was decided, specifically | Why, and what it rules out |
```

Unresolved? Add it to **Open items** with "Needed by". Contract change?
"Contract change: …" in Open items; never edit `wit/` or `schemas/` in passing.

## Commit and PR

Branch from `main`; one package per PR; message names the WP id; end with the
co-author line the repository uses; open as draft until CI is green.
