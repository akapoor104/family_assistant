# Deploying Family Assistant (hosting phases H1, H2 and H3)

This covers the home server (H1, the Framework Desktop), the optional Raspberry Pi (H2, section 12) and a cloud VM (H3, section 13). One machine runs two containers with Docker Compose:

| Service | What it does |
|---|---|
| `fa-server` | The server and the web app. Data in `FA_HOME/data`, master key in `FA_HOME/secrets/master.key`. Listens on `127.0.0.1:8080` on the host, for checks only |
| `cloudflared` | Cloudflare Tunnel. Members reach the server only through it, over HTTPS. No router port is opened |

Two optional containers, a local language model and a speech server, are described in section 11. Backups and restore run with `fa-cli`, which is in the same image (sections 2, 9 and 10).

**Short path.** `sudo deploy/fa init desktop|pi|cloud` does sections 1, 2, 5 and 9 for you (asking before each change), `sudo deploy/fa doctor` checks everything here, and `sudo deploy/fa update` keeps the host, images, models and plugins current. Start with [docs/operations/GETTING_STARTED.md](../docs/operations/GETTING_STARTED.md); this file is the reference behind each step.

## Files here

| File | Purpose |
|---|---|
| `Dockerfile` | Builds the `fa-server` image (web app, plugins as WebAssembly in `/app/plugins` with `index.json`, then server and `fa-cli`, then a slim runtime). Build context is the repository root |
| `Dockerfile.dockerignore` | Keeps the build context to `Cargo.*`, `crates/`, `plugins/`, `wit/`, `schemas/`, `web/` and the two plugin bundle scripts |
| `compose.yaml` | The two services: includes `compose.server.yaml` and adds the tunnel |
| `compose.server.yaml` | The `fa-server` service, shared by `compose.yaml` and `compose.cloud.yaml`; includes `compose.ai.yaml`. Not used on its own |
| `compose.cloud.yaml` | A cloud VM without a tunnel: `fa-server` and Caddy, which serves HTTPS on ports 80 and 443 (section 13) |
| `Caddyfile` | Caddy's settings for `compose.cloud.yaml` |
| `compose.ai.yaml` | The optional local AI servers, profile `ai` (section 11) |
| `compose.ai-host.yaml` | The AI servers alone, published on the LAN, for a Pi that uses this machine's models (section 12) |
| `.env.example` | All settings and secrets, in one file. Copy to `.env` |
| `fa-cli.sh` | Runs `fa-cli` (setup, backup, restore) from the image with the settings in `.env`. Run with `sudo` |
| `upgrade.sh` | Upgrade with a backup first, a bounded health check, and rollback (section 8). Run with `sudo` |
| `ai-setup.sh` | Local AI helper: `pull` models, `check` health, `gpu` check (section 11) |
| `smoke-test.sh` | Builds the image, starts it with a throwaway key, checks it answers and takes a backup. CI runs it on every pull request, for amd64 and arm64 |
| `restore-test.sh` | A backup made by one image is restored and served by another (CI: home-server amd64 to Pi arm64; section 12) |
| `cloud-test.sh` | A home-server backup restored and served by `compose.cloud.yaml` over HTTPS, then backed up again (CI; section 13) |
| `fa` | The front door: `init`, `doctor`, `start`/`stop`/`restart`/`status`/`logs`, `update`, `upgrade`/`rollback`, `backup`/`backup drill`/`restore`, `plugins`, `ai`. Calls the scripts above; `deploy/fa help` |
| `lib/` | The parts of `fa`: `common.sh` (settings, masking, reporting), `init.sh`, `doctor.sh`, `update.sh`, `plugins.sh`, `ai.sh` |
| `versions.env` | Minimum Docker and Compose versions, tested OS releases, disk and backup-age limits that `fa` checks against: data, not code |

## 1. Before you start

- Ubuntu with Docker Engine and the Compose plugin (`docker compose version` should print v2 or later).
- A domain whose DNS is on Cloudflare, and a Cloudflare account (the free plan is enough).
- A Google Cloud project for sign-in. See ARCHITECTURE section 9 on choosing the "Personal" user type, or publishing an External app to production.
- Disk encryption on the host is recommended (ARCHITECTURE section 9).

## 2. Folders, keys and the recovery sheet

Pick a folder for the server's state; the default is `/srv/family-assistant`. The server runs as user and group `10001` unless you set `FA_UID` and `FA_GID`; whoever it runs as must own the data folder and the key file. Backups go to `FA_BACKUP_DIR`, by default `/srv/family-assistant-backups`; point it at the backup disk. If you change any of these, copy `.env.example` to `.env` and set them now (section 5); `fa-cli.sh` reads them from there.

Have a printer ready. From the repository root:

```sh
sudo install -d -m 700 /srv/family-assistant /srv/family-assistant/data
sudo chown 10001:10001 /srv/family-assistant/data
docker build -f deploy/Dockerfile -t family-assistant/fa-server:local .
sudo deploy/fa-cli.sh setup
```

`setup` makes two keys and prints them as the **recovery sheet**:

| Key | Where it lives | What it is for |
|---|---|---|
| Master key | `FA_HOME/secrets/master.key`, mode 600, outside `data/` so it is never in a backup | Encrypts sensitive fields in the database |
| Backup secret key | Only on the sheet. The server keeps just its public half, `FA_BACKUP_RECIPIENT` | Opens backups |

Print the sheet (or copy it out by hand), check it is legible, and store it offline, for example with the house papers. Then type `stored`; only then is the key file written. If you type anything else nothing is kept, and the next `setup` makes new keys. Anyone with the sheet and a backup can read the family's data; without the sheet, backups cannot be opened.

`setup` ends with a line `FA_BACKUP_RECIPIENT=age1pq1...`: put it in `.env` in section 5. It can lock backups but not open them. If it is lost, `sudo deploy/fa-cli.sh key recipient` prints it again from the backup secret key on the sheet.

`setup` refuses to run when the key file exists: replacing the master key would make the existing data unreadable.

### Rotating the master key

Do this when the key may have been seen by someone it should not (a lost sheet, a copied key file, an admin who leaves). It is not routine.

```sh
docker compose -f deploy/compose.yaml down          # the server must be stopped
sudo deploy/fa-cli.sh key rotate
docker compose -f deploy/compose.yaml up -d
```

`key rotate`:

1. refuses to run while the server (or anything else) has the database open, and refuses if it cannot take a backup (it needs `FA_BACKUP_RECIPIENT` and `FA_BACKUP_DIR` from `.env`, which `fa-cli.sh` passes);
2. takes a backup, then checks that the current key opens every encrypted value;
3. writes the new key beside the old as `master.key.new` (mode 600), before touching any data;
4. re-encrypts everything sealed under the master key: sensitive record bodies (and the copies kept for plugin rollback), secrets (Google tokens, API keys), attachments on disk, sensitive task titles, inbox items, push subscriptions and cached AI answers. The database part is one SQLite transaction; each attachment is first written as `files/<id>.rot` and renamed into place only after that commit;
5. checks that everything opens with the new key, then renames `master.key` to `master.key.old` and `master.key.new` to `master.key`, and prints the new sheet section 1.

While a rotation is unfinished a marker file `data/rotate.pending` exists, and the server and `fa-cli backup` refuse to run on that data: a half-rotated store is never used. If the command is interrupted (power cut, Ctrl-C), run the same command again: it picks up `master.key.new` and finishes. If it stops before the database commit, the old key still opens everything and the marker is removed again.

Afterwards:

- **Update the recovery sheet.** Section 1 (MASTER KEY) of the sheet is now wrong. The command prints the new section 1 with its check code (the check code printed by `key restore` must match): write or print it, store it with the sheet, and destroy the old section 1.
- **Take a new backup** (`sudo deploy/fa-cli.sh backup`). Backups made before the rotation hold data sealed under the old key, so restoring one needs the old master key: keep `master.key.old` and the old sheet section until those backups are gone, then delete `master.key.old` (`shred -u`).
- The **backup secret key** (sheet section 2, `FA_BACKUP_RECIPIENT`) is a different key and is not changed. To replace it, run `fa-cli.sh setup` on a scratch host for a new pair, put the new `FA_BACKUP_RECIPIENT` in `.env` and update section 2 of the sheet; older backups still need the old secret key.

A second rotation is refused while `master.key.old` exists; move it away first.

## 3. Cloudflare Tunnel

1. In the Cloudflare dashboard, under Zero Trust, create a tunnel of type **Cloudflared**. Name it, for example, `family-assistant`.
2. When it shows install commands, copy only the **token** (the long string after `--token`). Do not run the install commands; Compose runs `cloudflared` for you.
3. Add a **public hostname**, for example `family.example.org`, with service type `HTTP` and URL `fa-server:8080`.

Cloudflare's dashboard changes from time to time; if the names above differ, the steps are the same: create a remotely managed tunnel, take its token, route a hostname to `http://fa-server:8080`.

Cloudflare adds a `CF-Connecting-IP` header to every request through the tunnel. The server uses it for the login rate limit, so this is already set in `compose.yaml`.

## 4. Google sign-in

In the Google Cloud console, create an OAuth client of type **Web application** with:

- Authorised JavaScript origin: `https://family.example.org`
- Authorised redirect URI: `https://family.example.org/auth/google/callback`

Only `openid email profile` are requested at sign-in. Copy the client id and secret.

Google Calendar, Google Tasks and Drive backup (section 9) are separate, optional steps that each member or admin turns on later in the app. For Drive backup, also enable the **Google Drive API** for the project (APIs and services, Library). The app asks only for the `drive.file` scope: it can see and change only files it created itself, never the rest of your Drive.

## 5. Settings

Unless you already made it in step 2:

```sh
cp deploy/.env.example deploy/.env
chmod 600 deploy/.env
```

Fill in `deploy/.env`:

| Setting | Value |
|---|---|
| `FA_PUBLIC_URL` | `https://family.example.org`: the tunnel hostname, https, no path |
| `FA_ADMIN_EMAIL`, `FA_ADMIN_NAME` | The first admin's Google email and name. Used only while there are no members |
| `FA_GOOGLE_CLIENT_ID`, `FA_GOOGLE_CLIENT_SECRET` | From step 4. Leave both empty and sign-in is off |
| `TUNNEL_TOKEN` | From step 3 |
| `FA_BACKUP_RECIPIENT` | The line `setup` printed in step 2 |
| `FA_BACKUP_DRIVE` | `true` to also copy each nightly backup to Google Drive (section 9). Leave `false` until an admin has connected Drive |
| `FA_HOME`, `FA_UID`, `FA_GID`, `FA_BACKUP_DIR` | Only if you changed them in step 2 |

`deploy/.env` holds secrets. It is ignored by git; keep it at mode 600.

## 6. Start

From the repository root:

```sh
docker compose -f deploy/compose.yaml up -d --build
docker compose -f deploy/compose.yaml ps        # fa-server should be "healthy"
curl http://127.0.0.1:8080/api/health           # {"status":"ok"}
```

Then open `https://family.example.org` on a phone and sign in with the admin's Google account.

Logs: `docker compose -f deploy/compose.yaml logs -f fa-server`.

## 7. Health

`GET /api/health` returns `200 {"status":"ok"}` when the server and its database answer, and `503 {"status":"unavailable"}` otherwise. The image checks it every 30 seconds, and `cloudflared` starts only once the server is healthy. From the host, use the loopback port; through the tunnel, `https://family.example.org/api/health`.

## 8. Upgrading and rolling back

**Database migrations only go forward.** A new version may change the database in a way the previous image cannot read, so rolling back means the previous image **and** the backup taken just before the upgrade. Anything entered after that backup is lost on rollback; the data of the failed version is kept aside.

Normally one command does the whole thing, from a checkout that holds the new version (`git pull` first):

```sh
sudo deploy/upgrade.sh              # tag = today's date and time; or: sudo deploy/upgrade.sh 2026-12-14
```

It:

1. runs `deploy/fa-cli.sh backup` and notes the file it wrote (it stops if there is no backup);
2. records the running image tag, keeps that image also under the tag `family-assistant/fa-server:rollback`, and writes `FA_HOME/upgrade-state` (previous tag, new tag, backup file);
3. sets `FA_IMAGE_TAG` in `.env` to the new tag and runs `docker compose -f deploy/compose.yaml up -d --build` (the file named by `FA_COMPOSE_FILE`: `compose.cloud.yaml` on a cloud VM with Caddy, section 13); migrations run at start;
4. waits up to two minutes (`FA_HEALTH_WAIT` seconds) for `http://127.0.0.1:$FA_LOCAL_PORT/api/health` to answer, checking every three seconds with `curl`;
5. on success prints the new tag. On failure it prints how to read the logs and, at a terminal, asks whether to roll back now.

**Rolling back** (also after a version that started but misbehaves):

```sh
sudo deploy/upgrade.sh rollback
```

It stops the stack, moves `FA_HOME/data` to `FA_HOME/data.failed-<time>`, sets `FA_IMAGE_TAG` back to the previous tag, restores the recorded backup into a fresh `data/` (it asks for the backup secret key from the recovery sheet, as in section 10; `.env` is kept), starts the previous image without `--build` and checks health. `sudo deploy/upgrade.sh status` shows what was recorded. Delete `data.failed-*` when you no longer need it.

The same by hand: `docker compose -f deploy/compose.yaml down`, move `FA_HOME/data` aside, set `FA_IMAGE_TAG` back, `sudo deploy/fa-cli.sh restore --from <backup>`, `docker compose -f deploy/compose.yaml up -d`.

**Images and clean-up.** Images are tagged `family-assistant/fa-server:${FA_IMAGE_TAG}` and carry the label `family-assistant.image`. The old image stays under its own tag, so `scripts/docker-tidy.sh` (which only removes untagged images of that label) does not touch it; `scripts/docker-tidy.sh --all` removes unused images of that label **except** the one tagged `:rollback`. After a successful upgrade you can keep several old tags; remove the ones you no longer want with `docker rmi family-assistant/fa-server:<tag>`.

A key rotation (section 2) between the backup and a rollback is not supported: a backup holds data sealed under the master key of its day. Do not rotate during an upgrade.

## 9. Backups

`sudo deploy/fa-cli.sh backup` writes one backup to `FA_BACKUP_DIR` while the server keeps running:

- a consistent snapshot of the database, everything else in `FA_HOME/data` (attachments and plugins, once they exist), and `deploy/.env`;
- compressed, then encrypted to `FA_BACKUP_RECIPIENT`, as `fa-backup-<UTC time>.tar.gz.age`; the server cannot open its own backups;
- old backups are then pruned to 7 daily, 4 weekly and 12 monthly. Other files in the folder are left alone.

The master key is never in a backup; it is on the recovery sheet.

Run it nightly from root's crontab (`sudo crontab -e`), adjusting the path to your checkout:

```
30 2 * * * /opt/family-assistant/deploy/fa-cli.sh backup >>/var/log/fa-backup.log 2>&1
```

A failed backup exits non-zero and says why in that log. The server also tells admins if the newest backup in `FA_BACKUP_DIR` is more than 26 hours old.

### Housekeeping

The server removes old finished work once a day (and at start-up), and `sudo deploy/fa-cli.sh prune` does the same by hand; `prune --dry-run` only counts. Removed after **90 days**: events whose deliveries are all finished (delivered, skipped or discarded; with their dead-letter rows), failed-delivery records, decision jobs already handed to the bus, read or archived inbox items, plugin failure records, and hub enrol codes that expired unused. Removed when expired: sessions and cached AI answers. The **audit log** is kept for **two years**. Never removed: events with a pending or dead (retryable) delivery, unread inbox items, tasks, records and attachments.

### Copy to Google Drive

With Drive on, each backup is also uploaded to a folder called **Family Assistant backups** in an admin's Google Drive. The file uploaded is the encrypted `fa-backup-*.tar.gz.age` already on the disk (nothing is uploaded unencrypted, and Google cannot open it). The same retention applies there: 7 daily, 4 weekly and 12 monthly are kept, the rest deleted from the folder. Only files with backup names in that folder are ever touched.

1. Google Cloud console: enable the **Google Drive API** for the project from section 4.
2. An admin who signed in with Google opens **Settings, System, Backup to Google Drive** and presses **Connect Google Drive**. Google asks for the `drive.file` permission only. One admin holds the connection for the family; use the same page to turn it off (this revokes the token at Google; backups already in Drive stay until you delete them).
3. Set `FA_BACKUP_DRIVE=true` in `deploy/.env` (or add `--drive` to the cron line). `FA_GOOGLE_CLIENT_ID` and `FA_GOOGLE_CLIENT_SECRET` must be set too. `deploy/fa-cli.sh` then gives that one command network access; every other `fa-cli` command still runs with none.
4. Run `sudo deploy/fa-cli.sh backup` once and check `sudo deploy/fa-cli.sh drive list`.

The connection is read from the database with the master key, so the nightly job works while the server is stopped. After an upgrade, re-run step 4 to check.

**If the copy fails**, the local backup is still written and kept. `fa-cli backup` then prints why and exits with status **2** (1 is any other failure, such as the local backup itself failing), so a cron `MAILTO` mail tells them apart. The failure is also recorded in the database; within the hour the server raises one "Drive backup failed" notification for admins (at most once a day, no details in it) and the System screen shows it. The next successful copy clears it. When the cause is that Google no longer accepts the connection (revoked, password change, six months unused), the System screen offers **Connect Google Drive again**.

## 10. Restore

`fa-cli restore` rebuilds a data folder from any backup. It asks for the backup secret key from the recovery sheet (spaces and capitals do not matter), unpacks into an **empty** data folder, checks the database, opens it with the master key and checks every encrypted value. If anything fails it removes what it wrote, so you can retry. A `deploy/.env` that already exists is kept, never replaced.

The backup file must be inside `FA_BACKUP_DIR`; copy it there first if it comes from elsewhere.

**From Google Drive.** `sudo deploy/fa-cli.sh drive list` shows the backups in the Drive folder. `restore --drive` downloads one into `FA_BACKUP_DIR` (the newest, or the one named by `--drive-name`) and then restores it as usual:

```sh
sudo mv /srv/family-assistant/data /srv/family-assistant/data.old    # the restore target must be empty
sudo deploy/fa-cli.sh restore --drive --grant-data-dir /srv/family-assistant/data.old
# or a named one, into a scratch folder:
sudo deploy/fa-cli.sh restore --drive --drive-name fa-backup-<time>.tar.gz.age \
    --grant-data-dir /srv/family-assistant/data --data-dir /srv/family-assistant/drill/data
```

The Drive connection lives in the database, so `--grant-data-dir` must be a data folder that still has one (for example the damaged or moved-aside one; it is used only to read the connection). After a total loss there is no such folder: open drive.google.com signed in as the admin who connected Drive, download the file from **Family Assistant backups**, put it in `FA_BACKUP_DIR` and use `--from` as below. Either way you need the recovery sheet.

**Restore drill** (at setup and before each hosting move). It restores into a scratch folder and does not touch the running server:

```sh
sudo deploy/fa-cli.sh restore --from /srv/family-assistant-backups/fa-backup-<time>.tar.gz.age \
    --data-dir /srv/family-assistant/drill/data --config-dir /srv/family-assistant/drill
sudo rm -rf /srv/family-assistant/drill
```

It should end with `database opened with the master key: N members, M encrypted values checked`.

**A new host** (the disk was replaced, or moving hosts). You need this repository, a backup file and the recovery sheet:

1. Install Docker as in section 1, clone the repository, and build the image: `docker build -f deploy/Dockerfile -t family-assistant/fa-server:local .`
2. If you used other values for `FA_HOME`, `FA_UID`, `FA_GID` or `FA_BACKUP_DIR`, put just those in a new `deploy/.env` (mode 600) first.
3. `sudo install -d -m 700 /srv/family-assistant`, then copy the backup into `FA_BACKUP_DIR`.
4. `sudo deploy/fa-cli.sh key restore` and type the master key and its check code from the sheet. A typing mistake is caught by the check code.
5. `sudo deploy/fa-cli.sh restore --from <backup file>`. This also brings back `deploy/.env` unless you created one in step 2; in that case copy the other settings from the old file by hand (`--config-dir` to a scratch folder writes it there).
6. Continue at section 6. If the tunnel moved to a new host, nothing changes in Cloudflare: the token in `.env` is the same tunnel.

## 11. Local AI (language and speech models)

Optional. Without it the assistant works with rules and, if configured, outside services; the voice button is hidden. Nothing here has been run on the Framework Desktop: GPU use, image tags and speeds are unverified, and the steps below say how to check.

The services are in `compose.ai.yaml`, which `compose.yaml` includes. What the profile adds (both are reachable only by `fa-server`: no published ports, a private `ai` network the tunnel is not on, models in the named volumes `ollama-models` and `speech-models`):

| Service | Software | Notes |
|---|---|---|
| `ollama` | Ollama, ROCm build | OpenAI-compatible API on port 11434 (inside the network). Gets `/dev/kfd`, `/dev/dri` and the `video` and `render` groups |
| `speech` | speaches (faster-whisper) | `POST /v1/audio/transcriptions` on port 8000, CPU image. A small Whisper model transcribes short clips quickly enough without a GPU |

### Set up

1. The default images in `compose.ai.yaml` (`ollama/ollama:0.13.0-rocm`, `ghcr.io/speaches-ai/speaches:0.8.3-cpu`) exist and are pinned by digest (checked 2026-12-09, `scripts/pin-images.sh`). To try others set `FA_OLLAMA_IMAGE` or `FA_SPEECH_IMAGE` in `deploy/.env`; `sudo deploy/fa update` reports newer releases.
2. Set the host's group ids: `getent group video render` and put the numbers in `FA_VIDEO_GID` and `FA_RENDER_GID`.
3. In `deploy/.env` set `FA_LOCAL_MODEL_URL=http://ollama:11434/v1`, `FA_LOCAL_MODEL` (default `qwen2.5:7b-instruct`, a starting point for routing and classification; its speed here is unmeasured, so try others), `FA_SPEECH_URL=http://speech:8000/v1` and `FA_SPEECH_MODEL` (default `Systran/faster-whisper-small`).
4. Start and fetch the models (several GB; needs internet once):

```sh
docker compose -f deploy/compose.yaml --profile ai up -d
deploy/ai-setup.sh pull
deploy/ai-setup.sh check
docker compose -f deploy/compose.yaml --profile ai up -d fa-server   # picks up the new settings
```

A plain `docker compose -f deploy/compose.yaml up -d` never starts the AI containers. To stop them: `docker compose -f deploy/compose.yaml --profile ai stop ollama speech`.

### Check the GPU

```sh
deploy/ai-setup.sh gpu
```

It runs a short prompt, then `ollama ps`. The PROCESSOR column should read `100% GPU` (or a GPU and CPU split). `100% CPU` means the container does not use the GPU. Also read the log lines it prints (`library=`, `rocm`, `vulkan`). Things to try, in order (all unverified for this chip, check before use):

1. Confirm the devices exist on the host: `ls -l /dev/kfd /dev/dri` and that the group ids in step 2 are right.
2. Set `OLLAMA_VULKAN=1` in `.env`, recreate the container, and check again.
3. Set `HSA_OVERRIDE_GFX_VERSION` as Ollama's GPU documentation suggests for your chip.
4. The iGPU can only use as much of the unified memory as the kernel and firmware allow; if big models fall back to CPU, look up the `amdgpu`/`ttm` memory-limit settings for your kernel.
5. If none works, use the host install below.

### Fallback: run the servers on the host

Install Ollama on Ubuntu with its own instructions (https://ollama.com/download), where it can use the GPU drivers directly, and bind it to the Docker gateway only if needed (`OLLAMA_HOST`); do not expose it to the network. `ollama pull <model>`. Then in `.env` set `FA_LOCAL_MODEL_URL=http://host.docker.internal:11434/v1` (`fa-server` has `extra_hosts: host.docker.internal:host-gateway`). The same works for a host speech server: `FA_SPEECH_URL=http://host.docker.internal:<port>/v1`. Do not start the `ai` profile for a service you run on the host. Keep the firewall closed to those ports from the LAN.

### How `fa-server` finds them

Only through `FA_LOCAL_MODEL_URL`, `FA_LOCAL_MODEL`, `FA_SPEECH_URL` and `FA_SPEECH_MODEL`. Each server may be any OpenAI-compatible server, so you can swap Ollama or speaches for another. The System screen shows each server's status; when one is down the gateway reports `unavailable` and the plugins continue without it.

### Privacy

- Sensitive text and speech stay on the home server. Voice audio is posted by `fa-server` only to `FA_SPEECH_URL`, transcribed and discarded; it is not stored.
- The browser's own speech recognition (which sends audio to its vendor) is never used.
- The AI containers have no published ports and the tunnel cannot reach them. They do have outbound internet, for model downloads.

## 12. Raspberry Pi (hosting phase H2, optional)

The same image, built for ARM64, with the same Compose file, settings, backups and restore. Everything works except step 2 of the decision ladder (the local language model) and voice: they are either off, or served by the Framework Desktop over the home network.

What has been tested: CI cross-builds the ARM64 image as described below and runs it on an ARM64 machine (GitHub's arm64 runner): the smoke test, a restore of a backup made by the amd64 image followed by the arm64 server serving it, and the whole Rust test suite, including the plugin runtime running real WebAssembly plugins. It has **not** been run on a physical Raspberry Pi; the steps marked *check* below are unverified.

### What you need

- A Raspberry Pi 4 or 5 with 4 GB of memory or more (8 GB if you build the image on the Pi).
- A **64-bit** OS: Raspberry Pi OS Lite (64-bit) or Ubuntu Server for Raspberry Pi. `uname -m` must print `aarch64`; a 32-bit OS (`armv7l`) cannot run the image.
- An SSD (USB 3, or NVMe on a Pi 5) for `FA_HOME`, not the SD card: the database writes all the time and SD cards wear out. Backups on another disk, as in section 9.
- Docker Engine with the Compose plugin, from Docker's own apt repository for Debian or Ubuntu (it has arm64 packages); `docker compose version` should print v2 or later.
- A correct clock: a Pi 4 has no battery clock and sets its time from the network at boot. Google sign-in fails until it has; `timedatectl` should say `System clock synchronized: yes`.
- *Check* on a Pi 5: `getconf PAGESIZE`. Raspberry Pi OS may boot a Pi 5 kernel with 16 KB memory pages; the server has not been tried on one. If it fails at start, add `kernel=kernel8.img` (4 KB pages) to `/boot/firmware/config.txt` and reboot.

### Get the image onto the Pi

**Either cross-build it on the home server** (recommended: the Rust build runs at the desktop's speed; only a two-package install runs under emulation). Once, on the Framework Desktop:

```sh
sudo apt install qemu-user-static        # registers ARM64 emulation for containers (check: docker buildx ls lists linux/arm64)
docker buildx create --name fa-cross --driver docker-container
```

Then, for each version, from the repository root (pick the tag: `local` for the first install, a new one for an upgrade):

```sh
docker buildx build --builder fa-cross --platform linux/arm64 -f deploy/Dockerfile \
    -t family-assistant/fa-server:local --output type=docker,dest=fa-server-arm64.tar .
scp fa-server-arm64.tar <pi>:
```

and on the Pi: `docker load -i fa-server-arm64.tar`, then `docker image inspect -f '{{.Architecture}}' family-assistant/fa-server:local` prints `arm64`. The file goes straight to the Pi, so the home server's own images are untouched. With an image present, `docker compose ... up -d` (without `--build`) uses it.

**Or build it on the Pi** with the same commands as on the home server. It is slow (unmeasured; expect an hour or more) and the Rust build needs memory: with 4 GB set `FA_BUILD_JOBS=2` in `deploy/.env` (Compose passes it to the build) or add `--build-arg BUILD_JOBS=2` to `docker build`, and add swap if the build is killed.

**Upgrades** work as in section 8. `sudo deploy/upgrade.sh <tag>` uses an image already loaded under that tag instead of building, so: cross-build with `-t family-assistant/fa-server:<tag>`, `docker load` it on the Pi, then run `upgrade.sh <tag>`. Rollback is unchanged.

### Move from the home server to the Pi

This is section 10, "A new host", with these points. Members cannot use the app between steps 1 and 4.

1. **On the home server:** run the restore drill (section 10) if you have not recently. Then stop the stack and take the last backup, so nothing entered afterwards is left behind:

   ```sh
   docker compose -f deploy/compose.yaml down
   sudo deploy/fa-cli.sh backup
   ```

   Copy that backup file into the Pi's `FA_BACKUP_DIR`.
2. **Make sure the home server cannot answer the family again:** remove the nightly backup line from root's crontab (it would keep uploading backups of the old data to Drive, where they count against the same retention), and delete `TUNNEL_TOKEN` from its `deploy/.env` (Compose then refuses to start `compose.yaml` there). Two servers on one tunnel would each get some of the family's requests, and the data would split.
3. **On the Pi:** get the image (above), then section 10, "A new host", steps 2 to 5 (`key restore` from the sheet, then `restore --from`). The restored `deploy/.env` is the home server's: keep `TUNNEL_TOKEN` (the same tunnel moves with it; nothing changes in Cloudflare), check `FA_HOME`, `FA_UID`, `FA_GID` and `FA_BACKUP_DIR` for the Pi, and set the local model and speech settings as in the next part.
4. `docker compose -f deploy/compose.yaml up -d`, check health (section 6) and sign in from a phone.
5. Put the nightly backup in the Pi's root crontab (section 9) and run the restore drill once on the Pi.

Moving back is the same in the other direction, with the image built natively on the home server.

### Local model and voice

**Off.** In the Pi's `deploy/.env` leave `FA_LOCAL_MODEL_URL`, `FA_LOCAL_MODEL`, `FA_SPEECH_URL` and `FA_SPEECH_MODEL` empty. A `.env` restored from the home server has `http://ollama:11434/v1` and `http://speech:8000/v1`, which mean nothing on the Pi: clear them. The ladder then skips step 2, the voice button is hidden, and plugins carry on as they do whenever `decide` answers `unavailable`. Sensitive data still never goes to a hosted step. Do not start the `ai` profile on the Pi: its Ollama image is the AMD ROCm build and needs the desktop's GPU devices.

**Served by the Framework Desktop.** The desktop keeps running the language model and the speech server, and nothing else. Text sent to step 2, which may be sensitive, and voice clips then cross the home network unencrypted, between two machines in the house. Use this only on a home network you control (wired, or Wi-Fi with WPA2 or WPA3, and guests on a separate guest network).

On the Framework Desktop:

1. Give it a fixed LAN address (a DHCP reservation in the router).
2. Write `deploy/.env.ai-host` (mode 600; ignored by git) with `FA_AI_LAN_ADDR=<the desktop's LAN address>` and the settings it used for the `ai` profile before (`FA_OLLAMA_IMAGE`, `FA_SPEECH_IMAGE`, `FA_VIDEO_GID`, `FA_RENDER_GID`, `OLLAMA_VULKAN`, `HSA_OVERRIDE_GFX_VERSION`, as applicable).
3. Start the two servers. They use the same model volumes as before, so nothing is downloaded again:

   ```sh
   docker compose -f deploy/compose.ai-host.yaml --env-file deploy/.env.ai-host up -d
   docker compose -f deploy/compose.ai-host.yaml --env-file deploy/.env.ai-host ps      # both healthy
   ```

   A new model: `docker compose -f deploy/compose.ai-host.yaml --env-file deploy/.env.ai-host exec ollama ollama pull <model>`.
4. **Let only the Pi in.** Neither server has a login: anything that reaches ports 11434 and 8000 can use them. Ports published by Docker are not filtered by `ufw`; filter them in Docker's `DOCKER-USER` chain instead (*check* the rules from another device on the LAN: `curl http://<desktop>:11434/v1/models` must time out there and answer from the Pi):

   ```sh
   sudo iptables -I DOCKER-USER -p tcp -m conntrack --ctorigdstport 11434 --ctdir ORIGINAL ! -s <pi address> -j DROP
   sudo iptables -I DOCKER-USER -p tcp -m conntrack --ctorigdstport 8000 --ctdir ORIGINAL ! -s <pi address> -j DROP
   ```

   These rules are lost at reboot; keep them with your distribution's usual way (for example the `iptables-persistent` package). If Ollama runs on the host instead (section 11, fallback), set its `OLLAMA_HOST=<desktop LAN address>:11434` and use `sudo ufw allow from <pi address> to any port 11434 proto tcp` with `ufw` otherwise denying incoming.

On the Pi, in `deploy/.env`: `FA_LOCAL_MODEL_URL=http://<desktop LAN address>:11434/v1`, `FA_LOCAL_MODEL=<model>`, `FA_SPEECH_URL=http://<desktop LAN address>:8000/v1` and `FA_SPEECH_MODEL=<model>`; then `docker compose -f deploy/compose.yaml up -d`. The System screen shows both servers' status. When the desktop is off, the gateway reports `unavailable` and plugins carry on without it.

### Test a move without a Pi

`deploy/restore-test.sh` does what CI does: a backup made by one image, restored and served by another. On the home server, with QEMU set up as above, cross-build as above but with `-t family-assistant/fa-server:arm64` (a tag of its own, so the desktop's running image is not replaced), then:

```sh
docker load -i fa-server-arm64.tar
IMAGE=family-assistant/fa-server:local deploy/restore-test.sh export /tmp/h1
IMAGE=family-assistant/fa-server:arm64 deploy/restore-test.sh import /tmp/h1
rm -rf /tmp/h1
```

It uses throwaway keys and folders and never touches the real data.

## 13. Cloud VM (hosting phase H3, optional)

The same image, settings file, backups and restore, on a small virtual machine at a cloud provider. There are two ways in:

- **With the Cloudflare Tunnel** (recommended when the domain is on Cloudflare): exactly as on the home server, with `compose.yaml`. Nothing on the VM is open to the internet except SSH, and moving needs no change in Cloudflare.
- **Without a tunnel**, with `compose.cloud.yaml`: Caddy serves HTTPS on ports 80 and 443 and gets and renews a Let's Encrypt certificate by itself. Use this when the domain is not on Cloudflare or you do not want Cloudflare in the path.

Either way, step 2 of the decision ladder (the local language model) and voice are off; see "Local model and voice" below. Everything else works as at home.

What has been tested: CI restores a backup made by the home-server image into a fresh folder, starts the real `compose.cloud.yaml` stack on it, checks it over HTTPS through Caddy (with Caddy's local certificate authority for `https://localhost`, as Let's Encrypt cannot reach CI) and that plain http redirects, then takes a backup there and restores it with the same recovery sheet. It has **not** been run on a real VM, and Let's Encrypt has not issued a certificate for it; the steps marked *check* are unverified.

**Privacy.** On a VM the family's data sits on a disk and in memory that the provider runs. Sensitive fields are encrypted in the database, but the master key is on the same VM, so this is not protection against the provider itself. Choose a provider you are content to trust with that, in a region you are content with, and turn on its disk encryption.

### What you need

- A VM with Ubuntu LTS (64-bit, x86-64 or ARM64: the image is built for both), Docker Engine and the Compose plugin as in section 1. Memory: as for the Pi, 4 GB is a safe start (not measured on a VM). Building the image on the VM needs more; building it elsewhere (below) avoids that.
- A **second disk** (the provider's block storage, attached and mounted) for `FA_BACKUP_DIR`, and the Google Drive copy (section 9) turned on. A backup on the VM's own disk goes with the VM.
- The provider's firewall (security group, cloud firewall) set to allow in only: SSH from your own address, and with Caddy also `80/tcp`, `443/tcp` and `443/udp` from anywhere. Ports published by Docker are not filtered by `ufw` on the VM, so use the provider's firewall. The server's port 8080 is on the loopback address only and is never reachable from outside.
- With Caddy: a DNS name for the VM, the host of `FA_PUBLIC_URL`.

### Get the image onto the VM

Build it on the VM as on the home server (section 2), or build it on the home server and copy it, which spares a small VM the Rust build:

```sh
docker save family-assistant/fa-server:local | gzip >fa-server.tar.gz     # on the home server
scp fa-server.tar.gz <vm>:
docker load -i fa-server.tar.gz                                          # on the VM
```

For an ARM64 VM, cross-build instead as in section 12. Upgrades then work as on the Pi: load the new image under a new tag and run `sudo deploy/upgrade.sh <tag>`.

### With Caddy: name, settings, start

1. **DNS.** Point the host of `FA_PUBLIC_URL` at the VM: an `A` record to its IPv4 address (and `AAAA` for IPv6, if it has one). If the domain is on Cloudflare, set the record to **DNS only**: proxied, Cloudflare would sit in front again and the login rate limit would see Cloudflare's addresses. If the name was the tunnel's public hostname, remove that public hostname from the tunnel first; it owns the record. Check before starting: `dig +short family.example.org` prints the VM's address. Let's Encrypt limits repeated failed attempts, so do not start Caddy before the name resolves.
2. **Settings,** in `deploy/.env`: `FA_COMPOSE_FILE=compose.cloud.yaml` (so `upgrade.sh` uses it), `TUNNEL_TOKEN` empty, `FA_PUBLIC_URL` as before (`https://` and the host, no path, no trailing slash: Caddy takes it as its site address). The Google redirect URI does not change.
3. **Start:**

   ```sh
   docker compose -f deploy/compose.cloud.yaml up -d
   docker compose -f deploy/compose.cloud.yaml ps              # fa-server "healthy", caddy "running"
   docker compose -f deploy/compose.cloud.yaml logs caddy      # *check*: "certificate obtained successfully"
   curl https://family.example.org/api/health                  # {"status":"ok"}, from any machine
   ```

   Caddy starts once the server is healthy, keeps its certificate in the volume `caddy-data` (not in backups; a new VM gets its own) and renews it by itself. It keeps no access log. It sets the `X-Real-IP` header from the connection, replacing any value the client sent, and `compose.cloud.yaml` tells the server to use it for the login rate limit.

`docker compose -f deploy/compose.cloud.yaml` takes the place of `docker compose -f deploy/compose.yaml` in every other section.

### Move to the VM

This is section 10, "A new host", with these points. Members cannot use the app between steps 1 and 4.

1. **On the old host:** run the restore drill (section 10) if you have not recently. Stop its stack (`docker compose -f deploy/<its file> down`), take the last backup (`sudo deploy/fa-cli.sh backup`) and copy that file into the VM's `FA_BACKUP_DIR` (it is encrypted; `scp` is fine).
2. **Make sure the old host cannot answer the family again:** remove the nightly backup line from its root crontab and delete `TUNNEL_TOKEN` from its `deploy/.env` (section 12, step 2 says why). With Caddy on the VM, also remove the tunnel's public hostname in Cloudflare, as in step 1 above.
3. **On the VM:** get the image, then section 10, "A new host", steps 2 to 5 (`key restore` from the sheet, then `restore --from`). In the restored `deploy/.env`: check `FA_HOME`, `FA_UID`, `FA_GID` and `FA_BACKUP_DIR` (the second disk); clear the local model and speech settings (below); with the tunnel keep `TUNNEL_TOKEN` and `FA_COMPOSE_FILE=compose.yaml`, with Caddy set them as in "With Caddy" above.
4. Start (`compose.yaml` as in section 6, or `compose.cloud.yaml` as above), check health and sign in from a phone.
5. **Backups continue:** put the nightly backup line in the VM's root crontab (section 9). The restored `.env` carries `FA_BACKUP_RECIPIENT`, so backups are encrypted to the same key and the same recovery sheet opens them; the Drive connection is in the database, so the copy goes on into the same Drive folder. Run `sudo deploy/fa-cli.sh backup` once, then `sudo deploy/fa-cli.sh drive list`, and run the restore drill once on the VM.

Moving back home is the same in the other direction.

### Local model and voice

**Off.** Leave `FA_LOCAL_MODEL_URL`, `FA_LOCAL_MODEL`, `FA_SPEECH_URL` and `FA_SPEECH_MODEL` empty; a `.env` restored from the home server has `http://ollama:11434/v1` and `http://speech:8000/v1`, which mean nothing on the VM. The ladder skips step 2, the voice button is hidden, and the hosted steps 3 and 4 work as before (they still never get sensitive data). `compose.cloud.yaml` has no AI servers; do not start the `ai` profile of `compose.yaml` on a VM: its Ollama image needs the home server's GPU.

Do **not** point these settings at the home server across the internet. Text for step 2 may be sensitive, voice clips are private, the servers have no login, and the link would be plain http. Reaching a home machine from the VM needs an encrypted private link (such as WireGuard) between them, which is not covered or tested here.

### Test a move without a VM

`deploy/cloud-test.sh` does what CI does, on any machine with Docker; it needs the image built, uses ports 18080, 18081 and 18443 on this machine, and never touches the real data:

```sh
IMAGE=family-assistant/fa-server:local deploy/restore-test.sh export /tmp/h1
IMAGE=family-assistant/fa-server:local deploy/cloud-test.sh /tmp/h1
rm -rf /tmp/h1
```

## Troubleshooting

| Symptom | Likely cause |
|---|---|
| `fa-cli backup` exits 2: "the copy to Google Drive failed" | The local backup is fine. Read the reason it printed: Drive not connected or connection refused by Google (connect again in Settings, System), Google Drive API not enabled in the Cloud project, or no network from the host |
| `master key file is accessible to other users` | `chmod 600` the key file |
| `cannot read master key file: Permission denied` | The key file is not owned by `FA_UID` |
| `data folder /data` or database errors at start | `FA_HOME/data` is not owned by `FA_UID` |
| `FA_PUBLIC_URL is invalid: must be https` | Plain `http` is only for `localhost` |
| Sign-in ends on `?login_error=not_allowed` | The Google email is not a member's email; the first admin comes from `FA_ADMIN_EMAIL` |
| Google shows `redirect_uri_mismatch` | The redirect URI in step 4 does not match `FA_PUBLIC_URL` exactly |
| Tunnel shows "inactive" in Cloudflare | `cloudflared` waits for a healthy server; check `docker compose ps` and the server log |
| Caddy (cloud VM) logs a failed certificate challenge | The DNS name does not point at the VM yet, it is proxied by Cloudflare, or the provider's firewall blocks port 80 or 443 (section 13) |
| Caddy exits at start mentioning the site address | `FA_PUBLIC_URL` has a path or a trailing slash; it must be `https://` and the host only |
| `upgrade.sh`: `FA_COMPOSE_FILE=...: use compose.yaml or compose.cloud.yaml` | Set it to `compose.yaml` (tunnel) or `compose.cloud.yaml` (Caddy) in `deploy/.env` |
| `fa-cli.sh`: `Unable to find image` | Build the image first (section 2), or set `FA_IMAGE_TAG` to a tag you have |
| Backup: `FA_BACKUP_RECIPIENT is not a backup public key` | The line from `setup` is missing from `.env` or cut short; `key recipient` prints it again |
| Restore: `cannot open the backup with this backup secret key` | A typing mistake, or a sheet from a different setup |
| Restore: `does not open this backup's encrypted values` | The master key file is not the one from the same sheet |
| Restore: `is not empty` | Stop the server and move the old data folder aside first |
| `--profile ai`: `no such file or directory` for `/dev/kfd` | The host has no ROCm kernel device; use the host install or remove the `devices:` lines and run CPU only |
| `ollama` is unhealthy | `docker compose -f deploy/compose.yaml --profile ai logs ollama`; check the image tag and the device and group settings (section 11) |
| `ollama ps` says `100% CPU` | The GPU is not used; see "Check the GPU" |
| `exec format error` when a container starts | The image is for another architecture: `docker image inspect -f '{{.Architecture}}' family-assistant/fa-server:<tag>`. On a Pi it must say `arm64` (section 12) |
| Cross-build fails in the runtime stage with `exec format error` | ARM64 emulation is not registered on the build machine: install `qemu-user-static` (section 12) |
| Building on the Pi stops with `signal: 9` or `Killed` | Out of memory: `FA_BUILD_JOBS=2` in `.env`, add swap, or cross-build on the home server |
| Pi: Google sign-in fails just after boot | The clock is not set yet; wait for `timedatectl` to say synchronized |
| Pi: model or voice down, `connection refused` or timeout to the desktop | The desktop is off, `compose.ai-host.yaml` is not running, or the `DOCKER-USER` rules do not let the Pi's address in (section 12) |
