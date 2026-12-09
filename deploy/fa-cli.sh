#!/usr/bin/env bash
# Runs fa-cli from the fa-server image: as root (so it can read the server's
# files and hand new ones to FA_UID), with no network (except for the Google
# Drive commands, below), and with host folders mounted at the same paths so
# messages name real paths. Run it with sudo.
#
#   sudo deploy/fa-cli.sh setup                 # master key, backup key, recovery sheet
#   sudo deploy/fa-cli.sh backup                # one backup now, then prune
#   sudo deploy/fa-cli.sh restore --from FILE   # FILE must be inside FA_BACKUP_DIR
#   sudo deploy/fa-cli.sh drive list            # backups in the Google Drive folder
#   sudo deploy/fa-cli.sh restore --drive --grant-data-dir DIR   # fetch the newest from Drive, then restore
#   sudo deploy/fa-cli.sh key restore           # master key file from the sheet
#   sudo deploy/fa-cli.sh admin grant EMAIL     # make EMAIL an admin when every admin is locked out
#   sudo deploy/fa-cli.sh key rotate            # new master key, re-encrypts all data (server stopped; README section 2)
#   sudo deploy/fa-cli.sh prune [--dry-run]     # delete finished work older than 90 days (the server also does it daily)
#   sudo deploy/fa-cli.sh member export m_ID --out DIR/file.tar   # DIR inside FA_HOME or FA_BACKUP_DIR; unencrypted
#   sudo deploy/fa-cli.sh member delete m_ID    # asks for the member's name
#   sudo deploy/fa-cli.sh --help
#
# Settings are read from deploy/.env (or FA_ENV_FILE); without it the
# defaults below apply, which is the case on a new host before a restore.
# Flags given on the command line override them.
#
# Google Drive (README sections 9 and 10): `backup` also copies to Drive when
# FA_BACKUP_DRIVE=true is in the settings file (or --drive is given), and
# `drive ...` and `restore --drive` always talk to Drive. Only those get
# network access (and the Google client id and secret from the settings
# file); every other command still runs with no network.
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

# Does this command talk to Google Drive?
uses_drive=false
case ${1:-} in
    drive) uses_drive=true ;;
    backup) [[ $(setting FA_BACKUP_DRIVE false) == true ]] && uses_drive=true ;;
esac
case ${1:-} in
    backup | restore) for a in "$@"; do [[ $a == --drive ]] && uses_drive=true; done ;;
esac

mkdir -p "$backup_dir"
chmod 700 "$backup_dir"

args=(
    --rm -i --user 0:0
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
if $uses_drive; then
    # Default bridge network; the secret is passed by name so it is not on a command line.
    export FA_GOOGLE_CLIENT_ID FA_GOOGLE_CLIENT_SECRET
    FA_GOOGLE_CLIENT_ID=$(setting FA_GOOGLE_CLIENT_ID "")
    FA_GOOGLE_CLIENT_SECRET=$(setting FA_GOOGLE_CLIENT_SECRET "")
    args+=(-e FA_GOOGLE_CLIENT_ID -e FA_GOOGLE_CLIENT_SECRET)
    [[ $(setting FA_BACKUP_DRIVE false) == true ]] && args+=(-e FA_BACKUP_DRIVE=true)
else
    args+=(--network none)
fi
[[ -n $recipient ]] && args+=(-e "FA_BACKUP_RECIPIENT=$recipient")
# Configuration in the backup: the settings file, when there is one.
[[ -f $env_file ]] && args+=(-v "$env_file:$env_file:ro" -e "FA_BACKUP_CONFIG=$env_file")
[[ -t 0 && -t 1 ]] && args+=(-t)

exec docker run "${args[@]}" "$image" "$@"
