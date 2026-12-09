#!/usr/bin/env bash
# Frees Docker space this project used on a development machine, keeping
# what the next build reuses.
#
#   scripts/docker-tidy.sh         leftover smoke-test containers, untagged
#                                  fa-server images, build cache over the cap
#   scripts/docker-tidy.sh --all   also fa-server images no container uses
#                                  (the next build or smoke test rebuilds them)
#
# The image deploy/upgrade.sh keeps for a rollback is tagged
# family-assistant/fa-server:rollback and is never removed here, not even
# with --all.
#
# Only images labelled family-assistant.image (deploy/Dockerfile) are removed;
# base images (rust, node, debian) stay so the next build reuses them. The
# build cache is shared by every project on the engine: it is trimmed to
# FA_DOCKER_CACHE_MAX (default 10GB), oldest entries first, never emptied.
set -euo pipefail

LABEL=family-assistant.image
ROLLBACK_TAG=family-assistant/fa-server:rollback
CACHE_MAX=${FA_DOCKER_CACHE_MAX:-10GB}
all=
case ${1:-} in
    --all) all=1 ;;
    '') ;;
    *) echo "usage: $0 [--all]" >&2; exit 2 ;;
esac

docker system df

# Smoke-test containers that outlived their script (killed runs).
leftovers=$(docker ps -aq --filter 'name=^fa-smoke-')
if [[ -n $leftovers ]]; then
    # shellcheck disable=SC2086
    docker rm -f $leftovers >/dev/null
    echo "removed leftover smoke-test containers"
fi

if [[ -n $all ]]; then
    # `image prune -a` cannot exclude an image, so remove the unused ones by
    # hand and skip the rollback image.
    rollback_id=$(docker image inspect -f '{{.Id}}' "$ROLLBACK_TAG" 2>/dev/null || true)
    in_use=$(docker ps -a --format '{{.Image}}' | xargs -r -n1 docker image inspect -f '{{.Id}}' 2>/dev/null || true)
    for id in $(docker image ls -aq --no-trunc --filter "label=$LABEL" | sort -u); do
        [[ $id == "$rollback_id" ]] && continue
        grep -qx "$id" <<<"$in_use" && continue
        docker image rm -f "$id" >/dev/null 2>&1 || true
    done
    docker image prune -f --filter "label=$LABEL"
else
    docker image prune -f --filter "label=$LABEL"
fi

if docker builder prune --help 2>/dev/null | grep -q -- '--max-used-space'; then
    docker builder prune -f --max-used-space "$CACHE_MAX"
else
    docker builder prune -f --keep-storage "$CACHE_MAX"
fi

docker system df
