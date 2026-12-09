# Security and privacy reviewer guide

You check that the family's data reaches only whom it should, that sensitive
data stays in the house, and that the host itself is hard to get into.
Cheat sheet: [cheatsheets/security.md](../cheatsheets/security.md).

## Reading path

1. [DESIGN_SPEC §5 (consent), §9 (AI and privacy), §10 (security)](../DESIGN_SPEC.md#5-consent-and-sharing)
2. [ARCHITECTURE §6 (consent), §7 (ladder and guard), §9 (threats and controls)](../ARCHITECTURE.md#9-security)
3. [CLAUDE.md](../../CLAUDE.md) rules 3–8
4. This page: data classes, boundaries, keys, accepted risks
5. [DECISIONS](../DECISIONS.md): WP-2.3 (consent), WP-4.2 (privacy guard), M7/M8 reviews

## Data classes and where each may go

| Class | Examples | Stored | Hosted AI (Jev, cloud) | Events, logs, summaries | Outside channels (email, push, Calendar) |
|---|---|---|---|---|---|
| `public` | A recipe, a general question | plain | yes | yes | yes |
| `personal` | Chores, car service dates | plain | yes, after the privacy guard redacts known names, addresses, numbers | yes | yes |
| `sensitive` | Money, health | **encrypted** with the master key | **never** (refused at steps 3 and 4) | never | only under a generic title |

Speech is transcribed by the local speech server, never the browser's
service. With AI on a separate home machine (Pi + desktop), text and audio
cross the home LAN unencrypted (accepted, DECISIONS 895); on a cloud VM local
AI is off (DECISIONS 908).

## Trust boundaries

| Boundary | Control | Where checked |
|---|---|---|
| Internet → server | Cloudflare Tunnel (no open port) or Caddy HTTPS; Google sign-in with an allow-list; rate limits; CSRF token and origin check | ARCHITECTURE §9; doctor RUN-003, HOST-010 |
| Browser → plugin data | One consent decision in `fa-server`; audit log | table-driven consent test (WP-2.3) |
| Plugin → anything | Wasm sandbox, approved services only, time and memory limits | `fa-host`; manifest approval |
| Server → AI providers | Ladder, privacy guard, budget cap | adversarial test set (WP-4.2) |
| Host user → data | Folder modes and owners below; root-only settings file | doctor FILES-*, ENV-002 |
| Operator → backups | Encrypted to a public key; the secret half only on paper | BACKUP-*, FILES-006 |
| Provider → VM (cloud) | None against the provider: key and data on the same VM (DECISIONS 909) | FILES-007 warns |

## What init sets up

`sudo deploy/fa init` makes these, and `sudo deploy/fa doctor` checks them on
every run (DECISIONS 926):

| Path | Owner | Mode | Why |
|---|---|---|---|
| `deploy/.env` | root | 600 | API keys, tunnel token, mail password |
| `FA_HOME` | root | 700 | Nothing in it is for other users |
| `FA_HOME/data` and files | server uid (10001) | 700 / 600 | The database and attachments; the container writes here only |
| `FA_HOME/secrets/master.key` | server uid | 400 | Opens every sealed value; never in a backup |
| `FA_BACKUP_DIR` | root | 700 | Encrypted backups; on a second disk |
| `FA_HOME/ops.log`, `reports/` | root | 600 / 700 | What was done; doctor reports (masked) |
| The checkout's `deploy/`, `scripts/` | your user | not group/other writable | Run as root: write access would be root access |

And on the host, each after asking: Docker from Docker's own repository (key
fingerprint shown, optional pin in `deploy/versions.env`), automatic security
updates, `ufw` with only SSH (plus 80 and 443 on cloud). It never changes
SSH; doctor warns on password or root login (HOST-012). The containers run
as a non-root user with a read-only root file system, no capabilities and
`no-new-privileges`; the server's port is bound to 127.0.0.1 only.

The scripts themselves: `umask 077`; secrets never on a command line, in
output or in `ops.log`; `deploy/.env` read, never executed; doctor output
masks secret values, emails and token-like strings; third-party images
pinned by digest (DECISIONS 924).

## Accepted risks (read before signing off)

| # | Risk | Why accepted |
|---|---|---|
| 343–348 | The privacy guard misses names of non-members, misspelled health terms, some address shapes; `personal` text goes out after redaction | Guard hides what it knows; `sensitive` is the way to keep text home |
| 236–239 | Small consent-adjacent gaps (peer summaries in system context, queued email after turning a plugin off, stream refresh scope) | Recorded with their revisit point |
| 301 | Google consents do not check the account matches the sign-in account | The member's own choice |
| 895, 901 | Pi + desktop: LAN traffic to the AI host unencrypted; that listener has no login, only a firewall rule | Home LAN; "AI off" documented as the alternative |
| 909 | Cloud: the provider can read disk and memory | Visible choice of hosting phase H3 |
| 925 | Docker's apt key is trusted on first use over HTTPS (Docker publishes no fingerprint on its install pages) | Same as Docker's own instructions; a pin can be added |

## Reviewing a change

- [ ] New data: labelled; money or health → `sensitive`?
- [ ] Anything sensitive in an event payload, log line, summary card, task
      title, notification or test fixture? (rule 6)
- [ ] New outward call: through `fa-gateway`? Allowed hosts listed in the manifest?
- [ ] New route: behind sign-in, CSRF, and the consent check?
- [ ] New permission in a plugin manifest: the least needed?
- [ ] New file on the host: owner and mode, and in or out of backups on purpose?
- [ ] New script running as root: no secrets in arguments or output?
- [ ] Data packs: source and a named human reviewer?

## Open security items

In [DECISIONS, Open items](../DECISIONS.md#open-items): guard `invalidate()` on
member changes; human review of the health-term and finance word lists;
Google scope classification for Calendar and Tasks. Unverified on hardware:
the AI host's `DOCKER-USER` rules, disk encryption on a real Pi.
