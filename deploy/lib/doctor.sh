# deploy/fa doctor: read-only checks of a host. Changes nothing.
# Every check has an id; docs/operations/TROUBLESHOOTING.md explains each.
# shellcheck shell=bash disable=SC2034  # variables are shared with the other files deploy/fa sources

ONLINE=false

doctor_usage() {
    cat <<'EOF'
usage: sudo deploy/fa doctor [--verbose] [--online] [--report] [--only AREA,...]

  --verbose   show the evidence behind each line (secrets and emails masked)
  --online    also test outside services: AI keys (listing models, free),
              mail server TLS, the public address, newer image tags
  --report    also write the output to FA_HOME/reports/doctor-<time>.txt (mode 600)
  --only      host,docker,env,files,run,backup,plugins,ai (default: all)

Exit status: 0 no failures, 1 at least one FAIL. Without sudo, checks that
need root are skipped (shown as SKIP).
EOF
}

# --- host ---------------------------------------------------------------------
check_host() {
    heading "Host"
    local id ver
    if [[ -r /etc/os-release ]]; then
        id=$(. /etc/os-release && echo "${ID:-?}")
        ver=$(. /etc/os-release && echo "${VERSION_ID:-?}")
        if [[ " $SUPPORTED_OS " == *" $id:$ver "* ]]; then
            pass HOST-001 "operating system $id $ver"
        else
            warn HOST-001 "operating system not in the tested list" "$id $ver" \
                "the scripts may still work; packages and paths can differ" \
                "use a release listed in deploy/versions.env (SUPPORTED_OS), or carry on and watch for errors"
        fi
    else
        warn HOST-001 "cannot read /etc/os-release" "" "" ""
    fi

    local arch
    arch=$(uname -m)
    case $arch in
        x86_64 | aarch64) pass HOST-002 "architecture $arch" ;;
        *) fail HOST-002 "unsupported architecture" "$arch" "the image is built for amd64 and arm64 only" "use a 64-bit OS (README section 12 for the Pi)" ;;
    esac

    local mem
    mem=$(awk '/MemTotal/ { print int($2 / 1024) }' /proc/meminfo)
    if ((mem < MEM_MIN_MB)); then
        warn HOST-003 "little memory" "${mem} MiB" "the server may be slow; an image build may fail" "4 GB or more; set FA_BUILD_JOBS=2 in deploy/.env to build here"
    elif ((mem < MEM_BUILD_JOBS_MB)) && [[ -z $(setting FA_BUILD_JOBS) ]]; then
        warn HOST-003 "building the image here may run out of memory" "${mem} MiB, FA_BUILD_JOBS empty" "a build compiles one job per core" "set FA_BUILD_JOBS=2 in deploy/.env, or cross-build elsewhere (README section 12)"
    else
        pass HOST-003 "memory ${mem} MiB"
    fi

    if [[ $(host_kind) == pi ]]; then
        local page
        page=$(getconf PAGESIZE)
        if [[ $page == 16384 ]]; then
            warn HOST-004 "16 KB page kernel (Pi 5 default)" "PAGESIZE=$page" "unverified with this image; some software fails on 16 KB pages" "if the server misbehaves, add kernel=kernel8.img to /boot/firmware/config.txt and reboot (README section 12)"
        else
            pass HOST-004 "page size $page"
        fi
    fi

    if command -v timedatectl >/dev/null; then
        if [[ $(timedatectl show -p NTPSynchronized --value 2>/dev/null) == yes ]]; then
            pass HOST-005 "clock synchronised"
        else
            warn HOST-005 "clock not synchronised" "timedatectl: NTPSynchronized=no" "sign-in tokens and certificates fail when the clock is wrong" "sudo timedatectl set-ntp true"
        fi
    fi

    if command -v apt-get >/dev/null; then
        local upgradable security
        upgradable=$(apt-get -s -o Debug::NoLocking=1 upgrade 2>/dev/null | grep -c '^Inst ' || true)
        security=$(apt-get -s -o Debug::NoLocking=1 upgrade 2>/dev/null | grep '^Inst ' | grep -ci security || true)
        if ((security > 0)); then
            warn HOST-006 "security updates waiting" "$security security, $upgradable in all (as of the last apt update)" "known holes stay open" "sudo deploy/fa update apply --only os"
        elif ((upgradable > 0)); then
            warn HOST-006 "package updates waiting" "$upgradable (as of the last apt update)" "" "sudo deploy/fa update apply --only os"
        else
            pass HOST-006 "no package updates waiting (as of the last apt update)"
        fi
        if [[ -r /etc/apt/apt.conf.d/20auto-upgrades ]] && grep -q 'Unattended-Upgrade "1"' /etc/apt/apt.conf.d/20auto-upgrades; then
            pass HOST-007 "automatic security updates on"
        else
            warn HOST-007 "automatic security updates off" "" "security fixes wait for you" "sudo deploy/fa init $(host_kind || echo desktop) (offers to turn them on)"
        fi
        if [[ -f /var/run/reboot-required ]]; then
            warn HOST-008 "a reboot is needed" "/var/run/reboot-required" "updates installed but not in use" "reboot at a quiet time; the stack starts again by itself"
        fi
    fi

    if command -v ufw >/dev/null && [[ $EUID -eq 0 ]]; then
        if ufw status | grep -q 'Status: active'; then
            pass HOST-009 "firewall (ufw) on"
            ufw status | evidence
        else
            warn HOST-009 "firewall (ufw) off" "" "every listening port is reachable" "sudo deploy/fa init $(host_kind || echo desktop) (offers ufw with only ssh, and 80/443 on cloud)"
        fi
    fi

    if command -v ss >/dev/null; then
        local open
        open=$(ss -Htln 2>/dev/null | awk '{print $4}' | grep -Ev '^(127\.|\[::1\]|::1)' | sed 's/.*://' | sort -un | tr '\n' ' ' || true)
        local allowed=" 22 "
        [[ $(host_kind) == cloud ]] && allowed=" 22 80 443 "
        local extra="" p
        for p in $open; do [[ $allowed == *" $p "* ]] || extra+="$p "; done
        if [[ -n $extra && $(host_kind) == cloud ]]; then
            warn HOST-010 "ports listening on public addresses" "$extra" "on a VM these may be reachable from the internet" "close or firewall them; only 22, 80 and 443 are needed"
        else
            pass HOST-010 "listening ports: ${open:-none}"
        fi
        if ss -Htln | grep -Eq ':(2375|2376)\b'; then
            fail HOST-011 "Docker API on a network port" "2375/2376 listening" "anyone who reaches it is root on this machine" "remove -H tcp:// from the Docker service and daemon.json"
        fi
    fi

    if command -v sshd >/dev/null && [[ $EUID -eq 0 ]]; then
        local cfg
        cfg=$(sshd -T 2>/dev/null || true)
        if grep -qi '^passwordauthentication yes' <<<"$cfg"; then
            warn HOST-012 "SSH accepts passwords" "" "password guessing from the internet" "use keys, then PasswordAuthentication no in /etc/ssh/sshd_config (test a key login first; doctor never changes SSH)"
        fi
        if grep -qi '^permitrootlogin yes' <<<"$cfg"; then
            warn HOST-012 "SSH allows root login with a password" "" "" "PermitRootLogin prohibit-password (or no)"
        fi
    fi
}

# --- docker -------------------------------------------------------------------
check_docker() {
    heading "Docker"
    if ! command -v docker >/dev/null; then
        fail DOCKER-001 "Docker is not installed" "" "nothing can run" "sudo deploy/fa init $(host_kind || echo desktop)"
        return
    fi
    local engine
    engine=$(docker version --format '{{.Server.Version}}' 2>/dev/null || true)
    if [[ -z $engine ]]; then
        fail DOCKER-001 "Docker does not answer" "$(docker version 2>&1 | tail -n1 | mask)" "nothing can run" "sudo systemctl start docker; or add your user to the docker group, or use sudo"
        return
    fi
    if version_ge "$engine" "$DOCKER_MIN"; then
        pass DOCKER-001 "Docker Engine $engine"
    else
        fail DOCKER-001 "Docker Engine too old" "$engine (need $DOCKER_MIN)" "compose files may not load" "sudo deploy/fa update apply --only docker"
    fi
    local compose
    compose=$(docker compose version --short 2>/dev/null || true)
    compose=${compose#v}
    if [[ -z $compose ]]; then
        fail DOCKER-002 "Docker Compose plugin missing" "" "the stack cannot start" "sudo apt-get install docker-compose-plugin (or deploy/fa init)"
    elif version_ge "$compose" "$COMPOSE_MIN"; then
        pass DOCKER-002 "Compose $compose"
    else
        fail DOCKER-002 "Compose too old" "$compose (need $COMPOSE_MIN)" "include and extends in the compose files fail" "sudo deploy/fa update apply --only docker"
    fi
    local buildx
    buildx=$(docker buildx version 2>/dev/null | awk '{print $2}' | sed 's/^v//; s/+.*//')
    if [[ -z $buildx ]]; then
        warn DOCKER-003 "buildx missing" "" "the image build uses BuildKit features; Pi cross-builds need buildx" "sudo apt-get install docker-buildx-plugin"
    else
        pass DOCKER-003 "buildx $buildx"
    fi
    local root free
    root=$(docker info --format '{{.DockerRootDir}}' 2>/dev/null || true)
    if [[ -n $root && -d $root ]]; then
        free=$(df -Pk "$root" | awk 'NR==2 { print int($4 / 1048576) }')
        if ((free < DISK_FAIL_GB)); then
            fail DOCKER-004 "Docker's disk is nearly full" "${free} GiB free in $root" "builds and upgrades fail" "scripts/docker-tidy.sh (this project only)"
        elif ((free < DISK_WARN_GB)); then
            warn DOCKER-004 "Docker's disk is getting full" "${free} GiB free in $root" "" "scripts/docker-tidy.sh"
        else
            pass DOCKER-004 "Docker disk ${free} GiB free"
        fi
    fi
    local members
    members=$(getent group docker | cut -d: -f4)
    if [[ -n $members ]]; then
        warn DOCKER-005 "users in the docker group" "$members" "each can become root on this machine through Docker" "keep it to admins: sudo gpasswd -d USER docker"
    fi
}

# --- settings -----------------------------------------------------------------
check_env() {
    heading "Settings (deploy/.env)"
    if [[ ! -f $ENV_FILE ]]; then
        fail ENV-001 "no settings file" "$ENV_FILE missing" "nothing can start" "sudo deploy/fa init desktop|pi|cloud"
        return
    fi
    pass ENV-001 "settings file $ENV_FILE"

    local mode owner
    mode=$(stat -c %a "$ENV_FILE"); owner=$(stat -c %U "$ENV_FILE")
    if [[ $mode == 600 || $mode == 400 ]]; then
        pass ENV-002 "settings file mode $mode, owner $owner"
    else
        fail ENV-002 "settings file readable by others" "mode $mode, owner $owner" "API keys, the tunnel token and the mail password are exposed to other users" "sudo chmod 600 $ENV_FILE"
    fi
    if ! [[ -r $ENV_FILE ]]; then
        skip ENV-003 "cannot read the settings file: run with sudo"
        return
    fi

    local known unknown dups
    known=$(sed -nE 's/^#? ?([A-Z][A-Z0-9_]*)=.*/\1/p' "$FA_DEPLOY/.env.example" | sort -u)
    known+=$'\n'"FA_HOST_KIND"$'\n'"FA_ACCESS"$'\n'"COMPOSE_PROFILES"
    unknown=$(sed -nE 's/^([A-Za-z_][A-Za-z0-9_]*)=.*/\1/p' "$ENV_FILE" | sort -u | grep -vxF -f <(printf '%s\n' "$known") || true)
    if [[ -n $unknown ]]; then
        warn ENV-003 "settings the server does not know" "$(tr '\n' ' ' <<<"$unknown")" "a misspelt name is silently ignored (the setting stays at its default)" "compare with deploy/.env.example and fix the spelling"
    else
        pass ENV-003 "every setting name is known"
    fi
    dups=$(sed -nE 's/^([A-Za-z_][A-Za-z0-9_]*)=.*/\1/p' "$ENV_FILE" | sort | uniq -d | tr '\n' ' ')
    [[ -n $dups ]] && warn ENV-004 "settings given twice" "$dups" "only the last line counts" "keep one line each"
    if grep -q $'\r' "$ENV_FILE"; then
        fail ENV-005 "Windows line endings" "" "values end in an invisible character; URLs and keys fail" "sed -i 's/\\r\$//' $ENV_FILE"
    fi

    local url
    url=$(setting FA_PUBLIC_URL)
    if [[ -z $url ]]; then
        fail ENV-006 "FA_PUBLIC_URL is empty" "" "the server will not start" "set the address the family opens, e.g. https://family.example.org"
    elif [[ $url =~ ^https://[A-Za-z0-9.-]+(:[0-9]+)?$ ]]; then
        pass ENV-006 "public address $url"
    elif [[ $url =~ ^http://(localhost|127\.0\.0\.1)(:[0-9]+)?$ ]]; then
        pass ENV-006 "public address $url (local trial: this machine only)"
    else
        fail ENV-006 "FA_PUBLIC_URL is not usable" "$url" "the server refuses it, or Google sign-in fails" "https://host with no path or trailing slash (http only for localhost)"
    fi

    local gid gsec
    gid=$(setting FA_GOOGLE_CLIENT_ID); gsec=$(setting FA_GOOGLE_CLIENT_SECRET)
    if [[ -z $gid && -z $gsec ]]; then
        fail ENV-007 "Google sign-in not set up" "FA_GOOGLE_CLIENT_ID and _SECRET empty" "nobody can sign in" "create an OAuth client (README section 4); redirect URI ${url:-<FA_PUBLIC_URL>}/auth/google/callback"
    elif [[ -z $gid || -z $gsec ]]; then
        fail ENV-007 "Google sign-in half set" "one of FA_GOOGLE_CLIENT_ID, FA_GOOGLE_CLIENT_SECRET is empty" "the server will not start" "set both"
    elif [[ $gid != *.apps.googleusercontent.com ]]; then
        warn ENV-007 "FA_GOOGLE_CLIENT_ID looks wrong" "does not end in .apps.googleusercontent.com" "sign-in fails" "copy the client id from Google Cloud, Credentials"
    else
        pass ENV-007 "Google client set (register ${url}/auth/google/callback)"
    fi

    [[ -n $(setting FA_ADMIN_EMAIL) ]] || warn ENV-008 "FA_ADMIN_EMAIL empty" "" "on a new install there is no first admin" "set it before the first start (ignored once members exist)"
    if [[ -z $(setting FA_BACKUP_RECIPIENT) ]]; then
        fail ENV-009 "FA_BACKUP_RECIPIENT empty" "" "backups cannot be encrypted, so none are made" "sudo deploy/fa-cli.sh setup prints it; or sudo deploy/fa-cli.sh key recipient"
    elif [[ $(setting FA_BACKUP_RECIPIENT) != age1* ]]; then
        fail ENV-009 "FA_BACKUP_RECIPIENT is not a backup public key" "" "backups fail" "it starts with age1; reprint with sudo deploy/fa-cli.sh key recipient"
    else
        pass ENV-009 "backup public key set"
    fi

    local tz
    tz=$(setting FA_TIMEZONE UTC)
    if [[ -f /usr/share/zoneinfo/$tz ]]; then pass ENV-010 "time zone $tz"
    else fail ENV-010 "unknown time zone" "$tz" "the server will not start" "an IANA name such as Europe/London (timedatectl list-timezones)"; fi

    # Pairs that must be set together.
    local h u p f
    h=$(setting FA_SMTP_HOST); u=$(setting FA_SMTP_USERNAME); p=$(setting FA_SMTP_PASSWORD); f=$(setting FA_SMTP_FROM)
    if [[ -z $h ]]; then
        pass ENV-011 "email off (FA_SMTP_HOST empty)"
    elif [[ -z $f ]]; then
        fail ENV-011 "FA_SMTP_FROM empty" "" "the server will not start with FA_SMTP_HOST set" "set the sender address"
    elif [[ -n $u && -z $p || -z $u && -n $p ]]; then
        fail ENV-011 "SMTP login half set" "one of FA_SMTP_USERNAME, FA_SMTP_PASSWORD is empty" "the server will not start" "set both or neither"
    else
        pass ENV-011 "email via $h"
    fi
    if [[ -n $(setting FA_LOCAL_MODEL_URL) && -z $(setting FA_LOCAL_MODEL) || -z $(setting FA_LOCAL_MODEL_URL) && -n $(setting FA_LOCAL_MODEL) ]]; then
        fail ENV-012 "local model half set" "FA_LOCAL_MODEL_URL and FA_LOCAL_MODEL must both be set or both empty" "the server will not start" "set both, or empty both"
    fi
    local cp
    cp=$(setting FA_CLOUD_PROVIDER anthropic)
    if [[ -z $(setting FA_CLOUD_API_KEY) && -n $(setting FA_CLOUD_PROVIDER)$(setting FA_CLOUD_MODEL)$(setting FA_CLOUD_URL) ]]; then
        fail ENV-013 "cloud model settings without a key" "FA_CLOUD_API_KEY empty" "the server will not start" "add the key or empty FA_CLOUD_PROVIDER, FA_CLOUD_MODEL, FA_CLOUD_URL"
    elif [[ -z $(setting FA_CLOUD_API_KEY) ]]; then
        pass ENV-013 "cloud AI off (no key): step 4 and research off; plugins carry on"
    elif [[ $cp != anthropic && $cp != openai && $cp != gemini ]]; then
        fail ENV-013 "unknown FA_CLOUD_PROVIDER" "$cp" "the server will not start" "anthropic, openai or gemini"
    elif [[ $cp != anthropic && -z $(setting FA_CLOUD_MODEL) ]]; then
        fail ENV-013 "FA_CLOUD_MODEL empty" "required for $cp" "the server will not start" "set the model name"
    else
        pass ENV-013 "cloud AI: $cp (key set; test it with --online)"
        [[ -z $(setting FA_AI_PRICING_FILE) ]] &&
            warn ENV-014 "no reviewed pricing file" "FA_AI_PRICING_FILE empty" "hosted AI steps stay off until prices are reviewed" "README section 5: copy pricing.json, check prices, name a reviewer"
    fi
    [[ -z $(setting FA_JEV_API_KEY) ]] && pass ENV-015 "Jev off (no key); plugins carry on"

    # compose file and host kind.
    local cf kind
    cf=$(compose_file); kind=$(host_kind)
    case $cf in
        compose.yaml | compose.cloud.yaml | compose.server.yaml) ;;
        *) fail ENV-016 "FA_COMPOSE_FILE not recognised" "$cf" "upgrade and start do not know what to run" "compose.yaml (tunnel), compose.cloud.yaml (Caddy) or compose.server.yaml (local trial)" ;;
    esac
    [[ -z $kind ]] && warn ENV-016 "FA_HOST_KIND not set" "" "doctor cannot apply the host's own checks" "add FA_HOST_KIND=desktop, pi or cloud (init sets it)"
    if [[ $cf == compose.yaml && -z $(setting TUNNEL_TOKEN) ]]; then
        fail ENV-017 "TUNNEL_TOKEN empty" "FA_COMPOSE_FILE=compose.yaml" "Compose refuses to start the tunnel" "paste the tunnel token (README section 3), or use compose.cloud.yaml on a VM"
    elif [[ $cf == compose.cloud.yaml && -n $(setting TUNNEL_TOKEN) ]]; then
        warn ENV-017 "TUNNEL_TOKEN set on a Caddy host" "" "if another host uses that tunnel, two servers would split the family's requests" "empty it (DECISIONS 896)"
    fi

    # AI addresses that fit the host (DECISIONS 895, 908).
    local lu su
    lu=$(setting FA_LOCAL_MODEL_URL); su=$(setting FA_SPEECH_URL)
    case $kind in
        cloud)
            if [[ -n $lu$su ]]; then
                fail ENV-018 "local AI set on a cloud VM" "FA_LOCAL_MODEL_URL or FA_SPEECH_URL set" "sensitive text could cross the internet unencrypted (DECISIONS 908)" "empty both on cloud"
            fi ;;
        pi)
            if [[ $lu == *//ollama:* || $su == *//speech:* ]]; then
                fail ENV-018 "AI addresses from the home server" "$lu $su" "ollama and speech do not exist on the Pi" "empty them, or use the desktop's LAN address (README section 12)"
            fi ;;
        desktop)
            if [[ ($lu == *//ollama:* || $su == *//speech:*) && $(setting COMPOSE_PROFILES) != *ai* ]]; then
                warn ENV-018 "AI servers named but the ai profile is off" "COMPOSE_PROFILES does not include ai" "deploy/fa start leaves them stopped" "add COMPOSE_PROFILES=ai to deploy/.env"
            fi ;;
    esac

    local err
    if err=$(dc config -q 2>&1); then
        pass ENV-019 "Compose accepts $cf with these settings"
    else
        fail ENV-019 "Compose rejects the configuration" "$(printf '%s' "$err" | mask | tail -n3 | tr '\n' ' ')" "nothing can start" "fix the setting named above"
    fi
}

# --- files and permissions -----------------------------------------------------
check_files() {
    heading "Folders and keys"
    local home data key backups uid
    home=$(setting FA_HOME /srv/family-assistant); data=$home/data
    key=$home/secrets/master.key; backups=$(setting FA_BACKUP_DIR /srv/family-assistant-backups)
    uid=$(setting FA_UID 10001)

    case $home in
        /tmp/* | /var/tmp/* | /dev/shm/*) fail FILES-001 "FA_HOME in a temporary folder" "$home" "data can be wiped at reboot" "use /srv/family-assistant" ;;
        "$FA_REPO"/*) fail FILES-001 "FA_HOME inside the git checkout" "$home" "data could be committed or deleted with the checkout" "use /srv/family-assistant" ;;
    esac
    if [[ ! -d $home ]]; then
        fail FILES-001 "FA_HOME missing" "$home" "nothing to run" "sudo deploy/fa init desktop|pi|cloud"
        return
    fi
    local d=$home bad=""
    while [[ $d != / ]]; do
        [[ $(stat -c %a "$d") =~ [2367]$ ]] && bad+="$d "
        d=$(dirname "$d")
    done
    if [[ -n $bad ]]; then
        fail FILES-001 "a folder above the data is writable by everyone" "$bad" "another user could swap folders and reach the data" "sudo chmod o-w $bad"
    else
        pass FILES-001 "FA_HOME $home"
    fi

    if [[ $EUID -ne 0 ]]; then
        skip FILES-002 "data folder ownership: run with sudo"
    elif [[ ! -d $data ]]; then
        fail FILES-002 "no data folder" "$data" "" "sudo deploy/fa init (or restore a backup)"
    else
        local m o
        m=$(stat -c %a "$data"); o=$(stat -c %u "$data")
        if [[ $o != "$uid" ]]; then
            fail FILES-002 "data folder has the wrong owner" "owner uid $o, server runs as $uid" "the server cannot write its database" "sudo chown -R $uid:$(setting FA_GID 10001) $data"
        elif [[ $m != 700 ]]; then
            fail FILES-002 "data folder open to others" "mode $m" "other users can read the database and attachments" "sudo chmod 700 $data"
        else
            pass FILES-002 "data folder owner $uid, mode 700"
        fi
        local loose
        loose=$(find "$data" -maxdepth 2 \( -type f -perm /077 \) -print 2>/dev/null | head -n5 | tr '\n' ' ')
        [[ -n $loose ]] && fail FILES-002 "data files readable by others" "$loose" "" "sudo chmod -R go-rwx $data"
    fi

    if [[ $EUID -ne 0 ]]; then
        skip FILES-003 "master key file: run with sudo"
    elif [[ ! -f $key ]]; then
        fail FILES-003 "no master key file" "$key" "the server cannot start or read sealed data" "new host: sudo deploy/fa-cli.sh setup; moved host: sudo deploy/fa-cli.sh key restore"
    else
        local m o s
        m=$(stat -c %a "$key"); o=$(stat -c %u "$key"); s=$(stat -c %s "$key")
        if [[ $s != 32 ]]; then
            fail FILES-003 "master key file is not 32 bytes" "$s bytes" "the server refuses it" "restore it from the recovery sheet: sudo deploy/fa-cli.sh key restore (move the bad file aside first)"
        elif [[ $m != 400 && $m != 600 ]]; then
            fail FILES-003 "master key file open to others" "mode $m" "anyone who reads it can open every sealed value" "sudo chmod 400 $key"
        elif [[ $o != "$uid" ]]; then
            fail FILES-003 "master key file has the wrong owner" "uid $o" "the server cannot read it" "sudo chown $uid $key"
        else
            pass FILES-003 "master key file present, mode $m"
        fi
        [[ $(stat -c %a "$(dirname "$key")") =~ ^7[05]0$|^700$ ]] ||
            warn FILES-003 "secrets folder mode" "$(stat -c %a "$(dirname "$key")")" "" "sudo chmod 700 $(dirname "$key")"
    fi

    # An unfinished master key rotation (DECISIONS 808): the server refuses
    # to start and backups refuse to run until it is finished.
    if [[ $EUID -ne 0 ]]; then
        skip FILES-006 "unfinished key rotation: run with sudo"
    elif [[ -e $data/rotate.pending ]]; then
        fail FILES-006 "a master key rotation is unfinished" "$data/rotate.pending" "the server will not start and backups refuse to run" "run the same command again with the server stopped: sudo deploy/fa-cli.sh key rotate (deploy/README.md section 2)"
    elif [[ -d $data ]]; then
        pass FILES-006 "no unfinished key rotation"
    fi

    if [[ ! -d $backups ]]; then
        fail FILES-004 "no backup folder" "$backups" "backups fail" "mount the backup disk there (README section 9)"
    else
        if [[ -d $data && $(stat -c %d "$backups") == $(stat -c %d "$data") ]]; then
            warn FILES-004 "backups on the same disk as the data" "$backups" "a disk failure loses both" "mount a second disk at FA_BACKUP_DIR (and turn on the Drive copy)"
        else
            pass FILES-004 "backup folder on its own disk"
        fi
        [[ $(stat -c %a "$backups") =~ [1-7]$ ]] &&
            warn FILES-004 "backup folder open to everyone" "mode $(stat -c %a "$backups")" "backups are encrypted, but their names and sizes show" "sudo chmod 750 $backups"
    fi

    # The scripts run as root from this checkout: nobody else may change them.
    local writable
    writable=$(find "$FA_DEPLOY" "$FA_REPO/scripts" -maxdepth 2 -perm /022 \( -type f -o -type d \) -print 2>/dev/null | head -n5 | tr '\n' ' ')
    if [[ -n $writable ]]; then
        fail FILES-005 "deploy scripts writable by group or others" "$writable" "they run as root: whoever can edit them can become root" "chmod -R go-w $FA_DEPLOY $FA_REPO/scripts"
    else
        pass FILES-005 "deploy scripts writable only by their owner ($(stat -c %U "$FA_DEPLOY"))"
    fi

    if [[ $EUID -eq 0 ]]; then
        local leaks
        # A whole key on one line (a saved key file), or a recovery sheet (its
        # heading; the key itself is printed in groups). Not the bare prefix,
        # which scripts that check for a key contain. grep finding nothing is
        # the good case, hence || true (set -e and pipefail are on).
        leaks=$( { find "$home" -maxdepth 2 -type f -size -1M -print0 2>/dev/null;
                   find "$FA_DEPLOY" -maxdepth 1 -type f -print0; } |
                 xargs -0 -r grep -lE '^2\. BACKUP SECRET KEY|AGE-SECRET-KEY-PQ-1[0-9A-Z]{50}' 2>/dev/null |
                 head -n3 | tr '\n' ' ' || true)
        if [[ -n $leaks ]]; then
            fail FILES-006 "backup secret key found on disk" "$leaks" "anyone with this machine can open every backup" "check the recovery sheet holds it, then shred -u the file"
        else
            pass FILES-006 "no backup secret key left on disk"
        fi
    fi

    local src crypt=false
    src=$(findmnt -no SOURCE --target "$home" 2>/dev/null || true)
    if [[ -n $src ]] && command -v lsblk >/dev/null && lsblk -s -no TYPE "$src" 2>/dev/null | grep -q crypt; then
        crypt=true
    fi
    if $crypt; then
        pass FILES-007 "data disk encrypted"
    else
        local why="a stolen disk exposes the database (sensitive fields stay sealed, but the key file is on the same disk)"
        [[ $(host_kind) == cloud ]] && why="the provider holds the disk; field encryption does not protect against them (DECISIONS 909)"
        [[ $(host_kind) == pi ]] && why="an SD card or USB disk is easy to take"
        warn FILES-007 "data disk not encrypted (or not detected)" "${src:-unknown device}" "$why" "LUKS full-disk encryption at OS install (docs/roles/security.md)"
    fi
}

# --- running stack --------------------------------------------------------------
check_run() {
    heading "Running"
    if ! command -v docker >/dev/null || [[ ! -r $ENV_FILE ]]; then
        skip RUN-001 "needs Docker and a readable settings file"
        return
    fi
    local cid health
    cid=$(dc ps -q fa-server 2>/dev/null || true)
    if [[ -z $cid ]]; then
        fail RUN-001 "fa-server is not running" "" "the family cannot use the app" "sudo deploy/fa start"
        return
    fi
    health=$(docker inspect -f '{{if .State.Health}}{{.State.Health.Status}}{{else}}{{.State.Status}}{{end}}' "$cid")
    if [[ $health == healthy ]]; then
        pass RUN-001 "fa-server healthy"
    elif [[ $health == starting ]]; then
        warn RUN-001 "fa-server is still starting" "" "" "wait a minute, then run doctor again"
    else
        fail RUN-001 "fa-server is $health" "" "requests fail" "deploy/fa logs; then the RUN-005 lines below"
    fi
    local port
    port=$(setting FA_LOCAL_PORT 8080)
    if curl -fsS -o /dev/null --max-time 5 "http://127.0.0.1:$port/api/health"; then
        pass RUN-002 "http://127.0.0.1:$port/api/health answers"
    else
        fail RUN-002 "no answer on 127.0.0.1:$port" "" "upgrade and health checks fail" "check FA_LOCAL_PORT and deploy/fa logs"
    fi

    local url
    url=$(setting FA_PUBLIC_URL)
    if [[ $url == https://* ]]; then
        local out
        if out=$(curl -fsS -o /dev/null -w '%{http_code}' --max-time 10 "$url/api/health" 2>&1); then
            pass RUN-003 "$url answers with a valid certificate"
        else
            fail RUN-003 "the public address does not answer" "$(mask <<<"$out")" "the family cannot reach the app" "tunnel: RUN-004 below; Caddy: DNS must point at this VM, ports 80/443 open"
        fi
    fi

    local cf
    cf=$(compose_file)
    if [[ $cf == compose.yaml ]]; then
        if dc logs --tail 300 cloudflared 2>/dev/null | grep -q 'Registered tunnel connection'; then
            pass RUN-004 "tunnel connected"
        else
            fail RUN-004 "tunnel not connected" "no 'Registered tunnel connection' in recent cloudflared logs" "the family cannot reach the app" "check TUNNEL_TOKEN; deploy/fa logs cloudflared"
            dc logs --tail 20 cloudflared 2>&1 | evidence
        fi
    elif [[ $cf == compose.cloud.yaml ]]; then
        if dc logs --tail 300 caddy 2>/dev/null | grep -qiE 'could not get certificate|obtaining certificate.*error|challenge failed'; then
            fail RUN-004 "Caddy cannot get a certificate" "" "browsers refuse the site" "DNS for the name in FA_PUBLIC_URL must point at this VM; ports 80 and 443 open"
            dc logs --tail 20 caddy 2>&1 | evidence
        else
            pass RUN-004 "Caddy reports no certificate errors"
        fi
    fi

    # Known error patterns in the server's recent log, each with its fix.
    local log n=0
    # Warnings and errors only: the server's INFO lines name settings such as
    # FA_SMTP_HOST when a feature is simply off.
    log=$(dc logs --tail 400 fa-server 2>/dev/null | grep -E ' (WARN|ERROR) |Error:' | mask || true)
    scan() {
        local pattern=$1 title=$2 fix=$3 hits
        hits=$(grep -ciE "$pattern" <<<"$log" || true)
        if ((hits > 0)); then
            n=$((n + 1))
            warn RUN-005 "$title" "$hits recent log line(s)" "" "$fix"
            grep -iE "$pattern" <<<"$log" | tail -n3 | evidence
        fi
    }
    scan 'master key|unseal|decrypt' "the master key does not open the data" "a key from another install? restore the right key: sudo deploy/fa-cli.sh key restore"
    scan 'permission denied|read-only file system' "the server cannot write a file" "sudo deploy/fa init --fix-permissions"
    scan 'database is locked|disk i/o error|no space left' "database or disk problem" "check free space (DOCKER-004); make sure only one server uses FA_HOME"
    scan 'invalid_grant|google sync needs' "a Google connection was revoked" "the member reconnects in Settings, Google"
    scan 'suspend' "a plugin was suspended after failures" "Settings, System: resume or roll back"
    scan 'smtp|mail.*(fail|error)' "email sending fails" "check FA_SMTP_*; doctor --online tests the mail server"
    if ((n == 0)); then pass RUN-005 "no known problems in the recent server log"; fi

    # Image older than the checkout?
    local created head img
    img=$IMAGE_REPO:$(setting FA_IMAGE_TAG local)
    created=$(docker image inspect -f '{{.Created}}' "$img" 2>/dev/null || true)
    head=$(git -C "$FA_REPO" log -1 --format=%cI 2>/dev/null || true)
    if [[ -n $created && -n $head && $(date -d "$head" +%s) -gt $(date -d "$created" +%s) ]]; then
        warn RUN-006 "the checkout is newer than the running image" "image $img built $created; checkout $head" "fixes in the checkout are not running yet" "sudo deploy/fa upgrade"
    elif [[ -n $created ]]; then
        pass RUN-006 "running image $img"
    fi
}

# --- backups --------------------------------------------------------------------
check_backup() {
    heading "Backups"
    if [[ -f /etc/cron.d/family-assistant ]] || { [[ $EUID -eq 0 ]] && crontab -l 2>/dev/null | grep -q 'fa-cli.sh backup'; }; then
        pass BACKUP-001 "nightly backup scheduled"
    else
        fail BACKUP-001 "no nightly backup scheduled" "" "a disk failure loses everything since the last manual backup" "sudo deploy/fa init (adds /etc/cron.d/family-assistant)"
    fi
    local dir newest age
    dir=$(setting FA_BACKUP_DIR /srv/family-assistant-backups)
    if [[ $EUID -ne 0 && ! -r $dir ]]; then
        skip BACKUP-002 "backup age: run with sudo"
        return
    fi
    newest=$(find "$dir" -maxdepth 1 -name 'fa-backup-*' -printf '%T@ %p\n' 2>/dev/null | sort -n | tail -n1)
    if [[ -z $newest ]]; then
        fail BACKUP-002 "no backups yet" "$dir is empty" "nothing to restore from" "sudo deploy/fa backup"
    else
        age=$(( ($(date +%s) - ${newest%%.*}) / 3600 ))
        if ((age > BACKUP_MAX_AGE_H)); then
            fail BACKUP-002 "last backup is old" "${age} h ago: ${newest#* }" "recent data is at risk" "look at the cron mail or /var/log/syslog; run sudo deploy/fa backup"
        else
            pass BACKUP-002 "last backup ${age} h ago"
        fi
    fi
    local drill
    drill=$(grep -h 'restore drill passed' "$(setting FA_HOME /srv/family-assistant)/ops.log" 2>/dev/null | tail -n1 | cut -d' ' -f1 || true)
    if [[ -z $drill ]]; then
        warn BACKUP-003 "no restore drill recorded" "" "an untested backup may not restore" "sudo deploy/fa backup drill (monthly: docs/operations/MAINTENANCE.md); restore into a scratch folder"
    elif (( ($(date +%s) - $(date -d "$drill" +%s)) / 86400 > 100 )); then
        warn BACKUP-003 "last restore drill over 100 days ago" "$drill" "" "docs/operations/MAINTENANCE.md, monthly drill"
    else
        pass BACKUP-003 "restore drill on $drill"
    fi
}

# --- plugins --------------------------------------------------------------------
check_plugins() {
    heading "Plugins"
    if ! server_running; then
        skip PLUGIN-001 "server not running"
        return
    fi
    local out
    if ! out=$(in_server fa-cli plugin list --data-dir /data 2>&1); then
        warn PLUGIN-001 "cannot list plugins" "$(mask <<<"$out" | tail -n1)" "" "deploy/fa logs"
        return
    fi
    evidence <<<"$out"
    local missing pending failed newer
    missing=$(grep -c 'not installed' <<<"$out" || true)
    pending=$(grep -c 'approve in Settings' <<<"$out" || true)
    failed=$(grep -c 'install failed' <<<"$out" || true)
    newer=$(grep -c 'in the image: deploy/fa plugins install' <<<"$out" || true)
    ((missing)) && warn PLUGIN-001 "plugins in the image but not installed" "$missing" "the family cannot turn them on" "sudo deploy/fa plugins install"
    ((newer)) && warn PLUGIN-002 "newer plugin versions in the image" "$newer" "" "sudo deploy/fa plugins install"
    if ((pending)); then
        warn PLUGIN-003 "plugin versions waiting for approval" "$pending" "they do not run until approved (an upgrade keeps the old version meanwhile)" "an admin approves in Settings, System"
    fi
    ((failed)) && fail PLUGIN-004 "plugin installs failed" "$failed" "" "Settings, System shows why"
    if ((missing + pending + failed + newer == 0)); then pass PLUGIN-001 "plugins up to date ($(($(wc -l <<<"$out") - 1)) listed)"; fi
    return 0
}

# --- AI -----------------------------------------------------------------------
check_ai() {
    heading "Local and hosted AI"
    local lu
    lu=$(setting FA_LOCAL_MODEL_URL)
    if [[ $(host_kind) == desktop && $(setting COMPOSE_PROFILES) == *ai* ]]; then
        if [[ -e /dev/kfd && -d /dev/dri ]]; then
            pass AI-001 "GPU devices present (/dev/kfd, /dev/dri)"
        else
            warn AI-001 "no AMD GPU devices" "/dev/kfd or /dev/dri missing" "the model runs on the CPU, slowly" "install the AMD driver (README section 11), or use the host fallback"
        fi
        if server_running; then
            local models wanted
            wanted=$(setting FA_LOCAL_MODEL)
            models=$(dc exec -T ollama ollama list 2>/dev/null | awk 'NR>1 {print $1}' || true)
            if [[ -z $models ]]; then
                fail AI-002 "the language model server has no models" "" "step 2 is unavailable" "sudo deploy/fa ai update"
            elif [[ -n $wanted ]] && ! grep -qxE "${wanted}(:latest)?" <<<"$models"; then
                fail AI-002 "FA_LOCAL_MODEL is not downloaded" "$wanted; have: $(tr '\n' ' ' <<<"$models")" "step 2 is unavailable" "sudo deploy/fa ai update"
            else
                pass AI-002 "language models: $(tr '\n' ' ' <<<"$models")"
            fi
        fi
    elif [[ $(host_kind) == pi && -n $lu ]]; then
        if curl -fsS -o /dev/null --max-time 5 "${lu%/}/models"; then
            pass AI-003 "the AI host answers at $lu"
        else
            warn AI-003 "the AI host does not answer" "$lu" "step 2 and voice are unavailable (plugins carry on)" "is the desktop on? deploy/compose.ai-host.yaml running? firewall allows this Pi?"
        fi
    fi
    if $ONLINE; then
        if server_running; then
            local out rc=0
            out=$(in_server fa-cli ai check 2>&1) || rc=$?
            evidence <<<"$out"
            local line
            while IFS= read -r line; do
                case $line in
                    ok*) pass AI-004 "${line#ok }" ;;
                    off*) pass AI-004 "${line#off }" ;;
                    warn*) warn AI-004 "${line#warn }" "" "" "" ;;
                    fail*) fail AI-004 "${line#fail }" "" "" "" ;;
                esac
            done <<<"$(mask <<<"$out")"
            ((rc == 0)) || true
        else
            skip AI-004 "AI key checks need the server running"
        fi
        local h port
        h=$(setting FA_SMTP_HOST); port=$(setting FA_SMTP_PORT 587)
        if [[ -n $h ]] && command -v openssl >/dev/null; then
            local tls=(-starttls smtp)
            [[ $(setting FA_SMTP_TLS starttls) == tls ]] && tls=()
            if timeout 10 openssl s_client "${tls[@]}" -connect "$h:$port" -servername "$h" -verify_return_error </dev/null >/dev/null 2>&1; then
                pass NET-001 "mail server $h:$port accepts TLS with a valid certificate"
            else
                fail NET-001 "mail server TLS failed" "$h:$port" "email is not sent" "check FA_SMTP_HOST, FA_SMTP_PORT, FA_SMTP_TLS"
            fi
        fi
    else
        skip AI-004 "AI keys and mail server: add --online to test them (no cost)"
    fi
}

cmd_doctor() {
    local only="host,docker,env,files,run,backup,plugins,ai" report=false
    while (($#)); do
        case $1 in
            --verbose | -v) FA_VERBOSE=true ;;
            --online) ONLINE=true ;;
            --report) report=true ;;
            --only) only=$2; shift ;;
            -h | --help) doctor_usage; return 0 ;;
            *) die "doctor: unknown option $1 (see deploy/fa doctor --help)" ;;
        esac
        shift
    done
    if $report; then
        local dir file
        dir=$(setting FA_HOME /srv/family-assistant)/reports
        mkdir -p "$dir" && chmod 700 "$dir"
        file=$dir/doctor-$(date -u +%Y%m%dT%H%M%SZ).txt
        # Re-run without --report, sending a copy (no colours, masked) to the file.
        local args=(doctor --only "$only")
        $ONLINE && args+=(--online)
        $FA_VERBOSE && args+=(--verbose)
        local rc=0
        NO_COLOR=1 "$FA_DEPLOY/fa" "${args[@]}" 2>&1 | mask | tee "$file" || rc=${PIPESTATUS[0]}
        chmod 600 "$file"
        note "report written to $file"
        return "$rc"
    fi
    note "Family Assistant doctor — $(date -u +%Y-%m-%dT%H:%M:%SZ), host kind: $(host_kind || true)"
    [[ $EUID -eq 0 ]] || note "${C_DIM}(not root: some checks are skipped; run with sudo for all)${C_OFF}"
    local area
    for area in ${only//,/ }; do
        case $area in
            host) check_host ;; docker) check_docker ;; env) check_env ;; files) check_files ;;
            run) check_run ;; backup) check_backup ;; plugins) check_plugins ;; ai) check_ai ;;
            *) die "doctor: unknown area $area" ;;
        esac
    done
    summary
    ((N_FAIL == 0))
}
