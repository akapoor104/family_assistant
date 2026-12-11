# deploy/fa update: finds updates for everything a host runs, and applies
# the ones you choose. `check` (the default) only reports; `apply` changes one
# area at a time, each with its way back.
# shellcheck shell=bash disable=SC2034  # variables are shared with the other files deploy/fa sources

UPDATE_AREAS="app,plugins,os,docker,images,models"
DOCKER_PKGS=(docker-ce docker-ce-cli containerd.io docker-buildx-plugin docker-compose-plugin)

update_usage() {
    cat <<'EOF'
usage: sudo deploy/fa update [check]   [--only AREA,...]
       sudo deploy/fa update apply     [--only AREA,...] [--yes] [--image SERVICE=REF ...]

Areas (default: all):
  app       this checkout (git) and the fa-server image: pull, then upgrade.sh
            (backup, build, health check, rollback offered on failure)
  plugins   plugin versions in the image newer than the installed ones
  os        operating system packages (Docker's held back; see docker)
  docker    Docker Engine, Compose and buildx packages
  images    pinned third-party images: cloudflared, caddy, ollama, speech
  models    the local language model and speech model
check reaches the internet (git, apt, image registries) but sends no family
data. apply asks before each area unless --yes.
EOF
}

# Runs git as the checkout's owner, so files never become root's.
git_as_owner() {
    local owner
    owner=$(stat -c %U "$FA_REPO")
    if [[ $EUID -eq 0 && $owner != root ]]; then
        sudo -u "$owner" -H git -C "$FA_REPO" "$@"
    else
        git -C "$FA_REPO" "$@"
    fi
}

# --- app ---------------------------------------------------------------------
update_app() {
    local mode=$1
    heading "App (checkout and image)"
    local branch upstream behind
    branch=$(git_as_owner rev-parse --abbrev-ref HEAD)
    if ! upstream=$(git_as_owner rev-parse --abbrev-ref '@{u}' 2>/dev/null); then
        warn UPD-APP "branch $branch tracks no remote branch" "" "updates cannot be found" "git -C $FA_REPO branch --set-upstream-to=origin/main"
        return
    fi
    if ! git_as_owner fetch --quiet; then
        warn UPD-APP "cannot reach the git remote" "" "" "check the network; git -C $FA_REPO fetch"
        return
    fi
    behind=$(git_as_owner rev-list --count "HEAD..$upstream")
    local stale_image=false created head
    created=$(docker image inspect -f '{{.Created}}' "$IMAGE_REPO:$(setting FA_IMAGE_TAG local)" 2>/dev/null || true)
    head=$(git_as_owner log -1 --format=%cI)
    [[ -n $created && $(date -d "$head" +%s) -gt $(date -d "$created" +%s) ]] && stale_image=true
    if ((behind == 0)) && ! $stale_image; then
        pass UPD-APP "up to date ($branch at $(git_as_owner rev-parse --short HEAD))"
        return
    fi
    if ((behind > 0)); then
        warn UPD-APP "$behind new commit(s) on $upstream" "$(git_as_owner log --format='%h %s' -n 5 "HEAD..$upstream" | tr '\n' ';')" "" "sudo deploy/fa update apply --only app"
    else
        warn UPD-APP "the checkout is newer than the running image" "" "" "sudo deploy/fa update apply --only app"
    fi
    [[ $mode == apply ]] || return 0
    if [[ -n $(git_as_owner status --porcelain --untracked-files=no) ]]; then
        fail UPD-APP "the checkout has local changes" "$(git_as_owner status --short --untracked-files=no | head -n5 | tr '\n' ' ')" "a pull could mix them with new code" "commit or discard them (settings belong in deploy/.env, which git ignores)"
        return
    fi
    confirm "Update the checkout and upgrade the server now? (backup first; about a minute of downtime)" || return 0
    if ((behind > 0)); then
        git_as_owner pull --ff-only || { fail UPD-APP "git pull failed" "" "" "see the message above"; return; }
        ops_log "update: checkout now at $(git_as_owner rev-parse --short HEAD)"
        note "  the checkout changed: running the new deploy scripts for the upgrade"
    fi
    if [[ $(host_kind) == pi ]]; then
        note "  On a Pi this builds the image here (slow; FA_BUILD_JOBS=$(setting FA_BUILD_JOBS 'per CPU'))."
        note "  To cross-build on the home server instead, answer no and follow README section 12."
        confirm "Build on this Pi?" || return 0
    fi
    if "$FA_DEPLOY/upgrade.sh"; then
        ops_log "update: server upgraded to $(setting FA_IMAGE_TAG)"
    else
        fail UPD-APP "upgrade did not finish healthy" "" "" "sudo deploy/fa rollback (restores the backup taken first)"
    fi
}

# --- plugins --------------------------------------------------------------------
update_plugins() {
    local mode=$1
    heading "Plugins"
    if ! server_running; then skip UPD-PLUGINS "server not running"; return; fi
    local out
    out=$(in_server fa-cli plugin list --data-dir /data 2>&1) || { warn UPD-PLUGINS "cannot list plugins" "$(tail -n1 <<<"$out")" "" ""; return; }
    local todo
    todo=$(grep -E 'not installed|in the image: ' <<<"$out" | awk '{print $1}' | tr '\n' ' ' || true)
    if [[ -z $todo ]]; then
        pass UPD-PLUGINS "installed plugins match the image"
        return
    fi
    warn UPD-PLUGINS "plugins to install from the image" "$todo" "" "sudo deploy/fa plugins install"
    [[ $mode == apply ]] || return 0
    # shellcheck disable=SC2086
    cmd_plugins install $todo
}

# --- os and docker ------------------------------------------------------------------
apt_refresh() { [[ ${APT_FRESH:-} == 1 ]] || { apt-get update -qq && APT_FRESH=1; }; }

update_os() {
    local mode=$1
    heading "Operating system packages"
    command -v apt-get >/dev/null || { skip UPD-OS "not an apt system"; return; }
    [[ $EUID -eq 0 ]] || { skip UPD-OS "run with sudo"; return; }
    apt_refresh || { warn UPD-OS "apt-get update failed" "" "" "check the network and /etc/apt/sources.list.d"; return; }
    local list n sec
    list=$(apt-get -s upgrade 2>/dev/null | awk '/^Inst / {print $2}' | grep -vxF -f <(printf '%s\n' "${DOCKER_PKGS[@]}") || true)
    n=$(grep -c . <<<"$list" || true)
    sec=$(apt-get -s upgrade 2>/dev/null | grep '^Inst ' | grep -ci security || true)
    if ((n == 0)); then pass UPD-OS "no package updates"; else
        warn UPD-OS "$n package update(s), $sec from security" "$(head -n8 <<<"$list" | tr '\n' ' ')" "" "sudo deploy/fa update apply --only os"
    fi
    [[ -f /var/run/reboot-required ]] && warn UPD-OS "a reboot is needed for earlier updates" "" "" "reboot at a quiet time"
    [[ $mode == apply && $n -gt 0 ]] || return 0
    confirm "Install $n package update(s) now? (Docker packages are left for --only docker)" || return 0
    apt-mark hold "${DOCKER_PKGS[@]}" >/dev/null 2>&1 || true
    DEBIAN_FRONTEND=noninteractive apt-get upgrade -y || warn UPD-OS "apt-get upgrade reported a problem" "" "" "see the lines above"
    apt-mark unhold "${DOCKER_PKGS[@]}" >/dev/null 2>&1 || true
    ops_log "update: $n OS package(s) upgraded"
    [[ -f /var/run/reboot-required ]] && note "  a reboot is needed; the stack starts again by itself (restart: unless-stopped)"
    return 0
}

update_docker() {
    local mode=$1
    heading "Docker packages"
    command -v apt-get >/dev/null && [[ $EUID -eq 0 ]] || { skip UPD-DOCKER "run with sudo on an apt system"; return; }
    apt_refresh || return 0
    local p inst cand todo=()
    for p in "${DOCKER_PKGS[@]}"; do
        inst=$(dpkg-query -W -f='${Version}' "$p" 2>/dev/null || true)
        cand=$(apt-cache policy "$p" 2>/dev/null | awk '/Candidate:/ {print $2}')
        [[ -n $inst && -n $cand && $cand != "(none)" && $inst != "$cand" ]] && todo+=("$p")
    done
    if ((${#todo[@]} == 0)); then pass UPD-DOCKER "Docker packages up to date ($(docker version --format '{{.Server.Version}}' 2>/dev/null))"; return; fi
    warn UPD-DOCKER "Docker updates" "${todo[*]}" "" "sudo deploy/fa update apply --only docker"
    [[ $mode == apply ]] || return 0
    confirm "Upgrade ${todo[*]}? Docker restarts; the stack is down for about a minute" || return 0
    DEBIAN_FRONTEND=noninteractive apt-get install -y --only-upgrade "${todo[@]}"
    ops_log "update: Docker packages upgraded (${todo[*]})"
    if wait_server; then
        pass UPD-DOCKER "the server is healthy again"
    else
        fail UPD-DOCKER "the server did not come back" "" "" "sudo deploy/fa start; deploy/fa logs"
    fi
}

wait_server() {
    local port
    port=$(setting FA_LOCAL_PORT 8080)
    for _ in $(seq 40); do
        curl -fsS -o /dev/null --max-time 3 "http://127.0.0.1:$port/api/health" && return 0
        sleep 3
    done
    return 1
}

# --- images -------------------------------------------------------------------------
# service -> the deploy/.env setting that overrides its image.
image_setting() {
    case $1 in
        cloudflared) echo FA_CLOUDFLARED_IMAGE ;; caddy) echo FA_CADDY_IMAGE ;;
        ollama) echo FA_OLLAMA_IMAGE ;; speech) echo FA_SPEECH_IMAGE ;;
    esac
}

# Newest version-like tag of a Docker Hub repository with the same suffix as
# the current tag (e.g. -alpine, -rocm). Empty if unknown.
hub_newest_tag() {
    local ref=$1 repo tag suffix
    repo=${ref%%[:@]*}; tag=${ref#*:}; tag=${tag%%@*}
    [[ $repo == */* ]] || repo=library/$repo
    [[ $repo == ghcr.io/* ]] && return 0
    suffix=$(sed -E 's/^v?[0-9.]+//' <<<"$tag")
    curl -fsS --max-time 10 "https://hub.docker.com/v2/repositories/$repo/tags?page_size=100&ordering=last_updated" 2>/dev/null |
        grep -oE '"name":"[^"]+"' | cut -d'"' -f4 |
        grep -E "^v?[0-9]+(\.[0-9]+)+${suffix//./\\.}$" | sort -V | tail -n1
}

update_images() {
    local mode=$1
    heading "Third-party images"
    local svc ref pinned_digest live_digest newest var
    while read -r -u 3 svc ref; do
        [[ -z $svc || $ref == "$IMAGE_REPO"* ]] && continue
        var=$(image_setting "$svc")
        pinned_digest=${ref#*@}; [[ $ref == *@* ]] || pinned_digest=""
        live_digest=$(docker buildx imagetools inspect "${ref%@*}" --format '{{.Manifest.Digest}}' 2>/dev/null || true)
        newest=$(hub_newest_tag "$ref" || true)
        local tag=${ref#*:}; tag=${tag%%@*}
        if [[ -n $newest && $newest != "$tag" ]] && [[ $(printf '%s\n%s\n' "$tag" "$newest" | sort -V | tail -n1) == "$newest" ]]; then
            warn UPD-IMAGE "$svc: newer release $newest" "running ${ref%@*}" "" "read its release notes, then: sudo deploy/fa update apply --only images --image $svc=${ref%%:*}:$newest"
        elif [[ -n $pinned_digest && -n $live_digest && $pinned_digest != "$live_digest" ]]; then
            warn UPD-IMAGE "$svc: the tag ${ref%@*} was rebuilt upstream (usually security fixes)" "pinned $pinned_digest; now $live_digest" "" "sudo deploy/fa update apply --only images"
            [[ $mode == apply ]] && IMAGE_CHANGES+=("$svc=${ref%@*}@$live_digest")
        else
            pass UPD-IMAGE "$svc ${ref%@*}${pinned_digest:+ (pinned)}"
        fi
    done 3< <(dc config 2>/dev/null | awk '
        /^[a-z]/ { in_services = ($0 == "services:") }
        in_services && /^  [A-Za-z0-9_.-]+:$/ { svc = substr($1, 1, length($1) - 1) }
        in_services && /^    image: / { print svc, $2 }')
    [[ $mode == apply ]] || return 0
    local change
    for change in "${IMAGE_CHANGES[@]}"; do
        svc=${change%%=*}; ref=${change#*=}; var=$(image_setting "$svc")
        [[ -n $var ]] || { warn UPD-IMAGE "$svc has no image setting" "" "" ""; continue; }
        confirm "Switch $svc to $ref?" || continue
        local before
        before=$(setting "$var")
        set_setting "$var" "$ref"
        if dc pull "$svc" && dc up -d "$svc" && sleep 5 && [[ $(docker inspect -f '{{.State.Status}}' "$(dc ps -q "$svc")") == running ]]; then
            ops_log "update: $svc image $ref (was ${before:-the compose default})"
            pass UPD-IMAGE "$svc now $ref (undo: set $var=${before} in deploy/.env, then deploy/fa start)"
        else
            set_setting "$var" "$before"
            dc up -d "$svc" || true
            fail UPD-IMAGE "$svc did not start on $ref" "" "switched back" "deploy/fa logs $svc"
        fi
    done
}

# --- models ---------------------------------------------------------------------------
update_models() {
    local mode=$1
    heading "Local AI models"
    local wanted
    wanted=$(setting FA_LOCAL_MODEL)
    if [[ $(setting COMPOSE_PROFILES) != *ai* ]]; then
        if [[ -n $(setting FA_LOCAL_MODEL_URL) ]]; then
            skip UPD-MODELS "the models live on another machine; run  deploy/fa update --only models  there"
        else
            skip UPD-MODELS "local AI is off on this host"
        fi
        return
    fi
    if [[ -z $(dc ps -q --status running ollama 2>/dev/null) ]]; then
        warn UPD-MODELS "the language model server is not running" "" "" "sudo deploy/fa start"
        return
    fi
    note "  installed: $(dc exec -T ollama ollama list 2>/dev/null | awk 'NR>1 {printf "%s (%s) ", $1, $NF}')"
    # Ollama has no "is there a newer build" call. `ollama pull` downloads only
    # the layers that changed, so it is the check and the update in one.
    warn UPD-MODELS "model updates are found by pulling" "${wanted:-FA_LOCAL_MODEL empty}" "a re-pull downloads only what changed upstream" "sudo deploy/fa update apply --only models"
    [[ $mode == apply ]] || return 0
    confirm "Pull $wanted and the speech model again now?" || return 0
    cmd_ai update
}

cmd_update() {
    local mode=check only=$UPDATE_AREAS
    IMAGE_CHANGES=()
    while (($#)); do
        case $1 in
            check | apply) mode=$1 ;;
            --only) only=$2; shift ;;
            --yes | -y) FA_YES=true ;;
            --image) IMAGE_CHANGES+=("$2"); shift ;;
            -h | --help) update_usage; return 0 ;;
            *) die "update: unknown argument $1 (see deploy/fa update --help)" ;;
        esac
        shift
    done
    [[ $mode == apply ]] && need_root update apply
    ops_log "update $mode --only $only"
    local area
    for area in ${only//,/ }; do
        case $area in
            app) update_app "$mode" ;; plugins) update_plugins "$mode" ;; os) update_os "$mode" ;;
            docker) update_docker "$mode" ;; images) update_images "$mode" ;; models) update_models "$mode" ;;
            *) die "update: unknown area $area ($UPDATE_AREAS)" ;;
        esac
    done
    summary
    [[ $mode == check ]] && ((N_WARN + N_FAIL)) && note "Apply with:  sudo deploy/fa update apply [--only AREA]"
    ((N_FAIL == 0))
}
