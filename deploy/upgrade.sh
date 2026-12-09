#!/usr/bin/env bash
# Upgrades the fa-server container to a new image, and rolls back when it does
# not come up healthy (deploy/README.md section 8). Run it with sudo, from a
# checkout that already holds the new version.
#
#   sudo deploy/upgrade.sh [NEWTAG]   # back up, build NEWTAG (default: today's date and time), start, check health;
#                                     # an image already tagged NEWTAG (loaded from a file) is used without building
#   sudo deploy/upgrade.sh rollback   # previous image + restore of the backup taken by the last upgrade
#   sudo deploy/upgrade.sh status     # what the last upgrade recorded
#
# Database migrations only go forward: a new version may change the database
# in a way the old image cannot read. That is why rollback restores the backup
# taken just before the upgrade (anything entered after it is lost) and why
# the old image alone is not enough.
#
# The previous image is kept under its own tag and also as
# family-assistant/fa-server:rollback, which scripts/docker-tidy.sh --all
# never removes.
set -euo pipefail

here=$(cd "$(dirname "$0")" && pwd)
env_file=${FA_ENV_FILE:-$here/.env}
image_repo=family-assistant/fa-server

setting() {
    local v=""
    if [[ -r $env_file ]]; then
        v=$(sed -n "s/^$1=//p" "$env_file" | tail -n1)
        v=${v%\"}; v=${v#\"}; v=${v%\'}; v=${v#\'}
    fi
    printf '%s' "${v:-$2}"
}

[[ -r $env_file ]] || { echo "error: $env_file not found (copy .env.example to .env first)" >&2; exit 1; }

# compose.yaml (with the tunnel), or compose.cloud.yaml on a cloud VM with
# Caddy (README section 13).
compose_file=$(setting FA_COMPOSE_FILE compose.yaml)
# compose.server.yaml is the server alone, for a local trial (deploy/fa init --local).
[[ $compose_file == compose.yaml || $compose_file == compose.cloud.yaml || $compose_file == compose.server.yaml ]] ||
    { echo "error: FA_COMPOSE_FILE=$compose_file: use compose.yaml, compose.cloud.yaml or compose.server.yaml" >&2; exit 1; }
compose=(docker compose -f "$here/$compose_file")
home=$(setting FA_HOME /srv/family-assistant)
port=$(setting FA_LOCAL_PORT 8080)
state=$home/upgrade-state
health_wait=${FA_HEALTH_WAIT:-120}

# Sets FA_IMAGE_TAG in the settings file (the file keeps its mode and owner).
set_tag() {
    if grep -q '^FA_IMAGE_TAG=' "$env_file"; then
        sed -i "s|^FA_IMAGE_TAG=.*|FA_IMAGE_TAG=$1|" "$env_file"
    else
        printf 'FA_IMAGE_TAG=%s\n' "$1" >>"$env_file"
    fi
}

# Waits up to $health_wait seconds for /api/health to answer.
wait_healthy() {
    local waited=0
    while ((waited < health_wait)); do
        if curl -fsS -o /dev/null --max-time 5 "http://127.0.0.1:$port/api/health"; then
            return 0
        fi
        sleep 3
        waited=$((waited + 3))
    done
    return 1
}

read_state() {
    [[ -r $state ]] || { echo "error: no upgrade recorded ($state); nothing to roll back" >&2; exit 1; }
    # shellcheck disable=SC1090
    . "$state"
}

rollback() {
    read_state
    echo "rolling back to image tag $prev_tag with backup $backup"
    [[ -f $backup ]] || { echo "error: backup $backup is missing" >&2; exit 1; }
    "${compose[@]}" down
    local aside
    aside=$home/data.failed-$(date -u +%Y%m%dT%H%M%SZ)
    mv "$home/data" "$aside"
    echo "the data of the failed version is kept in $aside (delete it when you no longer need it)"
    set_tag "$prev_tag"
    echo "restore asks for the backup secret key from the recovery sheet:"
    "$here/fa-cli.sh" restore --from "$backup"
    "${compose[@]}" up -d
    if wait_healthy; then
        echo "rolled back: the server is healthy on $prev_tag"
        echo "anything entered between the backup and the upgrade's end is gone; see $aside"
    else
        echo "error: the server is not healthy after the rollback; see: ${compose[*]} logs fa-server" >&2
        exit 1
    fi
}

case ${1:-} in
    rollback)
        rollback
        exit 0
        ;;
    status)
        read_state
        # shellcheck disable=SC2154  # prev_tag, new_tag, backup, started come from the state file
        printf 'previous tag: %s\nnew tag: %s\nbackup: %s\nstarted: %s\n' \
            "$prev_tag" "$new_tag" "$backup" "$started"
        exit 0
        ;;
    -h | --help)
        sed -n '2,18p' "${BASH_SOURCE[0]}" | sed 's/^# \{0,1\}//'
        exit 0
        ;;
esac

new_tag=${1:-$(date -u +%Y%m%d-%H%M)}
prev_tag=$(setting FA_IMAGE_TAG local)
[[ $new_tag != "$prev_tag" ]] || { echo "error: the new tag must differ from the running one ($prev_tag)" >&2; exit 1; }
[[ $new_tag =~ ^[A-Za-z0-9_.-]+$ ]] || { echo "error: invalid tag $new_tag" >&2; exit 1; }
docker image inspect "$image_repo:$prev_tag" >/dev/null 2>&1 ||
    { echo "error: the running image $image_repo:$prev_tag does not exist, so there would be nothing to roll back to" >&2; exit 1; }

# 1. Back up, and keep the name of the file.
echo "taking a backup first"
out=$("$here/fa-cli.sh" backup)
printf '%s\n' "$out"
backup=$(printf '%s\n' "$out" | sed -n 's/^backup written: \(.*\) ([0-9]* bytes)$/\1/p' | tail -n1)
[[ -n $backup && -f $backup ]] || { echo "error: could not tell which backup was written; not upgrading" >&2; exit 1; }

# 2. Keep the running image under a second name, and record what to go back to.
docker tag "$image_repo:$prev_tag" "$image_repo:rollback"
umask 077
{
    printf 'prev_tag=%q\n' "$prev_tag"
    printf 'new_tag=%q\n' "$new_tag"
    printf 'backup=%q\n' "$backup"
    printf 'started=%q\n' "$(date -u +%Y-%m-%dT%H:%M:%SZ)"
} >"$state"

# 3. Build and start the new version. Migrations run at start. An image already
# present under the new tag (on a Raspberry Pi, one cross-built on the home server
# and loaded with `docker load`; README section 12) is used as it is.
set_tag "$new_tag"
if docker image inspect "$image_repo:$new_tag" >/dev/null 2>&1; then
    echo "using the image already present as $image_repo:$new_tag (not building)"
    "${compose[@]}" up -d
else
    "${compose[@]}" up -d --build
fi

# 4. Health, with a limit.
if wait_healthy; then
    echo "upgraded: $image_repo:$new_tag is healthy (previous: $prev_tag, kept for rollback)"
    exit 0
fi

echo "error: no healthy answer from http://127.0.0.1:$port/api/health within ${health_wait}s" >&2
echo "see: ${compose[*]} logs fa-server" >&2
if [[ -t 0 && -t 1 ]]; then
    read -r -p "Roll back now to $prev_tag and the backup above? [y/N] " answer
    if [[ $answer == [yY]* ]]; then
        rollback
        exit 1
    fi
fi
echo "to roll back: sudo $here/upgrade.sh rollback" >&2
exit 1
