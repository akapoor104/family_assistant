# Getting started: from nothing to the family signing in

One command prepares a host (`init`), one checks it (`doctor`), one keeps it
current (`update`). Every step in detail: [deploy/README.md](../../deploy/README.md).
Commands on one page: [cheatsheets/operator.md](../cheatsheets/operator.md).

**Not everything here has run on real hardware yet.** CI proves the scripts on
fresh Ubuntu and Debian machines; the Pi 5, the GPU, real domains and real
accounts are on the checklist in [VERIFICATION.md](VERIFICATION.md). Tick
items there as you go.

## 1. Choose the host

| | Desktop (home server, H1) | Raspberry Pi 5 (H2) | Cloud VM (H3) | Local trial |
|---|---|---|---|---|
| Who reaches it | The family, through a Cloudflare Tunnel | The family, through a Cloudflare Tunnel | The family, over HTTPS from Caddy (or the tunnel) | Only this machine's browser |
| Local AI and voice | Yes, on this machine (`ai` profile) | Off, or on the desktop over the LAN | Off (DECISIONS 908) | Optional |
| Needs | Ubuntu 22.04+, 16 GB+ for AI, a second disk for backups | 64-bit Pi OS or Ubuntu, 4 GB+ (8 GB better), SSD | Ubuntu VM, 4 GB, a block-storage disk for backups, a DNS name | Ubuntu or Debian with Docker |
| You also set up | Domain, tunnel, Google client | Domain, tunnel, Google client | DNS record, Google client | Google client (redirect to localhost) |
| Data on someone else's disk | No | No | **Yes**: the provider runs the disk and memory (DECISIONS 909) | No |
| Init | `init desktop` | `init pi` | `init cloud` | `init desktop --local` |

Not sure? Start with the **local trial** on any Linux machine, then move the
data to the real host later with a backup and restore (step 6).

## 2. Get the code (all hosts)

```sh
sudo install -d -o "$USER" /opt/family-assistant
git clone https://github.com/akapoor104/family_assistant.git /opt/family-assistant
cd /opt/family-assistant
```

The scripts run as root, so the checkout must be writable only by you
(`doctor` checks this: FILES-005).

## 3. Prepare the host

```sh
sudo deploy/fa init desktop          # or: pi | cloud | desktop --local
```

`init` asks before each change. In order it:

1. installs what is missing: `curl`, `git`, `cron`, `openssl`, `gnupg`, and
   Docker Engine with Compose and buildx **from Docker's own apt repository**
   (showing the signing key's fingerprint); offers automatic security updates
   and the `ufw` firewall (SSH only; 80 and 443 too on cloud);
2. writes `deploy/.env` (mode 600, root) from `.env.example`, with this host's
   defaults, and asks for the public address and the first admin's email.
   It never changes a value you already set;
3. creates the folders with safe owners and modes (table in
   [roles/security.md](../roles/security.md#what-init-sets-up));
4. builds the image if there is none (on a Pi, prefer cross-building:
   [deploy/README.md section 12](../../deploy/README.md#12-raspberry-pi-hosting-phase-h2-optional)),
   then creates the keys and prints the **recovery sheet**: print it and
   store it offline before typing `stored`;
5. schedules the nightly backup (02:30, `/etc/cron.d/family-assistant`);
6. prints what only you can do, and checks the settings and folders.

Run it again at any time: it skips what is done.

## 4. What only you can do

| Step | Where | Detail |
|---|---|---|
| Domain and tunnel (desktop, Pi) | Cloudflare dashboard: a tunnel whose public hostname points at `http://fa-server:8080`; paste its token into `TUNNEL_TOKEN` | [README §3](../../deploy/README.md#3-cloudflare-tunnel) |
| DNS (cloud) | An A/AAAA record for the name in `FA_PUBLIC_URL`, pointing at the VM | [README §13](../../deploy/README.md#13-cloud-vm-hosting-phase-h3-optional) |
| Google sign-in | Google Cloud: OAuth client (Web), redirect URI `<FA_PUBLIC_URL>/auth/google/callback`; id and secret into `deploy/.env` | [README §4](../../deploy/README.md#4-google-sign-in) |
| Backup disk | Mount it at `FA_BACKUP_DIR` | [README §9](../../deploy/README.md#9-backups) |
| Optional | Email (`FA_SMTP_*`), AI keys (`FA_CLOUD_API_KEY`, `FA_JEV_API_KEY`) and a reviewed pricing file | [README §5](../../deploy/README.md#5-settings) |

Edit settings with `sudo nano deploy/.env`; then `sudo deploy/fa restart`.

## 5. Start, check, install plugins

```sh
sudo deploy/fa start                 # builds the image if needed, waits until healthy
sudo deploy/fa doctor --online       # every check, with a fix for each problem
sudo deploy/fa plugins install       # the plugins carried in the image
sudo deploy/fa ai update             # desktop with local AI: download the models
```

Then sign in at `FA_PUBLIC_URL` as the first admin. In **Settings, System**
approve the plugins' permissions; in **Settings, Plugins** make the ones the
family wants available. Nothing is on until someone turns it on.

## 6. Moving between hosts

The same backup moves the family to any host, any architecture:

```sh
# old host
sudo deploy/fa backup                       # then copy the file to the new host
sudo deploy/fa stop                         # and remove its cron line and TUNNEL_TOKEN (DECISIONS 896)
# new host
sudo deploy/fa init pi --no-packages        # or desktop | cloud; answer "no" to creating keys
sudo deploy/fa-cli.sh key restore           # master key from the recovery sheet
sudo deploy/fa restore --from FILE          # asks for the backup key from the sheet
sudo deploy/fa doctor && sudo deploy/fa start
```

On a Pi or a VM, empty the local AI settings restored from the desktop
(`init` offers to; `doctor` fails ENV-018 until you do).

## 7. Keep it healthy

[MAINTENANCE.md](MAINTENANCE.md): what runs by itself, and the few minutes a
week and a month that keep it safe. When something is wrong:
`sudo deploy/fa doctor --verbose`, then
[TROUBLESHOOTING.md](TROUBLESHOOTING.md) for the check id.
