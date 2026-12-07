# Deploying Family Assistant (hosting phase H1)

One Ubuntu machine runs two containers with Docker Compose:

| Service | What it does |
|---|---|
| `fa-server` | The server and the web app. Data in `FA_HOME/data`, master key in `FA_HOME/secrets/master.key`. Listens on `127.0.0.1:8080` on the host, for checks only |
| `cloudflared` | Cloudflare Tunnel. Members reach the server only through it, over HTTPS. No router port is opened |

The local model and speech servers join in WP-4.7. Backups and restore come with WP-0.7.

## Files here

| File | Purpose |
|---|---|
| `Dockerfile` | Builds the `fa-server` image (web app, then server, then a slim runtime). Build context is the repository root |
| `Dockerfile.dockerignore` | Keeps the build context to `Cargo.*`, `crates/` and `web/` |
| `compose.yaml` | The two services |
| `.env.example` | All settings and secrets, in one file. Copy to `.env` |
| `smoke-test.sh` | Builds the image, starts it with a throwaway key and checks it answers. CI runs it on every pull request |

## 1. Before you start

- Ubuntu with Docker Engine and the Compose plugin (`docker compose version` should print v2 or later).
- A domain whose DNS is on Cloudflare, and a Cloudflare account (the free plan is enough).
- A Google Cloud project for sign-in. See ARCHITECTURE section 9 on choosing the "Personal" user type, or publishing an External app to production.
- Disk encryption on the host is recommended (ARCHITECTURE section 9).

## 2. Folders and the master key

Pick a folder for the server's state; the default is `/srv/family-assistant`. The server runs as user and group `10001` unless you set `FA_UID` and `FA_GID`; whoever it runs as must own the data folder and the key file.

```sh
sudo install -d -m 700 /srv/family-assistant /srv/family-assistant/data /srv/family-assistant/secrets
sudo sh -c 'umask 077; head -c 32 /dev/urandom > /srv/family-assistant/secrets/master.key'
sudo chown -R 10001:10001 /srv/family-assistant
sudo chmod 600 /srv/family-assistant/secrets/master.key
```

The key file holds exactly 32 random bytes and must be readable by its owner only, or the server refuses to start. It sits outside `data/` so it is never in a backup.

**Keep a copy of the key off the server.** Without it the database's sensitive fields cannot be read. Until `fa-cli` prints the recovery sheet (WP-0.7), copy it by hand, for example `sudo base64 /srv/family-assistant/secrets/master.key`, and store that somewhere safe and offline.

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

## 5. Settings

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
| `FA_HOME`, `FA_UID`, `FA_GID` | Only if you changed them in step 2 |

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

Until `fa-cli backup` exists (WP-0.7), stop the server and copy `FA_HOME/data` before an upgrade.

1. Set `FA_IMAGE_TAG` in `.env` to a new name, for example the date, so the old image stays for rollback.
2. `git pull`, then `docker compose -f deploy/compose.yaml up -d --build`. Migrations run at start.
3. Check health as in step 6.

To roll back, put back the data copy, set `FA_IMAGE_TAG` to the previous tag and run `docker compose -f deploy/compose.yaml up -d` without `--build`. The full procedure comes with WP-6.8.

## Troubleshooting

| Symptom | Likely cause |
|---|---|
| `master key file is accessible to other users` | `chmod 600` the key file |
| `cannot read master key file: Permission denied` | The key file is not owned by `FA_UID` |
| `data folder /data` or database errors at start | `FA_HOME/data` is not owned by `FA_UID` |
| `FA_PUBLIC_URL is invalid: must be https` | Plain `http` is only for `localhost` |
| Sign-in ends on `?login_error=not_allowed` | The Google email is not a member's email; the first admin comes from `FA_ADMIN_EMAIL` |
| Google shows `redirect_uri_mismatch` | The redirect URI in step 4 does not match `FA_PUBLIC_URL` exactly |
| Tunnel shows "inactive" in Cloudflare | `cloudflared` waits for a healthy server; check `docker compose ps` and the server log |
