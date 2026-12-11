# Troubleshooting

Start with `sudo deploy/fa doctor --verbose` (add `--online` to test outside
services). Every problem it prints has an **id**, what it **found**, the
**impact** and a **fix**. This page explains each id. `--report` saves the
output, secrets and emails masked, to `FA_HOME/reports/` to share with
whoever helps you.

## By symptom

| Symptom | Run | Look at |
|---|---|---|
| The site does not open | `sudo deploy/fa doctor --only run` | RUN-001 to RUN-004 |
| "Sign in" fails | `doctor --only env` | ENV-006, ENV-007, HOST-005 (clock) |
| The server will not start | `deploy/fa logs`, then `doctor --only env,files` | ENV-*, FILES-002, FILES-003, RUN-005 |
| No email arrives | `doctor --online --only env,ai` | ENV-011, NET-001 |
| The AI says "unavailable" | `deploy/fa ai check` | AI-*, ENV-013, ENV-014 |
| Voice button missing | `deploy/fa ai status` | FA_SPEECH_URL (empty hides it), AI-002 |
| A plugin is missing or old | `deploy/fa plugins list` | PLUGIN-* |
| The admin was told "backup is old" | `doctor --only backup` | BACKUP-* |
| After an upgrade things broke | `sudo deploy/fa rollback` | [MAINTENANCE.md](MAINTENANCE.md#rolling-back) |

## Host (HOST-)

| Id | Means | Fix |
|---|---|---|
| HOST-001 | OS not in the tested list (`deploy/versions.env`) | A warning only. Use Ubuntu 22.04/24.04/26.04 or Debian 12/13 to be safe |
| HOST-002 | Not 64-bit x86 or ARM | Install a 64-bit OS; no 32-bit image exists |
| HOST-003 | Little memory, or a build here may run out | `FA_BUILD_JOBS=2` in `deploy/.env`, or cross-build (README §12) |
| HOST-004 | Pi 5 16 KB page kernel (unverified with this image) | If the server misbehaves: `kernel=kernel8.img` in `/boot/firmware/config.txt`, reboot |
| HOST-005 | Clock not synchronised | `sudo timedatectl set-ntp true`. Sign-in tokens and TLS need the right time |
| HOST-006 | OS updates waiting | `sudo deploy/fa update apply --only os` |
| HOST-007 | Automatic security updates off | `sudo deploy/fa init <kind>` offers them |
| HOST-008 | Reboot needed | Reboot when quiet; the stack restarts by itself |
| HOST-009 | Firewall off | `init` offers `ufw` (SSH only; plus 80/443 on cloud) |
| HOST-010 | Ports open on public addresses (cloud) | Close or firewall anything but 22, 80, 443 |
| HOST-011 | Docker API on a network port | Remove `-H tcp://` from Docker's service; this is root for anyone who reaches it |
| HOST-012 | SSH allows passwords or root login | Use keys, then `PasswordAuthentication no`. Test a key login first; the scripts never change SSH |

## Docker (DOCKER-)

| Id | Means | Fix |
|---|---|---|
| DOCKER-001 | Docker missing, not answering, or too old | `sudo deploy/fa init <kind>` installs it; `sudo systemctl start docker`; `update apply --only docker` |
| DOCKER-002 | Compose missing or older than `COMPOSE_MIN` | as DOCKER-001 |
| DOCKER-003 | buildx missing | `sudo apt-get install docker-buildx-plugin` |
| DOCKER-004 | Docker's disk filling | `scripts/docker-tidy.sh` (this project's images only) |
| DOCKER-005 | Users in the `docker` group | Each is root-equivalent. Prefer `sudo deploy/fa`; remove with `sudo gpasswd -d USER docker` |

## Settings (ENV-)

| Id | Means | Fix |
|---|---|---|
| ENV-001 | No `deploy/.env` | `sudo deploy/fa init <kind>` |
| ENV-002 | `deploy/.env` readable by others | `sudo chmod 600 deploy/.env` |
| ENV-003 | A setting name the server does not know | Usually a typo (`FA_SMPT_HOST`): compare with `deploy/.env.example` |
| ENV-004 | A setting given twice | Only the last counts; keep one |
| ENV-005 | Windows line endings | `sudo sed -i 's/\r$//' deploy/.env` |
| ENV-006 | `FA_PUBLIC_URL` empty or unusable | `https://name` with no path or trailing slash; `http://` only for localhost |
| ENV-007 | Google client missing, half set or malformed | README §4; register `<FA_PUBLIC_URL>/auth/google/callback` |
| ENV-008 | No first admin email | Set `FA_ADMIN_EMAIL` before the first start |
| ENV-009 | No backup public key | `sudo deploy/fa-cli.sh key recipient` prints it from the sheet |
| ENV-010 | Unknown time zone | An IANA name: `timedatectl list-timezones` |
| ENV-011 | Email settings incomplete | `FA_SMTP_FROM` with a host; username and password both or neither |
| ENV-012 | Local model half set | `FA_LOCAL_MODEL_URL` and `FA_LOCAL_MODEL` together |
| ENV-013 | Cloud AI settings incomplete | Key plus provider; model required for `openai` and `gemini` |
| ENV-014 | No reviewed pricing file | Hosted AI stays off until a person reviews prices (README §5) |
| ENV-015 | Jev off | Information only |
| ENV-016 | `FA_COMPOSE_FILE` or `FA_HOST_KIND` wrong or missing | `compose.yaml` (tunnel), `compose.cloud.yaml` (Caddy), `compose.server.yaml` (local trial) |
| ENV-017 | Tunnel token missing (tunnel host) or present (Caddy host) | README §3; on a Caddy host empty it (DECISIONS 896) |
| ENV-018 | AI addresses that do not fit this host | Cloud: empty them (DECISIONS 908). Pi: empty, or the desktop's LAN address. Desktop: `COMPOSE_PROFILES=ai` |
| ENV-019 | Compose rejects the configuration | The message names the setting |

## Folders and keys (FILES-)

| Id | Means | Fix |
|---|---|---|
| FILES-001 | `FA_HOME` missing, temporary, in the checkout, or under a folder anyone can write | `init`; or move it (e.g. `/srv/family-assistant`) |
| FILES-002 | Data folder or files with the wrong owner or open to others | `sudo deploy/fa init --fix-permissions` |
| FILES-003 | Master key missing, wrong size, open or wrong owner | New host: `fa-cli.sh setup`. Moved host: `fa-cli.sh key restore` (from the sheet). Then `init --fix-permissions` |
| FILES-004 | Backup folder missing, on the data disk, or open | Mount a second disk at `FA_BACKUP_DIR`; `chmod 750` |
| FILES-005 | Deploy scripts writable by others | `chmod -R go-w deploy scripts`. They run as root |
| FILES-006 | A master key rotation is unfinished (`data/rotate.pending`); the server will not start and backups refuse | Stop the server and run `sudo deploy/fa-cli.sh key rotate` again: it finishes the rotation (`deploy/README.md` section 2). Never delete the marker by hand |
| FILES-006 | A backup secret key lies on disk | Check the sheet has it, then `shred -u FILE` |
| FILES-007 | Data disk not encrypted (or not detected) | LUKS at OS install; strongly advised on cloud and Pi ([security](../roles/security.md)) |

## Running (RUN-)

| Id | Means | Fix |
|---|---|---|
| RUN-001 | `fa-server` not running or not healthy (a warning while it is still starting, for a minute after start, restart or rollback) | `sudo deploy/fa start`; `deploy/fa logs`; if starting, run doctor again in a minute |
| RUN-002 | No answer on `127.0.0.1:FA_LOCAL_PORT` | Port in use by something else? `ss -tlnp` |
| RUN-003 | Public address not answering, or certificate invalid | Tunnel: RUN-004. Caddy: DNS points here, 80/443 open |
| RUN-004 | Tunnel not connected, or Caddy has no certificate | Token correct? `deploy/fa logs cloudflared` / `deploy/fa logs caddy` |
| RUN-005 | A known problem in the server's recent warning and error lines | The line names it: wrong master key, permissions, disk, Google grant revoked, plugin suspended, mail |
| RUN-006 | The checkout is newer than the running image | `sudo deploy/fa upgrade` |

## Backups (BACKUP-)

| Id | Means | Fix |
|---|---|---|
| BACKUP-001 | No nightly backup scheduled | `init` adds `/etc/cron.d/family-assistant` |
| BACKUP-002 | No backup yet, or older than 36 hours | `/var/log/fa-backup.log`; `sudo deploy/fa backup` |
| BACKUP-003 | No restore drill in 100 days, or the drill failed | `sudo deploy/fa backup drill` (needs the sheet) |

## Plugins (PLUGIN-) and AI (AI-, NET-)

| Id | Means | Fix |
|---|---|---|
| PLUGIN-001 | In the image but not installed | `sudo deploy/fa plugins install` |
| PLUGIN-002 | Newer version in the image | `sudo deploy/fa plugins install` |
| PLUGIN-003 | A version waits for approval | Settings, System: approve |
| PLUGIN-004 / PLUGIN-INSTALL | An install failed | Settings, System shows why; `fa-cli plugin validate` output |
| AI-001 | No AMD GPU devices | README §11 (driver, or the host fallback) |
| AI-002 | Language model not downloaded | `sudo deploy/fa ai update` |
| AI-003 | The Pi cannot reach the desktop's AI | Desktop on? `compose.ai-host.yaml` running? Firewall allows the Pi? |
| AI-004 | A configured AI step fails its free check | The line says which: key refused → new key; unreachable → URL; model missing → `ai update` or `FA_CLOUD_MODEL` |
| NET-001 | Mail server TLS fails | `FA_SMTP_HOST`, `FA_SMTP_PORT`, `FA_SMTP_TLS` |

## init and update lines (INIT-, UPD-)

`init` and `update` report each step the same way. A FAIL there stops that
step only; fix it and run the command again (both skip what is done).
UPD-APP "local changes" means files in the checkout were edited: settings
belong in `deploy/.env` (ignored by git), not in tracked files.

## Still stuck

`sudo deploy/fa doctor --verbose --online --report` and share the report file
(it holds no secrets). The detailed reference is
[deploy/README.md, Troubleshooting](../../deploy/README.md#troubleshooting).
