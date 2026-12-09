# Operator guide (infrastructure, family admin)

You run the host: install it, keep it healthy and current, back it up, and
get it back when something breaks. You never need to read code.
Cheat sheet: [cheatsheets/operator.md](../cheatsheets/operator.md).

## What you own

| Area | Tool | Reference |
|---|---|---|
| The host: OS, Docker, firewall, disks | `deploy/fa init`, `deploy/fa update` | [GETTING_STARTED](../operations/GETTING_STARTED.md) |
| Settings and secrets | `deploy/.env`, `FA_HOME/secrets/master.key`, the recovery sheet | [deploy/README §2, §5](../../deploy/README.md#2-folders-keys-and-the-recovery-sheet) |
| Health | `deploy/fa doctor` | [TROUBLESHOOTING](../operations/TROUBLESHOOTING.md) |
| Backups and restores | nightly cron, `deploy/fa backup drill` | [MAINTENANCE](../operations/MAINTENANCE.md) |
| Upgrades and rollbacks | `deploy/fa update apply`, `deploy/fa rollback` | [MAINTENANCE](../operations/MAINTENANCE.md#how-updates-work) |
| Plugins on the host | `deploy/fa plugins`, Settings, System | [PLUGIN_DEVELOPMENT §5](../PLUGIN_DEVELOPMENT.md#5-deploy) |
| Local AI | `deploy/fa ai` | [deploy/README §11](../../deploy/README.md#11-local-ai-language-and-speech-models) |

## Reading path (about an hour, once)

1. [operations/GETTING_STARTED.md](../operations/GETTING_STARTED.md): choose
   the host and follow it.
2. [operations/MAINTENANCE.md](../operations/MAINTENANCE.md): the calendar.
3. [DESIGN_SPEC §2–§5](../DESIGN_SPEC.md#2-people-roles-and-modes): roles,
   login, opt-in and consent, so you can answer the family's questions.
4. [roles/security.md, "What init sets up"](security.md#what-init-sets-up):
   why the folders and keys are the way they are.
5. [deploy/README.md](../../deploy/README.md): when you need the detail
   behind a step (tunnel, Google client, Drive copy, key rotation).

## Decisions that shape your job

| # | Decision |
|---|---|
| DECISIONS 891 | Pi images are cross-built on the desktop and loaded from a file, no registry |
| DECISIONS 896 | Moving hosts: stop the old one, remove its backup line and tunnel token |
| DECISIONS 902–909 | Cloud: Caddy or tunnel; AI off; the provider holds the disk |
| DECISIONS 920–935 | `deploy/fa`, plugins in the image, image pins, doctor, update |

## Your checklist

**After setup:** `doctor --online` has no FAIL · recovery sheet printed and
stored offline · backup disk is a second disk · one restore drill passed ·
two admins in the app (DESIGN_SPEC §10).

**Weekly:** `doctor`, `update` (2 minutes). **Monthly:** `backup drill`,
`update apply`, `doctor --online`. Full calendar:
[MAINTENANCE](../operations/MAINTENANCE.md#calendar).

**When something breaks:** `doctor --verbose` → the id in
[TROUBLESHOOTING](../operations/TROUBLESHOOTING.md) → if an upgrade caused it,
`rollback`. Keep `--report` files for whoever helps.

## Open items that land on you

From [DECISIONS, Open items](../DECISIONS.md#open-items): Google Cloud
project user type; domain, email method, backup disk; AI keys and a reviewed
pricing file; enabling the Drive API before the first Drive backup;
reviewing data packs (home-maintenance intervals, the 2026 tax pack, the
health-coach numbers) before those plugins are turned on. Hardware items no
one has run yet: a physical Raspberry Pi, the desktop's GPU from containers,
the AI host's firewall rules.
