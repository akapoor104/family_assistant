# Maintenance

What runs by itself, and the few minutes a week and a month that keep a host
safe. Commands: [cheatsheets/operator.md](../cheatsheets/operator.md).

## Calendar

| When | What | Command | Takes |
|---|---|---|---|
| Nightly, by itself | Encrypted backup, pruned to 7 daily, 4 weekly, 12 monthly | cron 02:30 (`init`) | — |
| Daily, by itself | Server housekeeping (old events, read inbox, expired sessions) | the server | — |
| Daily, by itself | OS security updates (if turned on in `init`) | unattended-upgrades | — |
| **Weekly** | Health check, updates waiting | `sudo deploy/fa doctor` then `sudo deploy/fa update` | 2 min |
| **Monthly** | Prove a backup opens (needs the recovery sheet) | `sudo deploy/fa backup drill` | 5 min |
| **Monthly** | Apply updates | `sudo deploy/fa update apply` | 10 min |
| **Monthly** | Test outside services (AI keys, mail, public address) | `sudo deploy/fa doctor --online` | 1 min |
| Quarterly | Look at Settings, System (suspended plugins, dead letters) and AI budget | the app | 5 min |
| Quarterly | Copy one backup off-site (or check the Drive copy) | `deploy/fa-cli.sh drive list` | 5 min |
| Yearly | Review the data packs (tax figures, intervals) and record the reviewer | DECISIONS open items | 30 min |
| Yearly | Review `deploy/versions.env` (supported OS, minimum versions) | edit and commit | 10 min |
| Yearly | Check the recovery sheet is legible and where you think it is | — | 2 min |
| When an admin leaves | Remove their Docker group membership and SSH key; rotate API keys they saw | — | — |
| If the key may have leaked | Rotate the master key | `sudo deploy/fa-cli.sh key rotate` (README §2) | 10 min |

Each command writes a line to `FA_HOME/ops.log` (mode 600): a record of
what was done and when, never secrets.

## How updates work

`sudo deploy/fa update` (same as `update check`) looks for updates in six
areas and changes nothing. `sudo deploy/fa update apply [--only AREA]`
applies them, asking before each area.

| Area | Found by | Applied by | Way back |
|---|---|---|---|
| `app` | `git fetch`: new commits on the tracked branch; image older than the checkout | `git pull --ff-only` as the checkout's owner, then `upgrade.sh`: backup, build, start, health check | `sudo deploy/fa rollback`: previous image plus the backup taken just before |
| `plugins` | Image versions newer than the installed ones | `deploy/fa plugins install`; new permissions wait for an admin | Settings, System: roll back (keeps a pre-migration snapshot) |
| `os` | `apt-get update`, upgradable packages, security count | `apt-get upgrade` with Docker's packages held back | Packages rarely need undoing; a reboot finishes kernel updates |
| `docker` | Docker packages with a newer candidate | `apt-get install --only-upgrade`; waits for the server to be healthy again | `apt-get install docker-ce=<old version>` |
| `images` | Pinned tag rebuilt upstream (digest moved), or a newer release on Docker Hub | Sets `FA_<NAME>_IMAGE` in `deploy/.env`, pulls, restarts that service; switches back by itself if it does not start | Remove the line from `deploy/.env`, `sudo deploy/fa start` |
| `models` | Ollama has no "newer build" call; a re-pull downloads only changed layers | `deploy/fa ai update`: pulls the language and speech models, then `ai check` | `sudo deploy/fa ai use <previous model>` |

Newer **releases** of images (not just rebuilds) are reported with the
command to apply them, because a release can change behaviour: read its
notes first. The project's own pins move with the code:
`scripts/pin-images.sh` after changing a tag (see
[developer cheat sheet](../cheatsheets/developer.md)).

**Changing the language model.** `sudo deploy/fa ai use qwen3:8b` downloads
it, switches `FA_LOCAL_MODEL`, restarts the server and checks it; the line it
prints tells you how to go back.

## Upgrading the app

```sh
sudo deploy/fa update --only app          # what is new
sudo deploy/fa update apply --only app    # backup, pull, build, start, health check
sudo deploy/fa plugins install            # plugin versions the new image carries
sudo deploy/fa doctor
```

On a Raspberry Pi, building takes long; cross-build on the desktop instead
([deploy/README.md §12](../../deploy/README.md#12-raspberry-pi-hosting-phase-h2-optional)),
then `sudo deploy/fa upgrade <tag>` uses the loaded image.

## Rolling back

```sh
sudo deploy/fa rollback        # previous image + the backup taken by the last upgrade
```

Anything entered between that backup and the rollback is lost; the failed
version's data is kept aside (the command says where). A single plugin is
rolled back in Settings, System, without touching the rest.

## Restore drill

`sudo deploy/fa backup drill [FILE]` restores the newest backup (or FILE)
into a scratch folder under `FA_HOME`, opens it with the master key, checks
every sealed value, then deletes the scratch copy. It asks for the backup
secret key from the recovery sheet, so it also proves the sheet works. A
passed drill is recorded in `ops.log`, and `doctor` warns (BACKUP-003) after
100 days without one.
