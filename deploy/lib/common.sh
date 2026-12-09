# Shared by deploy/fa and deploy/lib/*.sh. Source it; it defines functions
# and a few variables only.
# shellcheck shell=bash disable=SC2034  # variables are shared with the other files deploy/fa sources

umask 077 # every file these scripts create is private to its owner

FA_DEPLOY=$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)
FA_REPO=$(dirname "$FA_DEPLOY")
ENV_FILE=${FA_ENV_FILE:-$FA_DEPLOY/.env}
IMAGE_REPO=family-assistant/fa-server
FA_YES=${FA_YES:-false}
FA_VERBOSE=${FA_VERBOSE:-false}

# shellcheck source=deploy/versions.env
. "$FA_DEPLOY/versions.env"

if [[ -t 1 && -z ${NO_COLOR:-} ]]; then
    C_RED=$'\e[31m' C_YEL=$'\e[33m' C_GRN=$'\e[32m' C_DIM=$'\e[2m' C_BOLD=$'\e[1m' C_OFF=$'\e[0m'
else
    C_RED="" C_YEL="" C_GRN="" C_DIM="" C_BOLD="" C_OFF=""
fi

die() { printf '%serror:%s %s\n' "$C_RED" "$C_OFF" "$*" >&2; exit 1; }
note() { printf '%s\n' "$*"; }
heading() { printf '\n%s== %s%s\n' "$C_BOLD" "$*" "$C_OFF"; }

# --- Settings ------------------------------------------------------------------
# deploy/.env is read, never sourced: it holds secrets and is not a script.

# setting NAME [DEFAULT]: the last NAME=... line, quotes removed.
setting() {
    local v=""
    if [[ -r $ENV_FILE ]]; then
        v=$(sed -n "s/^$1=//p" "$ENV_FILE" | tail -n1 | tr -d '\r')
        v=${v%\"}; v=${v#\"}; v=${v%\'}; v=${v#\'}
    fi
    printf '%s' "${v:-${2:-}}"
}

# set_setting NAME VALUE: replaces NAME's line or appends one. Keeps the
# file's mode and owner (sed -i on a file we own as root keeps both).
set_setting() {
    local name=$1 value=$2
    [[ $value != *$'\n'* ]] || die "set_setting: $name: a value cannot span lines"
    local escaped
    escaped=$(printf '%s' "$value" | sed 's/[\\&|]/\\&/g')
    if grep -q "^$name=" "$ENV_FILE"; then
        sed -i "s|^$name=.*|$name=$escaped|" "$ENV_FILE"
    else
        printf '%s=%s\n' "$name" "$value" >>"$ENV_FILE"
    fi
}

# Settings whose values are secret: never printed, masked in any output shown.
SECRET_SETTINGS=(TUNNEL_TOKEN FA_GOOGLE_CLIENT_SECRET FA_SMTP_PASSWORD FA_JEV_API_KEY FA_CLOUD_API_KEY)

# mask: a filter that hides secret setting values, email addresses and
# token-like strings. Secret values reach awk through the environment, never
# the command line (where `ps` would show them).
mask() {
    local env_args=() i=0 name v
    for name in "${SECRET_SETTINGS[@]}"; do
        v=$(setting "$name")
        if [[ ${#v} -ge 6 ]]; then
            env_args+=("FA_MASK_$i=$v")
            i=$((i + 1))
        fi
    done
    # shellcheck disable=SC2016  # an awk program: $0 and the like are awk's
    env "${env_args[@]}" FA_MASK_N=$i awk '
        BEGIN { n = ENVIRON["FA_MASK_N"]; for (i = 0; i < n; i++) s[i] = ENVIRON["FA_MASK_" i] }
        {
            line = $0
            for (i = 0; i < n; i++) {
                while ((p = index(line, s[i])) > 0)
                    line = substr(line, 1, p - 1) "<secret>" substr(line, p + length(s[i]))
            }
            gsub(/[A-Za-z0-9._%+-]+@[A-Za-z0-9.-]+\.[A-Za-z][A-Za-z]+/, "<email>", line)
            gsub(/(sk-|sk-ant-|AIza|eyJ|AGE-SECRET-KEY-)[A-Za-z0-9._-]+/, "<token>", line)
            print line
        }'
}

# --- Questions, root, log ------------------------------------------------------

# confirm "question": yes with --yes; otherwise asks on a terminal; no when
# there is no terminal to ask on.
confirm() {
    [[ $FA_YES == true ]] && { note "$1 [yes: --yes given]"; return 0; }
    [[ -t 0 ]] || { note "$1 [no: not asked without a terminal; pass --yes]"; return 1; }
    local answer
    read -r -p "$1 [y/N] " answer
    [[ $answer == [yY]* ]]
}

need_root() {
    [[ $EUID -eq 0 ]] || die "this needs root: run  sudo deploy/fa $*"
}

# ops_log "what happened": one line in FA_HOME/ops.log (mode 600). Never pass
# secrets here.
ops_log() {
    local home
    home=$(setting FA_HOME /srv/family-assistant)
    [[ -d $home && -w $home ]] || return 0
    printf '%s %s %s\n' "$(date -u +%Y-%m-%dT%H:%M:%SZ)" "${SUDO_USER:-${USER:-$(id -un)}}" "$*" >>"$home/ops.log"
    chmod 600 "$home/ops.log" 2>/dev/null || true
}

# --- Docker --------------------------------------------------------------------

compose_file() { setting FA_COMPOSE_FILE compose.yaml; }
dc() { docker compose -f "$FA_DEPLOY/$(compose_file)" --env-file "$ENV_FILE" "$@"; }

# Runs a command in the running fa-server container (as the server's user,
# with its settings and networks): how plugin list and ai check reach the
# database and the AI servers without the wrapper handling any secret.
in_server() { dc exec -T fa-server "$@"; }

server_running() { [[ -n $(dc ps -q --status running fa-server 2>/dev/null) ]]; }

# version_ge A B: whether version A >= B (numeric, dotted).
version_ge() { [[ $(printf '%s\n%s\n' "$2" "$1" | sort -V | head -n1) == "$2" ]]; }

# The host kind recorded by init: desktop, pi or cloud.
host_kind() { setting FA_HOST_KIND ""; }

# --- Check reporting (doctor, init, update) -------------------------------------
N_PASS=0 N_WARN=0 N_FAIL=0
FAILED_IDS=()

pass() { N_PASS=$((N_PASS + 1)); printf '%sPASS%s %-11s %s\n' "$C_GRN" "$C_OFF" "$1" "$2"; }
skip() { printf '%sSKIP%s %-11s %s\n' "$C_DIM" "$C_OFF" "$1" "$2"; }

# problem LEVEL ID TITLE FOUND IMPACT FIX
problem() {
    local level=$1 id=$2 color
    if [[ $level == FAIL ]]; then
        N_FAIL=$((N_FAIL + 1)); FAILED_IDS+=("$id"); color=$C_RED
    else
        N_WARN=$((N_WARN + 1)); color=$C_YEL
    fi
    printf '%s%s%s %-11s %s\n' "$color" "$level" "$C_OFF" "$id" "$3"
    [[ -n $4 ]] && printf '     found:   %s\n' "$4"
    [[ -n $5 ]] && printf '     impact:  %s\n' "$5"
    [[ -n $6 ]] && printf '     fix:     %s\n' "$6"
    return 0
}
warn() { problem WARN "$@"; }
fail() { problem FAIL "$@"; }

# evidence: with --verbose, shows stdin (masked and indented).
evidence() {
    if [[ $FA_VERBOSE == true ]]; then
        mask | sed 's/^/       | /'
    else
        cat >/dev/null
    fi
}

summary() {
    printf '\n%s%d passed, %d warnings, %d failed%s\n' "$C_BOLD" "$N_PASS" "$N_WARN" "$N_FAIL" "$C_OFF"
    if ((N_FAIL)); then
        printf 'Fix the FAIL lines first (ids: %s). Each id is explained in docs/operations/TROUBLESHOOTING.md.\n' "${FAILED_IDS[*]}"
    fi
}
