#!/usr/bin/env bash
# Everything a plugin must pass before review (IMPLEMENTATION_GUIDE section 5
# covers the rest by hand): build to WebAssembly, clippy, `fa-cli plugin
# validate`, and the scenario tests in plugins/<id>/tests/.
#
#   scripts/plugin-check.sh               every plugin but _template
#   scripts/plugin-check.sh car-care      one or more ids
#   scripts/plugin-check.sh --template    the template too (CI checks it still builds)
#   BUNDLE=DIR scripts/plugin-check.sh ID also leave an installable copy in DIR
set -euo pipefail
root=$(cd "$(dirname "$0")/.." && pwd)
# shellcheck source=scripts/plugin-lib.sh
. "$root/scripts/plugin-lib.sh"
cd "$root"

ids=()
for a in "$@"; do
    case $a in
        --template) ids+=(_template) ;;
        -h|--help) sed -n '2,10p' "$0"; exit 0 ;;
        *) ids+=("$a") ;;
    esac
done
if [[ ${ids[*]-} == _template ]]; then
    mapfile -t rest < <(plugin_dirs "$root")
    dirs=("$root/plugins/_template" "${rest[@]}")
else
    mapfile -t dirs < <(plugin_dirs "$root" "${ids[@]}")
fi

packages=()
for d in "${dirs[@]}"; do packages+=(-p "$(package_name "$d")"); done

step() { printf '\n== %s\n' "$*"; }
step "build (wasm32-wasip2, release)"
cargo build --release --target wasm32-wasip2 "${packages[@]}"
step "clippy"
cargo clippy --target wasm32-wasip2 "${packages[@]}" -- -D warnings
step "fa-cli"
cargo build -p fa-cli
cli=${CARGO_TARGET_DIR:-$root/target}/debug/fa-cli

failed=()
for d in "${dirs[@]}"; do
    id=$(basename "$d")
    step "$id: validate"
    "$cli" plugin validate "$d" || { failed+=("$id (validate)"); continue; }
    step "$id: scenarios"
    "$cli" plugin test "$d" || failed+=("$id (scenarios)")
done

if [[ -n ${BUNDLE:-} ]]; then
    step "bundle into $BUNDLE"
    bundle_ids=()
    for d in "${dirs[@]}"; do [[ $(basename "$d") == _* ]] || bundle_ids+=("$(basename "$d")"); done
    ((${#bundle_ids[@]})) && "$root/scripts/plugin-bundle.sh" "$BUNDLE" "${bundle_ids[@]}"
fi

echo
if ((${#failed[@]})); then
    echo "FAILED: ${failed[*]}" >&2
    exit 1
fi
echo "all ${#dirs[@]} plugin(s) pass: build, clippy, validate, scenarios"
