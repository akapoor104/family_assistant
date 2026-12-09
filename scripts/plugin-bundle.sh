#!/usr/bin/env bash
# Builds plugins and lays them out ready to install, with an index.
#
#   scripts/plugin-bundle.sh OUT [ID ...]    every plugin but _template, or the ids given
#
# OUT/<id>/<version>/{plugin.wasm, manifest.toml, assets/} and OUT/index.json:
#   {"plugins":[{"id","version","name","contract","sha256"}]}
# The Dockerfile runs this to put the plugins in the image at /app/plugins;
# `deploy/fa plugins install --from OUT/<id>/<version>` installs one by hand.
# Needs the wasm32-wasip2 target (rust-toolchain.toml lists it).
set -euo pipefail
root=$(cd "$(dirname "$0")/.." && pwd)
# shellcheck source=scripts/plugin-lib.sh
. "$root/scripts/plugin-lib.sh"

out=${1:?usage: scripts/plugin-bundle.sh OUT [ID ...]}
shift
mkdir -p "$out"
out=$(cd "$out" && pwd)
target_dir=${CARGO_TARGET_DIR:-$root/target}

mapfile -t dirs < <(plugin_dirs "$root" "$@")
((${#dirs[@]})) || { echo "no plugins found" >&2; exit 1; }

packages=()
for d in "${dirs[@]}"; do packages+=(-p "$(package_name "$d")"); done
echo "building ${#dirs[@]} plugin(s) for wasm32-wasip2 ..."
(cd "$root" && cargo build --release --locked --target wasm32-wasip2 "${packages[@]}")

entries=()
for d in "${dirs[@]}"; do
    m=$d/manifest.toml
    id=$(manifest_field "$m" id)
    version=$(manifest_field "$m" version)
    name=$(manifest_field "$m" name)
    contract=$(manifest_field "$m" contract)
    [[ -n $id && -n $version ]] || { echo "$m: no id or version" >&2; exit 1; }
    wasm=$target_dir/wasm32-wasip2/release/$(package_name "$d" | tr - _).wasm
    [[ -f $wasm ]] || { echo "not built: $wasm" >&2; exit 1; }
    dest=$out/$id/$version
    rm -rf "$dest"
    mkdir -p "$dest"
    cp "$wasm" "$dest/plugin.wasm"
    cp "$m" "$dest/manifest.toml"
    [[ -d $d/assets ]] && cp -r "$d/assets" "$dest/assets"
    sum=$(sha256sum "$dest/plugin.wasm" | cut -d' ' -f1)
    # Names and ids are plain text from our own manifests; escape quotes anyway.
    esc() { printf '%s' "$1" | sed 's/\\/\\\\/g; s/"/\\"/g'; }
    entries+=("{\"id\":\"$(esc "$id")\",\"version\":\"$(esc "$version")\",\"name\":\"$(esc "$name")\",\"contract\":\"$(esc "$contract")\",\"sha256\":\"$sum\"}")
    echo "  $id $version"
done

{
    printf '{"plugins":[\n'
    for i in "${!entries[@]}"; do
        sep=,; ((i == ${#entries[@]} - 1)) && sep=
        printf '  %s%s\n' "${entries[$i]}" "$sep"
    done
    printf ']}\n'
} >"$out/index.json"
echo "bundle in $out (index.json lists ${#entries[@]})"
