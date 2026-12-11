#!/usr/bin/env bash
# Starts a new plugin from plugins/_template (CLAUDE.md, IMPLEMENTATION_GUIDE
# section 5): copies the folder, renames the crate, sets the manifest's id,
# name and version, and adds it to the workspace. Then follow
# docs/PLUGIN_DEVELOPMENT.md.
#
#   scripts/new-plugin.sh pet-care "Pet care"
#   scripts/new-plugin.sh --dry-run pet-care "Pet care"   say what would change
set -euo pipefail
root=$(cd "$(dirname "$0")/.." && pwd)
cd "$root"

dry=false
[[ ${1:-} == --dry-run ]] && { dry=true; shift; }
id=${1:-}
name=${2:-}
usage() { echo "usage: scripts/new-plugin.sh [--dry-run] ID \"Display name\"" >&2; exit 2; }
[[ -n $id && -n $name ]] || usage

# Ids are lower-case words joined by hyphens (schemas/common.schema.json).
[[ $id =~ ^[a-z][a-z0-9]*(-[a-z0-9]+)*$ && ${#id} -le 40 ]] \
    || { echo "error: id '$id' must be lower-case letters, digits and single hyphens, starting with a letter, at most 40 characters" >&2; exit 1; }
[[ $id != core && $id != template ]] || { echo "error: '$id' is reserved" >&2; exit 1; }
[[ ! -e plugins/$id ]] || { echo "error: plugins/$id already exists" >&2; exit 1; }
name_re="^[A-Za-z0-9][A-Za-z0-9 ().,'-]{0,59}$"
[[ $name =~ $name_re ]] || { echo "error: the name may use letters, digits, spaces and ( ) . , ' - only, at most 60 characters" >&2; exit 1; }
grep -q "\"plugins/$id\"" Cargo.toml && { echo "error: plugins/$id is already a workspace member" >&2; exit 1; }

if $dry; then
    echo "would create plugins/$id from plugins/_template"
    echo "would rename the crate to fa-plugin-$id and set id=\"$id\", name=\"$name\", version=\"0.1.0\""
    echo "would add \"plugins/$id\" to the workspace members in Cargo.toml"
    exit 0
fi

cp -r plugins/_template "plugins/$id"
sed -i "s/^name = \"fa-plugin-template\"/name = \"fa-plugin-$id\"/; s/^description = .*/description = \"$name plugin.\"/" "plugins/$id/Cargo.toml"
# Only the top-level fields, before the first [section].
sed -i "1,/^\[/{s/^id *= *\"template\"/id          = \"$id\"/; s/^name *= *\".*\"/name        = \"$name\"/; s/^version *= *\".*\"/version     = \"0.1.0\"/}" "plugins/$id/manifest.toml"
sed -i "1s/.*/# $name/" "plugins/$id/README.md"

# Add after the last plugins/ member, keeping the list's order.
last=$(grep -n '^    "plugins/' Cargo.toml | tail -n1 | cut -d: -f1)
sed -i "${last}a\\    \"plugins/$id\"," Cargo.toml
# Records the new package in Cargo.lock (no dependency changes),
# so --locked builds such as the image's keep working. Versions stay locked.
cargo metadata --format-version 1 >/dev/null

cat <<EOF
created plugins/$id (crate fa-plugin-$id, manifest id "$id")

Next (docs/PLUGIN_DEVELOPMENT.md):
  1. edit plugins/$id/manifest.toml: family, archetypes, audience, scope, description,
     views, safe_fields, and the smallest permissions you need
  2. replace the notes code in plugins/$id/src/lib.rs and tests/basic.json
  3. add its row to docs/PLUGIN_CATALOG.md (and any new event topics)
  4. scripts/plugin-check.sh $id
EOF
