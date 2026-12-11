# Security cheat sheet

Guide: [roles/security.md](../roles/security.md).

## Check a host

```sh
sudo deploy/fa doctor --only host,docker,env,files      # modes, owners, firewall, SSH, Docker exposure
sudo deploy/fa doctor --online --only run,ai            # public URL certificate, AI keys (free check), mail TLS
sudo stat -c '%a %u %n' deploy/.env /srv/family-assistant /srv/family-assistant/data \
     /srv/family-assistant/secrets/master.key /srv/family-assistant-backups
# expect: 600 0 · 700 0 · 700 10001 · 400 10001 · 700 0   (0 is root; 10001 the server, no account)
sudo ss -tlnp                                            # only 127.0.0.1:8080 (and 80/443 with Caddy)
getent group docker                                      # each member is root-equivalent
```

## Data class rules

| | public | personal | sensitive (money, health) |
|---|---|---|---|
| At rest | plain | plain | sealed (master key) |
| Hosted AI | yes | after redaction | **never** |
| Events, logs, summaries | yes | yes | **never** |
| Email, push, Calendar | yes | yes | generic title only |

## Check a change

```sh
git diff main -- crates plugins | grep -nE 'DataClass::|Put::(public|personal|sensitive)|publish\('   # labels present?
git diff main | grep -niE 'println!|tracing::(info|debug)!.*(amount|balance|diagnos|medic)'          # sensitive in logs?
git diff main -- plugins/*/manifest.toml                                                               # new permissions?
git diff main -- crates/fa-server/src | grep -n 'route('                                              # new routes behind consent?
```

## Keys and what each opens

| Key | Lives | Opens | If lost | If leaked |
|---|---|---|---|---|
| Master key | `FA_HOME/secrets/master.key` + recovery sheet | Sealed fields | `fa-cli.sh key restore` from the sheet | `fa-cli.sh key rotate` |
| Backup secret key | **Only** the recovery sheet | Every backup | Backups cannot be opened: make a new setup and fresh backups | Anyone with a backup reads it: rotate, new setup, delete old backups |
| Backup public key | `FA_BACKUP_RECIPIENT` | Nothing (locks only) | `fa-cli.sh key recipient` | Harmless |
| API keys, tunnel token, mail password | `deploy/.env` (600) | Their service | Issue new | Revoke at the provider, issue new |

## Accepted risks, short

Privacy guard misses unknown names and misspellings (343–348) · LAN AI host
unencrypted, firewall-only (895, 901) · cloud provider can read the VM (909) ·
Docker apt key trusted on first use (925). Full table in the guide.
