# Shared by the plugin scripts in scripts/. Source it; it defines functions only.
# shellcheck shell=bash

# The value of a top-level `key = "value"` line in a manifest.toml (before the
# first [section]).
manifest_field() {
    awk -v key="$2" '
        /^[[:space:]]*\[/ { exit }
        $0 ~ "^[[:space:]]*" key "[[:space:]]*=" {
            sub(/^[^=]*=[[:space:]]*"/, ""); sub(/".*$/, ""); print; exit
        }' "$1"
}

# The Cargo package name in a plugin folder's Cargo.toml.
package_name() {
    sed -n 's/^name *= *"\(.*\)"/\1/p' "$1/Cargo.toml" | head -n1
}

# Plugin folders under plugins/: all but those starting with _ (the template),
# or the ids given.
plugin_dirs() {
    local root=$1; shift
    if (($#)); then
        local id
        for id in "$@"; do
            [[ -d $root/plugins/$id ]] || { echo "no plugin folder plugins/$id" >&2; return 1; }
            echo "$root/plugins/$id"
        done
    else
        local d
        for d in "$root"/plugins/*/; do
            d=${d%/}
            [[ $(basename "$d") == _* ]] && continue
            [[ -f $d/manifest.toml ]] && echo "$d"
        done
    fi
}
