#!/usr/bin/env bash
# Pins the third-party images in deploy/compose*.yaml to the digest their tag
# points at now (`repo:tag@sha256:...`), so a host always pulls exactly the
# image that was reviewed, even if the tag is later moved. Asks the registries
# directly (Docker Hub, ghcr.io) with curl; needs no Docker daemon.
#
#   scripts/pin-images.sh           rewrite the defaults in the compose files
#   scripts/pin-images.sh --check   only report (exit 1 if a tag moved)
#
# To move to a newer release: change the tag in the compose file, run this,
# read the release notes, and commit. On a host, `deploy/fa update` reports
# moved tags and newer releases (DECISIONS 924).
set -euo pipefail
cd "$(dirname "$0")/.."
check=false
[[ ${1:-} == --check ]] && check=true

accept='application/vnd.oci.image.index.v1+json,application/vnd.docker.distribution.manifest.list.v2+json,application/vnd.docker.distribution.manifest.v2+json,application/vnd.oci.image.manifest.v1+json'

# digest REF (repo:tag): the registry's current digest for the tag.
digest() {
    local ref=$1 repo tag registry token
    repo=${ref%:*}; tag=${ref##*:}
    if [[ $repo == ghcr.io/* ]]; then
        registry=ghcr.io; repo=${repo#ghcr.io/}
        token=$(curl -fsS "https://ghcr.io/token?scope=repository:$repo:pull" | sed -n 's/.*"token":"\([^"]*\)".*/\1/p')
    else
        registry="registry-1.docker.io"
        [[ $repo == */* ]] || repo="library/$repo"
        token=$(curl -fsS "https://auth.docker.io/token?service=registry.docker.io&scope=repository:$repo:pull" | sed -n 's/.*"token":"\([^"]*\)".*/\1/p')
    fi
    curl -fsSI -H "Authorization: Bearer $token" -H "Accept: $accept" \
        "https://$registry/v2/$repo/manifests/$tag" | tr -d '\r' |
        awk 'tolower($1) == "docker-content-digest:" { print $2 }'
}

moved=0
# Lines like `image: ${FA_X_IMAGE:-repo:tag[@sha256:...]}`.
while IFS=: read -r file line _; do
    text=$(sed -n "${line}p" "$file")
    ref=$(sed -nE 's/.*:-([^}@]+)(@sha256:[0-9a-f]+)?\}.*/\1/p' <<<"$text")
    old=$(sed -nE 's/.*(@sha256:[0-9a-f]+)\}.*/\1/p' <<<"$text")
    [[ -n $ref ]] || continue
    new=$(digest "$ref") || { echo "error: cannot resolve $ref" >&2; exit 1; }
    [[ $new == sha256:* ]] || { echo "error: no digest for $ref" >&2; exit 1; }
    if [[ @$new == "$old" ]]; then
        echo "ok      $ref@$new"
    elif $check; then
        echo "moved   $ref: pinned ${old#@}, tag now $new"
        moved=1
    else
        sed -i "${line}s|:-$ref${old}}|:-$ref@$new}|" "$file"
        echo "pinned  $ref@$new  ($file:$line)"
    fi
done < <(grep -nE 'image: \$\{FA_[A-Z_]+_IMAGE:-' deploy/compose*.yaml)
exit $moved
