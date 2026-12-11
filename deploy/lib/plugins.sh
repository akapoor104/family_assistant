# deploy/fa plugins: list and install plugins on a running server. Installing
# runs inside the server container as the server's own user, so the files get
# the right owner; the server then validates, waits for an admin's approval if
# the version asks for new permissions, migrates and switches (ARCHITECTURE
# section 3). Installing never turns a plugin on for anyone.
# shellcheck shell=bash disable=SC2034  # variables are shared with the other files deploy/fa sources

plugins_usage() {
    cat <<'EOF'
usage: deploy/fa plugins list [--json]
       sudo deploy/fa plugins install [ID ...] [--yes]  from the image: missing and newer ones
       sudo deploy/fa plugins install --from DIR        one version folder built elsewhere
                                                        (plugin.wasm, manifest.toml, assets/)
After installing: an admin approves new permissions in Settings, System, and
turns the plugin on for the family in Settings, Plugins.
EOF
}

cmd_plugins() {
    local sub=${1:-list}
    shift || true
    case $sub in
        list)
            server_running || die "plugins: the server is not running (sudo deploy/fa start)"
            in_server fa-cli plugin list --data-dir /data "$@"
            ;;
        install) plugins_install "$@" ;;
        -h | --help | help) plugins_usage ;;
        *) die "plugins: unknown command $sub (list or install)" ;;
    esac
}

plugins_install() {
    need_root plugins install
    server_running || die "plugins: the server is not running (sudo deploy/fa start)"
    if [[ ${1:-} == --from ]]; then
        plugins_install_from "${2:?plugins install --from DIR}"
        return
    fi
    local ids=() rows a
    for a in "$@"; do
        case $a in
            --yes | -y) FA_YES=true ;;
            -*) die "plugins install: unknown option $a" ;;
            *) ids+=("$a") ;;
        esac
    done
    # Table rows whose image version is not live (missing, or newer than the
    # live one): columns PLUGIN IMAGE LIVE ... NEXT.
    rows=$(in_server fa-cli plugin list --data-dir /data |
        awk 'NR > 1 && (/not installed: deploy\/fa plugins install/ || / in the image: deploy\/fa plugins install/) { print $1, $2 }')
    if ((${#ids[@]})); then
        rows=$(grep -E "^($(IFS='|'; echo "${ids[*]}")) " <<<"$rows" || true)
    fi
    if [[ -z $rows ]]; then
        note "nothing to install: every plugin in the image is installed at its image version"
        return 0
    fi
    local id ver n=0
    # The list comes in on fd 3: stdin stays the terminal for confirm, and
    # docker compose exec (given /dev/null) cannot swallow the remaining rows.
    while read -r -u 3 id ver; do
        [[ -z $id ]] && continue
        confirm "Install $id $ver from the image?" || continue
        if in_server fa-cli plugin install "/app/plugins/$id/$ver" --data-dir /data </dev/null; then
            ops_log "plugins: installed $id $ver from the image"
            n=$((n + 1))
        else
            warn PLUGIN-INSTALL "$id $ver was not installed" "" "" "see the lines above; fa-cli validates before copying"
        fi
    done 3<<<"$rows"
    note "$n plugin version(s) installed. Approve new permissions in Settings, System; turn plugins on in Settings, Plugins."
}

plugins_install_from() {
    local dir=$1
    [[ -f $dir/manifest.toml && -f $dir/plugin.wasm ]] ||
        die "plugins: $dir needs plugin.wasm and manifest.toml (scripts/plugin-bundle.sh makes such a folder)"
    local id ver sum home uid gid stage
    id=$(sed -n 's/^id *= *"\(.*\)"/\1/p' "$dir/manifest.toml" | head -n1)
    ver=$(sed -n 's/^version *= *"\(.*\)"/\1/p' "$dir/manifest.toml" | head -n1)
    [[ $id =~ ^[a-z][a-z0-9-]*$ && $ver =~ ^[0-9A-Za-z.+-]+$ ]] || die "plugins: cannot read id and version from $dir/manifest.toml"
    sum=$(sha256sum "$dir/plugin.wasm" | cut -d' ' -f1)
    note "plugin $id $ver, plugin.wasm sha256 $sum"
    note "Compare that hash with the one from whoever built it before going on."
    confirm "Install $id $ver from $dir?" || return 0
    home=$(setting FA_HOME /srv/family-assistant); uid=$(setting FA_UID 10001); gid=$(setting FA_GID 10001)
    # Staged inside the data folder (the only place the container can read),
    # owned by the server's user, and removed afterwards.
    stage=$home/data/.incoming/$id-$ver-$$
    install -d -m 700 -o "$uid" -g "$gid" "$home/data/.incoming" "$stage"
    cp -r "$dir/." "$stage/"
    chown -R "$uid:$gid" "$stage"; chmod -R go-rwx "$stage"
    local rc=0
    in_server fa-cli plugin install "/data/.incoming/$id-$ver-$$" --data-dir /data || rc=$?
    rm -rf "$stage"
    rmdir "$home/data/.incoming" 2>/dev/null || true
    ((rc == 0)) || die "plugins: $id $ver was not installed (see above)"
    ops_log "plugins: installed $id $ver from $dir (sha256 $sum)"
    note "Approve it in Settings, System if it asks for new permissions."
}
