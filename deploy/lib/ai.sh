# deploy/fa ai: the local language and speech servers (Compose profile "ai",
# README section 11) and the AI keys.
# shellcheck shell=bash disable=SC2034  # variables are shared with the other files deploy/fa sources

ai_usage() {
    cat <<'EOF'
usage: deploy/fa ai status          are the local servers up, which models are there
       deploy/fa ai check           does each AI step the settings turn on work
                                    (lists models only: free, no family data)
       sudo deploy/fa ai update     download FA_LOCAL_MODEL and FA_SPEECH_MODEL again
                                    (only changed parts), then check
       sudo deploy/fa ai use MODEL  switch the language model: download, set
                                    FA_LOCAL_MODEL, restart the server, check
       deploy/fa ai gpu             a short prompt; shows whether the GPU was used
EOF
}

cmd_ai() {
    local sub=${1:-status}
    shift || true
    case $sub in
        status)
            "$FA_DEPLOY/ai-setup.sh" check || true
            dc exec -T ollama ollama list 2>/dev/null || true
            ;;
        check)
            server_running || die "ai check: the server is not running (sudo deploy/fa start)"
            in_server fa-cli ai check | mask
            ;;
        update)
            need_root ai update
            [[ $(setting COMPOSE_PROFILES) == *ai* ]] || die "ai update: local AI is off here (COMPOSE_PROFILES has no 'ai'); on a Pi, run it on the AI host"
            "$FA_DEPLOY/ai-setup.sh" pull
            ops_log "ai: models pulled ($(setting FA_LOCAL_MODEL), $(setting FA_SPEECH_MODEL))"
            server_running && in_server fa-cli ai check | mask
            ;;
        use)
            need_root ai use
            local model=${1:?ai use MODEL} before
            [[ $model =~ ^[A-Za-z0-9._:/-]+$ ]] || die "ai use: '$model' is not a model name"
            before=$(setting FA_LOCAL_MODEL)
            dc exec -T ollama ollama pull "$model" || die "ai use: could not download $model; nothing changed"
            set_setting FA_LOCAL_MODEL "$model"
            dc up -d fa-server
            ops_log "ai: language model $model (was ${before:-none})"
            note "switched to $model. To go back: sudo deploy/fa ai use ${before:-<previous>}"
            sleep 5
            in_server fa-cli ai check | mask
            ;;
        gpu) "$FA_DEPLOY/ai-setup.sh" gpu ;;
        -h | --help | help) ai_usage ;;
        *) die "ai: unknown command $sub (see deploy/fa ai --help)" ;;
    esac
}
