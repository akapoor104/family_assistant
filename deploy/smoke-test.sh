#!/usr/bin/env bash
# Builds the fa-server image, starts it with a throwaway key and data folder,
# and checks the health endpoint, the web app and the image's own health check.
# Also checks that the Compose file is valid. Needs Docker with BuildKit.
#
#   deploy/smoke-test.sh            build and test
#   SKIP_BUILD=1 deploy/smoke-test.sh   test an image built already
set -euo pipefail
cd "$(dirname "$0")/.."

IMAGE=${IMAGE:-family-assistant/fa-server:smoke}
NAME=fa-smoke-$$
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

# The build image must carry the toolchain rust-toolchain.toml pins.
channel=$(sed -n 's/^channel *= *"\(.*\)"/\1/p' rust-toolchain.toml)
grep -q "^ARG RUST_IMAGE=rust:${channel}-" deploy/Dockerfile \
    || fail "deploy/Dockerfile RUST_IMAGE does not match rust-toolchain.toml ($channel)"

# Compose file parses with the example settings and a dummy tunnel token.
sed 's/^TUNNEL_TOKEN=.*/TUNNEL_TOKEN=dummy/' deploy/.env.example >"$WORK/compose.env"
docker compose -f deploy/compose.yaml --env-file "$WORK/compose.env" config -q \
    || fail "compose.yaml does not validate"
echo "ok  compose.yaml validates"
docker compose -f deploy/compose.yaml --env-file "$WORK/compose.env" --profile ai config -q \
    || fail "compose.yaml does not validate with the ai profile"
echo "ok  compose.yaml validates with the ai profile (no images pulled)"
# The AI-only file for a home server that serves a Pi (README section 12): it
# must not need the server's or the tunnel's settings.
FA_AI_LAN_ADDR=127.0.0.1 docker compose -f deploy/compose.ai-host.yaml --env-file /dev/null config -q \
    || fail "compose.ai-host.yaml does not validate"
echo "ok  compose.ai-host.yaml validates on its own"
# The cloud VM file (README section 13) must not need the tunnel token.
docker compose -f deploy/compose.cloud.yaml --env-file deploy/.env.example config -q \
    || fail "compose.cloud.yaml does not validate"
echo "ok  compose.cloud.yaml validates without a tunnel token"
# The local trial (deploy/fa init --local, DECISIONS 927): the server alone.
sed 's|^FA_PUBLIC_URL=.*|FA_PUBLIC_URL=http://localhost:8080|' deploy/.env.example >"$WORK/local.env"
docker compose -f deploy/compose.server.yaml --env-file "$WORK/local.env" config -q \
    || fail "compose.server.yaml does not validate on its own"
echo "ok  compose.server.yaml validates on its own (local trial)"

if [[ -z ${SKIP_BUILD:-} ]]; then
    docker build -f deploy/Dockerfile -t "$IMAGE" .
    # The image the tag pointed at before is now untagged: drop it.
    docker image prune -f --filter label=family-assistant.image >/dev/null
fi

mkdir -p "$WORK/data"
head -c 32 /dev/urandom >"$WORK/master.key"
chmod 600 "$WORK/master.key"

docker run -d --name "$NAME" \
    --user "$(id -u):$(id -g)" \
    --read-only --tmpfs /tmp --cap-drop ALL --security-opt no-new-privileges:true \
    -e FA_PUBLIC_URL=http://localhost:8080 \
    -e FA_ADMIN_EMAIL=admin@example.org \
    -v "$WORK/data:/data" \
    -v "$WORK/master.key:/run/secrets/master_key:ro" \
    -p 127.0.0.1::8080 \
    "$IMAGE" >/dev/null

port=$(docker port "$NAME" 8080/tcp | head -n1 | sed 's/.*://')
base="http://127.0.0.1:$port"

for _ in $(seq 1 30); do
    if curl -fsS "$base/api/health" >/dev/null 2>&1; then break; fi
    [[ $(docker inspect -f '{{.State.Running}}' "$NAME") == true ]] || fail "server exited"
    sleep 1
done

body=$(curl -fsS "$base/api/health") || fail "health endpoint did not answer"
[[ $body == '{"status":"ok"}' ]] || fail "health body was $body"
echo "ok  GET /api/health -> $body"

code=$(curl -s -o /dev/null -w '%{http_code}' "$base/")
[[ $code == 200 ]] || fail "GET / returned $code"
curl -fsS "$base/" | grep -qi '<html' || fail "GET / is not the web app"
echo "ok  GET / -> web app"

code=$(curl -s -o /dev/null -w '%{http_code}' "$base/api/does-not-exist")
[[ $code == 404 ]] || fail "unknown API path returned $code"
echo "ok  GET /api/does-not-exist -> 404"

[[ -s $WORK/data/fa.db ]] || fail "database was not created in the data folder"
echo "ok  database created in the mounted data folder"

for _ in $(seq 1 40); do
    status=$(docker inspect -f '{{.State.Health.Status}}' "$NAME")
    [[ $status == healthy ]] && break
    sleep 1
done
[[ $status == healthy ]] || fail "container health is $status"
echo "ok  container health check -> healthy"

# fa-cli in the image: setup, then a backup of the running server's data.
cli() {
    docker run --rm -i --user "$(id -u):$(id -g)" --network none \
        --read-only --tmpfs /tmp --cap-drop ALL \
        -v "$WORK:$WORK" --entrypoint /usr/local/bin/fa-cli "$IMAGE" "$@"
}
cli --version >/dev/null || fail "fa-cli is not in the image"
recipient=$(cli setup --key-file "$WORK/cli/master.key" --sheet-stored \
    | sed -n 's/^FA_BACKUP_RECIPIENT=//p')
[[ $recipient == age1pq1* ]] || fail "fa-cli setup printed no backup public key"
cli backup --data-dir "$WORK/data" --to "$WORK/backups" --recipient "$recipient" >/dev/null \
    || fail "fa-cli backup failed"
compgen -G "$WORK/backups/fa-backup-*.tar.gz.age" >/dev/null || fail "no backup file written"
echo "ok  fa-cli setup and backup of the live data folder"

# Plugins carried in the image (DECISIONS 920): listed, installable through the
# running server's registry, as `deploy/fa plugins install` does it (929, 930).
docker exec "$NAME" test -s /app/plugins/index.json || fail "the image has no /app/plugins/index.json"
bundled=$(docker exec "$NAME" sh -c 'ls -d /app/plugins/*/*/' | wc -l)
((bundled >= 7)) || fail "the image carries $bundled plugin versions; expected the 7 plugins"
list=$(docker exec "$NAME" fa-cli plugin list --data-dir /data) || fail "fa-cli plugin list failed"
grep -q '^car-care .*not installed' <<<"$list" || fail "plugin list does not offer car-care from the image: $list"
echo "ok  the image carries $bundled plugins; fa-cli plugin list offers them"
version_dir=$(docker exec "$NAME" sh -c 'ls -d /app/plugins/car-care/*/ | head -n1')
docker exec "$NAME" fa-cli plugin install "${version_dir%/}" --data-dir /data >/dev/null \
    || fail "installing car-care from the image failed"
seen=""
for _ in $(seq 1 60); do
    seen=$(docker exec "$NAME" fa-cli plugin list --data-dir /data | grep '^car-care ' || true)
    [[ $seen == *"approve in Settings"* || $seen == *"up to date"* || $seen == *"off for the family"* ]] && break
    sleep 3
done
[[ $seen == *"approve in Settings"* || $seen == *"up to date"* || $seen == *"off for the family"* ]] \
    || fail "the server did not pick up the installed plugin: $seen"
echo "ok  car-care installed from the image and seen by the registry ($(awk '{print $NF}' <<<"$seen" | head -c 60))"

# AI check with nothing configured: every step off, exit 0, nothing sent (923).
ai=$(docker exec "$NAME" fa-cli ai check) || fail "fa-cli ai check failed with no AI configured: $ai"
[[ $(grep -c '^off' <<<"$ai") == 4 ]] || fail "fa-cli ai check should report four steps off: $ai"
echo "ok  fa-cli ai check: all steps off"

echo "smoke test passed"
