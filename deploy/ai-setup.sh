#!/usr/bin/env bash
# Local AI helper for the Compose profile "ai". Needs no sudo (your user must be
# allowed to use Docker). Touches only this project's `ollama` and `speech`
# services; it never prunes or removes anything.
#
#   deploy/ai-setup.sh pull    download the language and speech models
#   deploy/ai-setup.sh check   health of both servers
#   deploy/ai-setup.sh gpu     run a short prompt and show whether it ran on the GPU
set -euo pipefail
cd "$(dirname "$0")/.."

ENV_FILE=deploy/.env
[[ -f $ENV_FILE ]] || { echo "deploy/.env not found; copy deploy/.env.example" >&2; exit 1; }
dc() { docker compose -f deploy/compose.yaml --env-file "$ENV_FILE" --profile ai "$@"; }
# Read one setting from .env without sourcing it (it holds secrets).
setting() { sed -n "s/^$1=//p" "$ENV_FILE" | tail -n1; }

model=$(setting FA_LOCAL_MODEL)
speech_model=$(setting FA_SPEECH_MODEL)

cmd_pull() {
    [[ -n $model ]] || { echo "FA_LOCAL_MODEL is empty in $ENV_FILE" >&2; exit 1; }
    dc up -d ollama speech
    echo "Pulling language model $model (can be several GB) ..."
    dc exec -T ollama ollama pull "$model"
    if [[ -n $speech_model ]]; then
        echo "Downloading speech model $speech_model ..."
        # speaches installs a model with POST /v1/models/<id> (check before use
        # against the version you pinned; otherwise it may download on first use).
        dc exec -T speech python3 -c \
            "import urllib.request as u,sys; print(u.urlopen(u.Request('http://127.0.0.1:8000/v1/models/'+sys.argv[1], method='POST'), timeout=1800).status)" \
            "$speech_model" || echo "Could not download the speech model this way; see deploy/README.md" >&2
    fi
}

cmd_check() {
    local bad=0
    if dc exec -T ollama ollama list; then echo "ok  language model server answers"
    else echo "FAIL language model server" >&2; bad=1; fi
    if dc exec -T speech python3 -c \
        "import urllib.request as u; print(u.urlopen('http://127.0.0.1:8000/health', timeout=10).status)"; then
        echo "ok  speech server answers"
    else echo "FAIL speech server" >&2; bad=1; fi
    return $bad
}

cmd_gpu() {
    dc exec -T ollama ollama run "$model" "Reply with the single word ok." >/dev/null
    echo "PROCESSOR column below should say GPU (or a GPU/CPU split), not 100% CPU:"
    dc exec -T ollama ollama ps
    echo "Device lines from the server log:"
    dc logs ollama 2>&1 | grep -i -E 'library=|gpu|rocm|vulkan|offload' | tail -n 15 || true
}

case ${1:-} in
    pull) cmd_pull ;;
    check) cmd_check ;;
    gpu) cmd_gpu ;;
    *) echo "usage: deploy/ai-setup.sh pull|check|gpu" >&2; exit 2 ;;
esac
