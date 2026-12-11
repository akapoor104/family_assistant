#!/usr/bin/env bash
# Moving hosts, tested: a backup made by one fa-server image is restored and
# served by another, usually for a different architecture (home server, amd64,
# to Raspberry Pi, arm64; hosting phase H2). Uses throwaway keys and folders.
# Needs Docker.
#
#   IMAGE=<h1 image> deploy/restore-test.sh export DIR
#       New keys, start the server once on an empty data folder (it creates the
#       first admin and an encrypted value), stop it, take a backup. Leaves in
#       DIR: the backup, the master key, the backup secret and public keys and
#       the image's platform. DIR holds test keys only; delete it afterwards.
#       deploy/cloud-test.sh uses the same DIR for the cloud VM (H3).
#   IMAGE=<pi image> deploy/restore-test.sh import DIR
#       Restore DIR's backup with this image's fa-cli, check the member and the
#       encrypted values, then start this image's server on the restored data
#       and check it answers. With REQUIRE_OTHER_PLATFORM=1 it fails when both
#       images are for the same platform.
#
# Both halves on one machine (the foreign one under QEMU emulation):
#   IMAGE=family-assistant/fa-server:local deploy/restore-test.sh export /tmp/h1
#   IMAGE=family-assistant/fa-server:arm64 deploy/restore-test.sh import /tmp/h1
set -euo pipefail
cd "$(dirname "$0")/.."

IMAGE=${IMAGE:-family-assistant/fa-server:smoke}
mode=${1:-}
dir=${2:-}
[[ ($mode == export || $mode == import) && -n $dir ]] \
    || { echo "usage: IMAGE=<image> deploy/restore-test.sh export|import DIR" >&2; exit 2; }
mkdir -p "$dir"
dir=$(cd "$dir" && pwd)

NAME=fa-restore-$$
WORK=$(mktemp -d)
cleanup() {
    docker rm -f "$NAME" >/dev/null 2>&1 || true
    rm -rf "$WORK"
}
trap cleanup EXIT

fail() {
    echo "FAIL: $*" >&2
    docker logs "$NAME" 2>&1 | tail -n 40 >&2 || true
    exit 1
}

platform() { docker image inspect -f '{{.Os}}/{{.Architecture}}' "$IMAGE"; }

cli() {
    docker run --rm -i --user "$(id -u):$(id -g)" --network none \
        --read-only --tmpfs /tmp --cap-drop ALL \
        -v "$WORK:$WORK" -v "$dir:$dir" --entrypoint /usr/local/bin/fa-cli "$IMAGE" "$@"
}

# Starts the server on $1 (data folder) with the master key in $dir and waits
# until it answers.
serve() {
    docker run -d --name "$NAME" \
        --user "$(id -u):$(id -g)" \
        --read-only --tmpfs /tmp --cap-drop ALL --security-opt no-new-privileges:true \
        -e FA_PUBLIC_URL=http://localhost:8080 \
        -e FA_ADMIN_EMAIL=admin@example.org \
        -v "$1:/data" \
        -v "$dir/master.key:/run/secrets/master_key:ro" \
        -p 127.0.0.1::8080 \
        "$IMAGE" >/dev/null
    local port
    port=$(docker port "$NAME" 8080/tcp | head -n1 | sed 's/.*://')
    base="http://127.0.0.1:$port"
    # Emulated images start slowly: allow two minutes.
    for _ in $(seq 1 120); do
        if curl -fsS "$base/api/health" >/dev/null 2>&1; then return 0; fi
        [[ $(docker inspect -f '{{.State.Running}}' "$NAME") == true ]] || fail "server exited"
        sleep 1
    done
    fail "health endpoint did not answer"
}

stop() {
    docker stop -t 20 "$NAME" >/dev/null
    docker rm "$NAME" >/dev/null
}

cmd_export() {
    rm -rf "$dir/backups" "$dir/master.key" "$dir/identity" "$dir/recipient" "$dir/platform"
    cli setup --key-file "$dir/master.key" --sheet-stored >"$WORK/setup.out" \
        || fail "fa-cli setup failed"
    local recipient
    recipient=$(sed -n 's/^FA_BACKUP_RECIPIENT=//p' "$WORK/setup.out")
    [[ $recipient == age1pq1* ]] || fail "fa-cli setup printed no backup public key"
    # The backup secret key, as printed on the sheet (section 2), without spaces.
    (umask 077; awk '/^2\. BACKUP SECRET KEY/ {on = 1; next}
        on && /^[[:space:]]*$/ {if (got) exit; next}
        on {gsub(/[[:space:]]/, ""); printf "%s", $0; got = 1}
        END {print ""}' "$WORK/setup.out" >"$dir/identity")
    grep -q '^AGE-SECRET-KEY-' "$dir/identity" || fail "no backup secret key on the sheet"
    # FA_BACKUP_RECIPIENT, which a restored deploy/.env carries to the new host
    # (cloud-test.sh backs up with it after the move).
    printf '%s\n' "$recipient" >"$dir/recipient"

    mkdir -p "$WORK/data"
    serve "$WORK/data"
    stop
    cli backup --data-dir "$WORK/data" --to "$dir/backups" --recipient "$recipient" >/dev/null \
        || fail "fa-cli backup failed"
    compgen -G "$dir/backups/fa-backup-*.tar.gz.age" >/dev/null || fail "no backup file written"
    platform >"$dir/platform"
    echo "ok  backup made by $IMAGE ($(cat "$dir/platform")) in $dir"
}

cmd_import() {
    local from to backup out
    from=$(cat "$dir/platform")
    to=$(platform)
    echo "restoring a backup from $from with $IMAGE ($to)"
    if [[ ${REQUIRE_OTHER_PLATFORM:-} == 1 && $from == "$to" ]]; then
        fail "both images are $to; this test is meant to cross platforms"
    fi
    # File modes do not survive a CI artifact; fa-server refuses a readable key.
    chmod 600 "$dir/master.key" "$dir/identity"
    backup=$(compgen -G "$dir/backups/fa-backup-*.tar.gz.age" | head -n1)
    [[ -n $backup ]] || fail "no backup in $dir/backups"

    out=$(cli restore --from "$backup" --data-dir "$WORK/data" \
        --key-file "$dir/master.key" --identity-file "$dir/identity") \
        || fail "fa-cli restore failed: $out"
    while IFS= read -r line; do printf '    %s\n' "$line"; done <<<"$out"
    echo "$out" | grep -Eq 'database opened with the master key: 1 members, [1-9][0-9]* encrypted values checked' \
        || fail "restore did not find the member and the encrypted values"
    echo "ok  fa-cli restore on $to"

    serve "$WORK/data"
    body=$(curl -fsS "$base/api/health") || fail "health endpoint did not answer"
    [[ $body == '{"status":"ok"}' ]] || fail "health body was $body"
    curl -fsS "$base/" | grep -qi '<html' || fail "GET / is not the web app"
    stop
    echo "ok  $to server serves the restored data"
    echo "restore test passed: $from -> $to"
}

"cmd_$mode"
