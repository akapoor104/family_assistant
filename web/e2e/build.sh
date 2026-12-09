#!/usr/bin/env bash
# Builds what the end-to-end suite runs: the wasm plugins, the test-only server
# (an example of fa-server, not part of the production binary) and the web app.
# Run from anywhere; the first run is slow, later ones are incremental.
set -euo pipefail
root="$(cd "$(dirname "$0")/../.." && pwd)"
cd "$root"

plugins=(home-maintenance car-care health-coach career-skill-coach event-planner shopper retirement-tax-planner)
args=()
for p in "${plugins[@]}"; do args+=(-p "fa-plugin-$p"); done

echo "== plugins (wasm32-wasip2)"
cargo build --release --target wasm32-wasip2 --target-dir target/e2e-plugins "${args[@]}"

echo "== test-only server"
cargo build -p fa-server --example e2e_server

echo "== web app"
(cd web && npm run build)
