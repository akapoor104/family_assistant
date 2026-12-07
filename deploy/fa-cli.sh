#!/usr/bin/env bash
# Runs fa-cli from the fa-server image: as root (so it can read the server's
# files and hand new ones to FA_UID), with no network, and with host folders
# mounted at the same paths so messages name real paths. Run it with sudo.
#
#   sudo deploy/fa-cli.sh setup                 # master key, backup key, recovery sheet
#   sudo deploy/fa-cli.sh backup                # one backup now, then prune
#   sudo deploy/fa-cli.sh restore --from FILE   # FILE must be inside FA_BACKUP_DIR
#   sudo deploy/fa-cli.sh key restore           # master key file from the sheet
#   sudo deploy/fa-cli.sh admin grant EMAIL     # make EMAIL an admin when every admin is locked out
#   sudo deploy/fa-cli.sh --help
#
# Settings are read from deploy/.env (or FA_ENV_FILE); without it the
# defaults below apply, which is the case on a new host before a restore.
# Flags given on the command line override them.
set -euo pipefail

here=$(cd "$(dirname "$0")" && pwd)
env_file=${FA_ENV_FILE:-$here/.env}

# Value of KEY in the settings file, without surrounding quotes, or $2.
setting() {
    local v=""
    if [[ -r $env_file ]]; then
        v=$(sed -n "s/^$1=//p" "$env_file" | tail -n1)
        v=${v%\"}; v=${v#\"}; v=${v%\'}; v=${v#\'}
    fi
    printf '%s' "${v:-$2}"
}

home=$(setting FA_HOME /srv/family-assistant)
uid=$(setting FA_UID 10001)
gid=$(setting FA_GID 10001)
backup_dir=$(setting FA_BACKUP_DIR /srv/family-assistant-backups)
recipient=$(setting FA_BACKUP_RECIPIENT "")
image=family-assistant/fa-server:$(setting FA_IMAGE_TAG local)

mkdir -p "$backup_dir"
chmod 700 "$backup_dir"

args=(
    --rm -i --user 0:0 --network none
    --read-only --tmpfs /tmp
    --cap-drop ALL --cap-add CHOWN --cap-add DAC_OVERRIDE --cap-add FOWNER
    --security-opt no-new-privileges:true
    --entrypoint /usr/local/bin/fa-cli
    -v "$home:$home"
    -v "$backup_dir:$backup_dir"
    -v "$here:$here"
    -e "FA_DATA_DIR=$home/data"
    -e "FA_MASTER_KEY_FILE=$home/secrets/master.key"
    -e "FA_OWNER=$uid:$gid"
    -e "FA_BACKUP_DIR=$backup_dir"
    -e "FA_CONFIG_DIR=$here"
)
[[ -n $recipient ]] && args+=(-e "FA_BACKUP_RECIPIENT=$recipient")
# Configuration in the backup: the settings file, when there is one.
[[ -f $env_file ]] && args+=(-v "$env_file:$env_file:ro" -e "FA_BACKUP_CONFIG=$env_file")
[[ -t 0 && -t 1 ]] && args+=(-t)

exec docker run "${args[@]}" "$image" "$@"
