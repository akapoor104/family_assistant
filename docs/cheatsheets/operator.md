# Operator cheat sheet

All from the checkout (e.g. `/opt/family-assistant`). `deploy/fa help` lists
everything; add `--help` after any command. Guide: [roles/operator.md](../roles/operator.md).

## Set up a host

```sh
sudo deploy/fa init desktop            # home server behind the tunnel; offers local AI
sudo deploy/fa init pi                 # Raspberry Pi 4/5, 64-bit
sudo deploy/fa init cloud              # VM with Caddy (HTTPS on 80/443)
sudo deploy/fa init desktop --local    # trial: http://localhost:8080, this machine only
sudo deploy/fa init --fix-permissions  # only reset owners and modes
```

## Check

```sh
sudo deploy/fa doctor                  # everything, read-only, exit 1 on any FAIL
sudo deploy/fa doctor --online         # + AI keys (free model listing), mail TLS, public URL
sudo deploy/fa doctor --verbose        # + the evidence (secrets and emails masked)
sudo deploy/fa doctor --only env,files # just some areas: host docker env files run backup plugins ai
sudo deploy/fa doctor --report         # + a copy in FA_HOME/reports/ to share
```

Example line, and what to do with it:

```
FAIL ENV-011     FA_SMTP_FROM empty
     impact:  the server will not start with FA_SMTP_HOST set
     fix:     set the sender address
```

Every id: [operations/TROUBLESHOOTING.md](../operations/TROUBLESHOOTING.md).

## Run

```sh
sudo deploy/fa start                   # build if needed, start, wait until healthy
sudo deploy/fa restart                 # after editing deploy/.env
sudo deploy/fa stop
deploy/fa status                       # containers, health, last upgrade
deploy/fa logs                         # fa-server, last 200 lines, masked
deploy/fa logs cloudflared --follow    # any service: fa-server cloudflared caddy ollama speech
```

## Keep current

```sh
sudo deploy/fa update                          # report: app plugins os docker images models
sudo deploy/fa update apply                    # apply all, asking before each area
sudo deploy/fa update apply --only os,docker   # just some
sudo deploy/fa update apply --only images --image caddy=caddy:2.12.0-alpine
sudo deploy/fa upgrade                         # rebuild and switch the server image (backup first)
sudo deploy/fa rollback                        # previous image + pre-upgrade backup
```

## Back up and restore

```sh
sudo deploy/fa backup                  # one now (nightly runs by itself)
sudo deploy/fa backup drill            # prove the newest backup opens (asks for the sheet's key)
sudo deploy/fa restore --from /srv/family-assistant-backups/fa-backup-20261209T023000Z.tar.gz.age
sudo deploy/fa-cli.sh key restore      # master key from the recovery sheet (new host)
sudo deploy/fa-cli.sh drive list       # copies on Google Drive
```

## Plugins

```sh
deploy/fa plugins list                 # image vs installed vs live, and what to do next
sudo deploy/fa plugins install         # everything the image has that is missing or newer
sudo deploy/fa plugins install car-care
sudo deploy/fa plugins install --from ~/bundle/pet-care/0.2.0   # built elsewhere
```

Then: Settings, System → approve; Settings, Plugins → make available.

## AI

```sh
deploy/fa ai check                     # each configured step: reachable, key accepted, model there
sudo deploy/fa ai update               # re-download the language and speech models
sudo deploy/fa ai use qwen3:8b         # switch model (prints how to go back)
deploy/fa ai status                    # servers up, models present
deploy/fa ai gpu                       # did the last prompt use the GPU?
```

## Admin rescue

```sh
sudo deploy/fa-cli.sh admin grant you@example.org    # every admin locked out
sudo deploy/fa-cli.sh member export m_abc --out /srv/family-assistant/export.tar
sudo deploy/fa-cli.sh key rotate                      # new master key (server stopped)
```

## Where things are

| | |
|---|---|
| Settings | `deploy/.env` (600, root) |
| Data | `FA_HOME/data` (default `/srv/family-assistant/data`, 700, uid 10001) |
| Master key | `FA_HOME/secrets/master.key` (400), never in a backup |
| Backups | `FA_BACKUP_DIR` (default `/srv/family-assistant-backups`), log `/var/log/fa-backup.log` |
| What was done | `FA_HOME/ops.log` |
| Doctor reports | `FA_HOME/reports/` |
