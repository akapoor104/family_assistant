# deploy/fa init: prepares a host. Safe to run again: it skips what is done,
# never overwrites deploy/.env values or a key, and asks before each change.
# shellcheck shell=bash disable=SC2034  # variables are shared with the other files deploy/fa sources

init_usage() {
    cat <<'EOF'
usage: sudo deploy/fa init desktop|pi|cloud [--local] [--yes] [--no-packages] [--no-ai]
                                             [--sheet-file PATH]
       sudo deploy/fa init --fix-permissions

  desktop   home server (Framework Desktop or any PC) behind a Cloudflare Tunnel;
            offers the local AI servers
  pi        Raspberry Pi 4/5 (64-bit) behind a Cloudflare Tunnel; AI off or on the desktop
  cloud     a VM with Caddy serving HTTPS itself (or the tunnel: set
            FA_COMPOSE_FILE=compose.yaml afterwards)
  --local   trial on this machine only: http://localhost, no domain or tunnel
  --yes     answer yes to every question (unattended)
  --no-packages        do not install or check OS packages
  --no-ai              desktop: do not offer the local AI servers (no GPU, or later)
  --sheet-file PATH    write the recovery sheet to PATH (mode 600, root) instead of
                       the screen, and do not ask for "stored": print it, store
                       it, then delete the file (shred -u PATH). Needed without a
                       terminal (--yes never confirms a sheet by itself)
  --fix-permissions    only reset owners and modes of FA_HOME, keys, deploy/.env

Steps: OS packages and Docker, security updates and firewall, deploy/.env,
folders, keys and recovery sheet, nightly backup. Ends with a checklist of
what only you can do (DNS, tunnel, Google client) and runs doctor.
EOF
}

# Refreshes the package lists once per run, then installs: a fresh image's
# lists can be stale or empty.
APT_UPDATED=false
apt_install() {
    if ! $APT_UPDATED; then
        apt-get update || return 1
        APT_UPDATED=true
    fi
    DEBIAN_FRONTEND=noninteractive apt-get install -y --no-install-recommends "$@"
}

# --- 1. packages ----------------------------------------------------------------
init_packages() {
    heading "1. Packages"
    if ! command -v apt-get >/dev/null; then
        warn INIT-PKG "not a Debian or Ubuntu system" "no apt-get" "packages cannot be installed by init" "install Docker Engine and the Compose plugin yourself, then run init --no-packages"
        return
    fi
    local os_id
    os_id=$(. /etc/os-release && echo "$ID")
    local base=(ca-certificates curl git cron openssl gnupg)
    local missing=() p
    for p in "${base[@]}"; do dpkg -s "$p" >/dev/null 2>&1 || missing+=("$p"); done
    if ((${#missing[@]})); then
        if confirm "Install ${missing[*]}?"; then
            apt_install "${missing[@]}"
            ops_log "init: installed ${missing[*]}"
        else
            warn INIT-PKG "not installed: ${missing[*]}" "" "later steps may fail" ""
        fi
    else
        pass INIT-PKG "base tools present"
    fi

    if command -v docker >/dev/null && docker compose version >/dev/null 2>&1; then
        pass INIT-DOCKER "Docker $(docker version --format '{{.Server.Version}}' 2>/dev/null || echo '?') and Compose present"
    else
        local conflicts=()
        for p in docker.io docker-compose docker-compose-v2 docker-doc podman-docker; do
            dpkg -s "$p" >/dev/null 2>&1 && conflicts+=("$p")
        done
        if ((${#conflicts[@]})); then
            note "Distribution Docker packages are installed (${conflicts[*]}); Docker's own packages replace them."
            confirm "Remove ${conflicts[*]}? (containers and images are kept)" && apt-get remove -y "${conflicts[@]}"
        fi
        if confirm "Install Docker Engine, Compose and buildx from Docker's own apt repository?"; then
            install_docker "$os_id"
        else
            fail INIT-DOCKER "Docker not installed" "" "nothing can run" "install it (docs.docker.com/engine/install/), then run init again"
            return
        fi
    fi
    if ! docker buildx version >/dev/null 2>&1 && confirm "Install the buildx plugin?"; then
        apt_install docker-buildx-plugin
    fi

    if ! dpkg -s unattended-upgrades >/dev/null 2>&1 || ! grep -qs 'Unattended-Upgrade "1"' /etc/apt/apt.conf.d/20auto-upgrades; then
        if confirm "Turn on automatic security updates (unattended-upgrades)?"; then
            apt_install unattended-upgrades
            printf 'APT::Periodic::Update-Package-Lists "1";\nAPT::Periodic::Unattended-Upgrade "1";\n' >/etc/apt/apt.conf.d/20auto-upgrades
            ops_log "init: automatic security updates on"
            pass INIT-UPD "automatic security updates on"
        fi
    else
        pass INIT-UPD "automatic security updates already on"
    fi

    if command -v ufw >/dev/null || confirm "Install the ufw firewall?"; then
        command -v ufw >/dev/null || apt_install ufw
        if ufw status | grep -q 'Status: active'; then
            pass INIT-FW "firewall already on"
        elif confirm "Turn on the firewall allowing only SSH$([[ $1 == cloud ]] && echo ', 80 and 443')? (Make sure you connect over SSH on port 22.)"; then
            if ufw allow OpenSSH >/dev/null &&
                { [[ $1 != cloud ]] || { ufw allow 80/tcp >/dev/null && ufw allow 443/tcp >/dev/null; }; } &&
                ufw --force enable >/dev/null; then
                ops_log "init: ufw on"
                pass INIT-FW "firewall on"
            else
                warn INIT-FW "the firewall could not be turned on" "" "ports are filtered only by the network or provider" \
                    "a container or LXC host cannot run ufw; use the provider's firewall, or run init on the machine itself"
            fi
        fi
        note "${C_DIM}Note: ufw does not filter ports Docker publishes; this stack publishes only 127.0.0.1:FA_LOCAL_PORT (and 80/443 for Caddy).${C_OFF}"
    fi
}

# Docker's documented install (docs.docker.com/engine/install/ubuntu/, /debian/).
install_docker() {
    local os_id=$1 repo codename
    case $os_id in
        ubuntu) repo=ubuntu; codename=$(. /etc/os-release && echo "${UBUNTU_CODENAME:-$VERSION_CODENAME}") ;;
        debian | raspbian) repo=debian; codename=$(. /etc/os-release && echo "$VERSION_CODENAME") ;;
        *) die "init: no Docker repository known for $os_id; install Docker yourself and rerun with --no-packages" ;;
    esac
    install -m 0755 -d /etc/apt/keyrings
    curl -fsSL --proto '=https' --tlsv1.2 "https://download.docker.com/linux/$repo/gpg" -o /etc/apt/keyrings/docker.asc.new
    local fpr
    fpr=$(gpg --show-keys --with-colons /etc/apt/keyrings/docker.asc.new 2>/dev/null | awk -F: '/^fpr/ {print $10; exit}')
    note "Docker's signing key fingerprint: ${fpr:-unknown}"
    if [[ -n $DOCKER_APT_FINGERPRINT && $fpr != "$DOCKER_APT_FINGERPRINT" ]]; then
        rm -f /etc/apt/keyrings/docker.asc.new
        die "init: the key's fingerprint is not DOCKER_APT_FINGERPRINT in deploy/versions.env; nothing installed"
    fi
    mv /etc/apt/keyrings/docker.asc.new /etc/apt/keyrings/docker.asc
    chmod a+r /etc/apt/keyrings/docker.asc
    cat >/etc/apt/sources.list.d/docker.sources <<EOF
Types: deb
URIs: https://download.docker.com/linux/$repo
Suites: $codename
Components: stable
Architectures: $(dpkg --print-architecture)
Signed-By: /etc/apt/keyrings/docker.asc
EOF
    chmod 644 /etc/apt/sources.list.d/docker.sources
    APT_UPDATED=false # the Docker repository was just added
    apt_install docker-ce docker-ce-cli containerd.io docker-buildx-plugin docker-compose-plugin
    systemctl enable --now docker >/dev/null 2>&1 || true
    ops_log "init: Docker installed from download.docker.com ($repo $codename), key $fpr"
    pass INIT-DOCKER "Docker installed: $(docker version --format '{{.Server.Version}}' 2>/dev/null || docker --version)"
}

# --- 2. settings ------------------------------------------------------------------
# Sets NAME only when deploy/.env has no value for it.
default_setting() {
    [[ -n $(setting "$1") ]] && return 0
    set_setting "$1" "$2"
    note "  set $1=$2"
}

ask_setting() { # NAME "question" [validator-regex]
    [[ -n $(setting "$1") ]] && return 0
    [[ -t 0 && $FA_YES != true ]] || return 0
    local v
    while true; do
        read -r -p "$2: " v
        [[ -z $v ]] && return 0
        if [[ -z ${3:-} || $v =~ $3 ]]; then set_setting "$1" "$v"; return 0; fi
        note "  that does not look right; try again or press Enter to skip"
    done
}

init_env() {
    local kind=$1 local_mode=$2 no_ai=${3:-false}
    heading "2. Settings (deploy/.env)"
    if [[ ! -f $ENV_FILE ]]; then
        install -m 600 -o root -g root "$FA_DEPLOY/.env.example" "$ENV_FILE"
        note "  created $ENV_FILE from .env.example (mode 600, owner root)"
        ops_log "init: created deploy/.env"
    else
        note "  $ENV_FILE exists: only empty settings are filled in"
    fi
    chmod 600 "$ENV_FILE"; chown root:root "$ENV_FILE"

    default_setting FA_HOST_KIND "$kind"
    if $local_mode; then
        default_setting FA_ACCESS local
        # The example file says compose.yaml; with no tunnel token, the server alone.
        [[ $(setting FA_COMPOSE_FILE compose.yaml) == compose.yaml && -z $(setting TUNNEL_TOKEN) ]] &&
            set_setting FA_COMPOSE_FILE compose.server.yaml && note "  set FA_COMPOSE_FILE=compose.server.yaml (no tunnel)"
        local port
        port=$(setting FA_LOCAL_PORT 8080)
        [[ $(setting FA_PUBLIC_URL) == https://family.example.org ]] && set_setting FA_PUBLIC_URL ""
        default_setting FA_PUBLIC_URL "http://localhost:$port"
    else
        case $kind in
            cloud) [[ $(setting FA_COMPOSE_FILE) == compose.yaml && -z $(setting TUNNEL_TOKEN) ]] && set_setting FA_COMPOSE_FILE compose.cloud.yaml ;;
        esac
        [[ $(setting FA_PUBLIC_URL) == https://family.example.org ]] && set_setting FA_PUBLIC_URL ""
        ask_setting FA_PUBLIC_URL "Address the family will open (https://name, no path)" '^https://[A-Za-z0-9.-]+(:[0-9]+)?$'
    fi
    local mem
    mem=$(awk '/MemTotal/ { print int($2 / 1024) }' /proc/meminfo)
    ((mem < MEM_BUILD_JOBS_MB)) && default_setting FA_BUILD_JOBS 2

    local tz
    tz=$(timedatectl show -p Timezone --value 2>/dev/null || true)
    [[ $(setting FA_TIMEZONE) == UTC && -n $tz && $tz != UTC ]] && set_setting FA_TIMEZONE "$tz" && note "  set FA_TIMEZONE=$tz (from this machine)"
    ask_setting FA_ADMIN_EMAIL "First admin's Google email" '^[^@[:space:]]+@[^@[:space:]]+\.[a-z]+$'
    ask_setting FA_ADMIN_NAME "First admin's name"

    if [[ $kind == desktop ]] && ! $no_ai; then
        if [[ -z $(setting COMPOSE_PROFILES) && -z $(setting FA_LOCAL_MODEL_URL) ]] &&
            confirm "Run the local AI servers (language model and speech) on this machine?"; then
            set_setting COMPOSE_PROFILES ai
            set_setting FA_LOCAL_MODEL_URL http://ollama:11434/v1
            set_setting FA_SPEECH_URL http://speech:8000/v1
            # The example file's starting point; not a measured choice (.env.example).
            default_setting FA_LOCAL_MODEL "$(sed -n 's/^#FA_LOCAL_MODEL=//p' "$FA_DEPLOY/.env.example")"
            local g
            g=$(getent group video | cut -d: -f3); [[ -n $g ]] && default_setting FA_VIDEO_GID "$g"
            g=$(getent group render | cut -d: -f3); [[ -n $g ]] && default_setting FA_RENDER_GID "$g"
            note "  local AI on: after start, run  sudo deploy/fa ai update  to download the models"
        fi
    fi
    if [[ $kind != desktop ]]; then
        local lu
        lu=$(setting FA_LOCAL_MODEL_URL)
        if [[ $lu == *//ollama:* || $(setting FA_SPEECH_URL) == *//speech:* ]]; then
            note "  FA_LOCAL_MODEL_URL / FA_SPEECH_URL name the home server's containers, which do not exist here."
            if confirm "Empty them (AI step 2 and voice off)?"; then
                set_setting FA_LOCAL_MODEL_URL ""; set_setting FA_LOCAL_MODEL ""; set_setting FA_SPEECH_URL ""
            fi
        fi
    fi
    pass INIT-ENV "settings file ready"
}

# --- 3. folders ---------------------------------------------------------------------
init_folders() {
    heading "3. Folders and permissions"
    local home uid gid backups
    home=$(setting FA_HOME /srv/family-assistant)
    uid=$(setting FA_UID 10001); gid=$(setting FA_GID 10001)
    backups=$(setting FA_BACKUP_DIR /srv/family-assistant-backups)
    case $home in
        /tmp/* | /var/tmp/* | /dev/shm/* | "$FA_REPO"/*) die "init: FA_HOME=$home is in a temporary folder or the checkout; choose another (e.g. /srv/family-assistant)" ;;
    esac
    install -d -m 700 -o root -g root "$home"
    install -d -m 700 -o root -g root "$home/reports"
    if [[ -d $home/data ]]; then
        chown "$uid:$gid" "$home/data"; chmod 700 "$home/data"
        # shellcheck disable=SC2016  # $f is the inner shell's loop variable
        find "$home/data" \( -not -user "$uid" -o -perm /077 \) -print0 2>/dev/null | xargs -0 -r sh -c '
            for f; do chown '"$uid:$gid"' "$f"; if [ -d "$f" ]; then chmod 700 "$f"; else chmod 600 "$f"; fi; done' sh
    else
        install -d -m 700 -o "$uid" -g "$gid" "$home/data"
    fi
    if [[ -d $home/secrets ]]; then
        chmod 700 "$home/secrets"
        [[ -f $home/secrets/master.key ]] && { chown "$uid:$gid" "$home/secrets/master.key"; chmod 400 "$home/secrets/master.key"; }
    fi
    install -d -m 700 "$backups"
    chmod 600 "$ENV_FILE" 2>/dev/null || true
    [[ -f $home/ops.log ]] && chmod 600 "$home/ops.log"
    chmod -R go-w "$FA_DEPLOY" "$FA_REPO/scripts"
    pass INIT-DIRS "FA_HOME $home (700), data owned by $uid (700), backups $backups (700), key 400"
    if [[ -d $home/data && $(stat -c %d "$backups") == $(stat -c %d "$home/data") ]]; then
        warn INIT-DIRS "backups are on the same disk as the data" "$backups" "a disk failure loses both" "mount a second disk at $backups (README section 9)"
    fi
    ops_log "init: folders and permissions set"
}

# --- 4. image and keys ----------------------------------------------------------------
init_keys() {
    heading "4. Image, keys and recovery sheet"
    local home img
    home=$(setting FA_HOME /srv/family-assistant)
    img=$IMAGE_REPO:$(setting FA_IMAGE_TAG local)
    if ! docker image inspect "$img" >/dev/null 2>&1; then
        note "  the image $img is not here yet."
        [[ $(host_kind) == pi ]] && note "  On a Pi, cross-building on the home server is faster (README section 12): copy the file, docker load, then rerun init."
        if confirm "Build it now from this checkout? (minutes; on a Pi much longer)"; then
            dc build fa-server || die "init: the image build failed; see the lines above"
        else
            skip INIT-KEYS "no image: build it (deploy/fa start builds) or load one, then rerun init"
            return
        fi
    fi
    if [[ -f $home/secrets/master.key ]]; then
        pass INIT-KEYS "master key exists (never replaced)"
    else
        note "  setup prints the RECOVERY SHEET. Have a printer or paper ready: it is the only copy of the backup key."
        note "  Moving from another host? Answer no, then: sudo deploy/fa restore (README section 10)."
        local recipient sheet_file=${1:-}
        if [[ -n $sheet_file ]]; then
            [[ ! -e $sheet_file ]] || die "init: $sheet_file exists; choose a new path (an old sheet is never overwritten)"
            note "  the recovery sheet goes to $sheet_file (mode 600). Print it, store it, then: shred -u $sheet_file"
            (umask 077 && "$FA_DEPLOY/fa-cli.sh" setup --sheet-stored >"$sheet_file") \
                || { rm -f "$sheet_file"; die "init: setup failed; nothing was kept. Run init again."; }
            recipient=$(sed -n 's/^FA_BACKUP_RECIPIENT=//p' "$sheet_file")
            [[ -n $recipient ]] || die "init: setup wrote no backup public key; see $sheet_file"
            set_setting FA_BACKUP_RECIPIENT "$recipient"
            chmod 400 "$home/secrets/master.key"
            ops_log "init: master key and backup key created; recovery sheet written to a file"
            pass INIT-KEYS "keys created; recovery sheet in $sheet_file: print it, store it, delete the file"
        elif [[ ! -w /dev/tty ]]; then
            skip INIT-KEYS "no terminal to show the recovery sheet on: rerun with --sheet-file PATH, or run sudo deploy/fa-cli.sh setup"
        elif confirm "Create the keys now?"; then
            recipient=$("$FA_DEPLOY/fa-cli.sh" setup | tee /dev/tty | sed -n 's/^FA_BACKUP_RECIPIENT=//p')
            [[ -n $recipient ]] || die "init: setup did not finish; nothing was kept. Run init again."
            set_setting FA_BACKUP_RECIPIENT "$recipient"
            chmod 400 "$home/secrets/master.key"
            ops_log "init: master key and backup key created; recovery sheet confirmed stored"
            pass INIT-KEYS "keys created; FA_BACKUP_RECIPIENT written to deploy/.env"
        fi
    fi
}

# --- 5. backups ----------------------------------------------------------------------
init_backup_schedule() {
    heading "5. Nightly backup"
    if [[ -f /etc/cron.d/family-assistant ]] || crontab -l 2>/dev/null | grep -q 'fa-cli.sh backup'; then
        pass INIT-CRON "nightly backup already scheduled"
        return
    fi
    if confirm "Schedule a backup every night at 02:30 (/etc/cron.d/family-assistant)?"; then
        cat >/etc/cron.d/family-assistant <<EOF
# Family Assistant nightly backup (deploy/fa init). Log: /var/log/fa-backup.log
SHELL=/bin/bash
30 2 * * * root $FA_DEPLOY/fa-cli.sh backup >>/var/log/fa-backup.log 2>&1
EOF
        chmod 644 /etc/cron.d/family-assistant
        touch /var/log/fa-backup.log; chmod 600 /var/log/fa-backup.log
        ops_log "init: nightly backup scheduled"
        pass INIT-CRON "nightly backup at 02:30"
    fi
}

init_checklist() {
    local kind=$1 local_mode=$2 url
    url=$(setting FA_PUBLIC_URL)
    heading "What only you can do"
    local n=1
    todo() { printf '  [%s] %d. %s\n' "$1" "$n" "$2"; n=$((n + 1)); }
    item() { [[ -n $(setting "$1") ]] && echo x || echo " "; }
    if ! $local_mode; then
        todo "$(item FA_PUBLIC_URL)" "A domain name, and FA_PUBLIC_URL in deploy/.env (now: ${url:-empty})"
        if [[ $(compose_file) == compose.yaml ]]; then
            todo "$(item TUNNEL_TOKEN)" "Cloudflare Tunnel to http://fa-server:8080, token in TUNNEL_TOKEN (README section 3)"
        else
            todo " " "DNS: an A/AAAA record for the name in FA_PUBLIC_URL pointing at this VM (README section 13)"
        fi
    fi
    todo "$(item FA_GOOGLE_CLIENT_ID)" "Google OAuth client; redirect URI ${url:-<FA_PUBLIC_URL>}/auth/google/callback (README section 4)"
    todo "$(item FA_ADMIN_EMAIL)" "FA_ADMIN_EMAIL: the first admin's Google account"
    todo " " "Backup disk mounted at FA_BACKUP_DIR (README section 9); optional Drive copy"
    todo "$(item FA_SMTP_HOST)" "Optional: email (FA_SMTP_*); AI keys (FA_CLOUD_API_KEY, FA_JEV_API_KEY) and a reviewed pricing file"
    [[ $kind == pi ]] && todo " " "Optional: AI on the desktop (README section 12, compose.ai-host.yaml)"
    printf '\nThen:  sudo deploy/fa start   and   sudo deploy/fa doctor --online\n'
    printf 'Cheat sheet: docs/cheatsheets/operator.md\n'
}

cmd_init() {
    local kind="" local_mode=false packages=true fix_only=false no_ai=false sheet_file=""
    while (($#)); do
        case $1 in
            desktop | pi | cloud) kind=$1 ;;
            --local) local_mode=true ;;
            --yes | -y) FA_YES=true ;;
            --no-packages) packages=false ;;
            --no-ai) no_ai=true ;;
            --sheet-file)
                [[ ${2:-} == /* ]] || die "init: --sheet-file needs an absolute path"
                sheet_file=$2; shift ;;
            --fix-permissions) fix_only=true ;;
            -h | --help) init_usage; return 0 ;;
            *) die "init: unknown argument $1 (see deploy/fa init --help)" ;;
        esac
        shift
    done
    need_root init
    if $fix_only; then
        [[ -f $ENV_FILE ]] || die "init: no deploy/.env yet; run init desktop|pi|cloud first"
        init_folders
        return 0
    fi
    [[ -n $kind ]] || { init_usage; die "init: say which host: desktop, pi or cloud"; }
    [[ $kind == pi && $(uname -m) != aarch64 ]] && warn INIT-HOST "init pi on a $(uname -m) machine" "" "" "run it on the Pi itself"
    [[ -n $(host_kind) && $(host_kind) != "$kind" ]] && die "init: deploy/.env says FA_HOST_KIND=$(host_kind); edit it if this host really changed role"
    ops_log "init $kind$($local_mode && echo ' --local') started"

    $packages && init_packages "$kind"
    init_env "$kind" "$local_mode" "$no_ai"
    init_folders
    init_keys "$sheet_file"
    init_backup_schedule
    init_checklist "$kind" "$local_mode"
    heading "Checks"
    N_PASS=0 N_WARN=0 N_FAIL=0 FAILED_IDS=()
    check_env
    check_files
    summary
    ops_log "init $kind finished ($N_FAIL failing checks)"
}
