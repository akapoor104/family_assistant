# Deploying Family Assistant (hosting phase H1)

One Ubuntu machine runs two containers with Docker Compose:

| Service | What it does |
|---|---|
| `fa-server` | The server and the web app. Data in `FA_HOME/data`, master key in `FA_HOME/secrets/master.key`. Listens on `127.0.0.1:8080` on the host, for checks only |
| `cloudflared` | Cloudflare Tunnel. Members reach the server only through it, over HTTPS. No router port is opened |

Two optional containers, a local language model and a speech server, are described in section 11. Backups and restore run with `fa-cli`, which is in the same image (sections 2, 9 and 10).

## Files here

| File | Purpose |
|---|---|
| `Dockerfile` | Builds the `fa-server` image (web app, then server and `fa-cli`, then a slim runtime). Build context is the repository root |
| `Dockerfile.dockerignore` | Keeps the build context to `Cargo.*`, `crates/` and `web/` |
| `compose.yaml` | The two services, plus the optional `ai` profile (section 11) |
| `.env.example` | All settings and secrets, in one file. Copy to `.env` |
| `fa-cli.sh` | Runs `fa-cli` (setup, backup, restore) from the image with the settings in `.env`. Run with `sudo` |
| `upgrade.sh` | Upgrade with a backup first, a bounded health check, and rollback (section 8). Run with `sudo` |
| `ai-setup.sh` | Local AI helper: `pull` models, `check` health, `gpu` check (section 11) |
| `smoke-test.sh` | Builds the image, starts it with a throwaway key, checks it answers and takes a backup. CI runs it on every pull request |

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
3. sets `FA_IMAGE_TAG` in `.env` to the new tag and runs `docker compose -f deploy/compose.yaml up -d --build`; migrations run at start;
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

What the profile adds (both are reachable only by `fa-server`: no published ports, a private `ai` network the tunnel is not on, models in the named volumes `ollama-models` and `speech-models`):

| Service | Software | Notes |
|---|---|---|
| `ollama` | Ollama, ROCm build | OpenAI-compatible API on port 11434 (inside the network). Gets `/dev/kfd`, `/dev/dri` and the `video` and `render` groups |
| `speech` | speaches (faster-whisper) | `POST /v1/audio/transcriptions` on port 8000, CPU image. A small Whisper model transcribes short clips quickly enough without a GPU |

### Set up

1. Choose image tags and pin them in `deploy/.env` (`FA_OLLAMA_IMAGE`, `FA_SPEECH_IMAGE`). The defaults in `compose.yaml` were not confirmed to exist: check Docker Hub `ollama/ollama` (a version tag ending in `-rocm`) and `ghcr.io/speaches-ai/speaches` (a version tag ending in `-cpu`) before use.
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
| `fa-cli.sh`: `Unable to find image` | Build the image first (section 2), or set `FA_IMAGE_TAG` to a tag you have |
| Backup: `FA_BACKUP_RECIPIENT is not a backup public key` | The line from `setup` is missing from `.env` or cut short; `key recipient` prints it again |
| Restore: `cannot open the backup with this backup secret key` | A typing mistake, or a sheet from a different setup |
| Restore: `does not open this backup's encrypted values` | The master key file is not the one from the same sheet |
| Restore: `is not empty` | Stop the server and move the old data folder aside first |
| `--profile ai`: `no such file or directory` for `/dev/kfd` | The host has no ROCm kernel device; use the host install or remove the `devices:` lines and run CPU only |
| `ollama` is unhealthy | `docker compose -f deploy/compose.yaml --profile ai logs ollama`; check the image tag and the device and group settings (section 11) |
| `ollama ps` says `100% CPU` | The GPU is not used; see "Check the GPU" |
