#!/usr/bin/env bash
# Moving to a cloud VM without a tunnel (hosting phase H3), tested: a backup
# made on the home server is restored into a fresh FA_HOME, the real
# compose.cloud.yaml stack (fa-server and Caddy) is started on it and answers
# over HTTPS, and a backup taken afterwards with the same backup key restores
# again. Uses throwaway keys and folders, a Compose project of its own, and
# Caddy's local certificate authority for https://localhost in place of Let's
# Encrypt. Needs Docker and an image already built (it does not build).
#
#   IMAGE=family-assistant/fa-server:smoke deploy/restore-test.sh export /tmp/h1
#   IMAGE=family-assistant/fa-server:smoke deploy/cloud-test.sh /tmp/h1
#
# CI runs it in the `image` job after the export.
set -euo pipefail
cd "$(dirname "$0")/.."

IMAGE=${IMAGE:-family-assistant/fa-server:smoke}
dir=${1:-}
[[ -n $dir && -d $dir ]] || { echo "usage: IMAGE=<image> deploy/cloud-test.sh DIR (from restore-test.sh export)" >&2; exit 2; }
dir=$(cd "$dir" && pwd)
[[ $IMAGE == family-assistant/fa-server:* ]] \
    || { echo "IMAGE must be family-assistant/fa-server:<tag>, the name compose.cloud.yaml uses" >&2; exit 2; }

HTTP_PORT=${CLOUD_TEST_HTTP_PORT:-18081}
HTTPS_PORT=${CLOUD_TEST_HTTPS_PORT:-18443}
LOCAL_PORT=${CLOUD_TEST_LOCAL_PORT:-18080}
WORK=$(mktemp -d)
project=fa-cloud-test-$$
dc() { docker compose -p "$project" -f deploy/compose.cloud.yaml --env-file "$WORK/cloud.env" "$@"; }

cleanup() {
    dc down -v --remove-orphans >/dev/null 2>&1 || true
    rm -rf "$WORK"
}
trap cleanup EXIT

fail() {
    echo "FAIL: $*" >&2
    dc logs --tail 40 >&2 2>&1 || true
    exit 1
}

cli() {
    docker run --rm -i --user "$(id -u):$(id -g)" --network none \
        --read-only --tmpfs /tmp --cap-drop ALL \
        -v "$WORK:$WORK" -v "$dir:$dir" --entrypoint /usr/local/bin/fa-cli "$IMAGE" "$@"
}

# 1. The new host: FA_HOME with the master key from the sheet, an empty
# backup folder, and the home server's backup restored into FA_HOME/data.
chmod 600 "$dir/master.key" "$dir/identity" # modes do not survive a CI artifact
home=$WORK/home
mkdir -p "$home/secrets" "$WORK/backups"
install -m 600 "$dir/master.key" "$home/secrets/master.key"
from=$(compgen -G "$dir/backups/fa-backup-*.tar.gz.age" | head -n1)
[[ -n $from ]] || fail "no backup in $dir/backups"
out=$(cli restore --from "$from" --data-dir "$home/data" \
    --key-file "$home/secrets/master.key" --identity-file "$dir/identity") \
    || fail "fa-cli restore failed: $out"
echo "$out" | grep -Eq 'database opened with the master key: 1 members, [1-9][0-9]* encrypted values checked' \
    || fail "restore did not find the member and the encrypted values: $out"
echo "ok  home-server backup restored into a fresh FA_HOME"

# 2. The cloud stack, with the settings a VM's deploy/.env would have.
cat >"$WORK/cloud.env" <<EOF
FA_HOME=$home
FA_UID=$(id -u)
FA_GID=$(id -g)
FA_BACKUP_DIR=$WORK/backups
FA_IMAGE_TAG=${IMAGE##*:}
FA_PUBLIC_URL=https://localhost
FA_ADMIN_EMAIL=admin@example.org
FA_LOCAL_PORT=$LOCAL_PORT
FA_HTTP_PORT=$HTTP_PORT
FA_HTTPS_PORT=$HTTPS_PORT
EOF
dc up -d --no-build --wait --wait-timeout 180 || fail "compose.cloud.yaml did not start"
echo "ok  compose.cloud.yaml started (fa-server healthy, Caddy running)"

# 3. HTTPS through Caddy, checked against Caddy's own root certificate.
root=$WORK/caddy-root.crt
for _ in $(seq 1 60); do
    dc exec -T caddy cat /data/caddy/pki/authorities/local/root.crt >"$root" 2>/dev/null && [[ -s $root ]] && break
    sleep 1
done
[[ -s $root ]] || fail "Caddy made no local certificate authority"
body=""
for _ in $(seq 1 30); do
    body=$(curl -fsS --cacert "$root" "https://localhost:$HTTPS_PORT/api/health" 2>/dev/null) && break
    sleep 1
done
[[ $body == '{"status":"ok"}' ]] || fail "https health answered '$body'"
curl -fsS --cacert "$root" "https://localhost:$HTTPS_PORT/" | grep -qi '<html' \
    || fail "GET / over https is not the web app"
echo "ok  https://localhost serves the restored data, certificate verified"

# Plain http only redirects to https.
headers=$(curl -sS -o /dev/null -D - "http://localhost:$HTTP_PORT/api/health")
echo "$headers" | grep -Eq '^HTTP/[0-9.]+ 30[18]' || fail "http did not redirect: $headers"
echo "$headers" | grep -Eqi '^location: https://localhost/api/health' || fail "http redirect target: $headers"
echo "ok  http redirects to https"

# 4. Backups continue: one taken on the new host while it serves, with the
# backup key the home server used, opens with the same recovery sheet.
out=$(cli backup --data-dir "$home/data" --to "$WORK/backups" --recipient "$(cat "$dir/recipient")") \
    || fail "fa-cli backup on the new host failed: $out"
new=$(compgen -G "$WORK/backups/fa-backup-*.tar.gz.age" | head -n1)
[[ -n $new ]] || fail "no backup written on the new host"
mkdir -p "$WORK/check"
out=$(cli restore --from "$new" --data-dir "$WORK/check/data" \
    --key-file "$home/secrets/master.key" --identity-file "$dir/identity") \
    || fail "the new host's backup does not restore: $out"
echo "$out" | grep -Eq 'database opened with the master key: 1 members, [1-9][0-9]* encrypted values checked' \
    || fail "the new host's backup lacks the member or the encrypted values: $out"
echo "ok  a backup taken on the new host restores with the same sheet"

echo "cloud test passed"
