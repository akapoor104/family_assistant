# Architecture cheat sheet

Guide: [roles/architecture.md](../roles/architecture.md).

## One picture

```
 Browser (SvelteKit PWA)
     │ HTTPS (Cloudflare Tunnel or Caddy)
 ┌───▼──────────────────────── fa-server (one process) ─────────────────────────┐
 │ HTTP API · sessions · CONSENT (the only decision point) · audit               │
 │   │                │                  │                    │                 │
 │ fa-host          fa-bus             fa-gateway           fa-notify/google   │
 │ Wasm plugins     events, schedule,  rules → local model  inbox, email, push, │
 │ (sandboxed)      tasks              → Jev → cloud        Calendar, Tasks,    │
 │   │ host services only              privacy guard, budget Drive              │
 │ fa-store ── one SQLite file, sensitive fields sealed with the master key    │
 └─────────────────────────────────────────────────────────────────────────────┘
       optional: ollama + speech (same host, or desktop over LAN for a Pi)
```

## Where to look

| Question | Answer in |
|---|---|
| What may a plugin call? | PLUGIN_SDK §4; `wit/` |
| How does a screen get drawn? | ARCHITECTURE §5.1; PLUGIN_SDK §5 |
| Who may see what? | DESIGN_SPEC §5; ARCHITECTURE §6 |
| When does AI leave the house? | ARCHITECTURE §7; DESIGN_SPEC §9 |
| How is a plugin upgraded without restart? | ARCHITECTURE §3 (hot-swap) |
| Where does each table live? | ARCHITECTURE §8; `crates/fa-store/migrations/` |
| Which host runs what? | ARCHITECTURE §10; operations/GETTING_STARTED §1 |

## Quick checks on a diff

```sh
git diff --stat main -- wit schemas docs/DATA_FORMATS.md   # contract touched? (rule 1)
git diff main -- crates plugins ':!crates/fa-gateway' | grep -nE '^\+.*(reqwest|api\.anthropic|api\.openai|generativelanguage)'   # model calls outside fa-gateway? (rule 7)
git diff main -- deploy/compose*.yaml | grep -n 'image:\|ports:'        # new service or port? (rule 9)
cargo tree -p fa-plugin-sdk --depth 1                                   # SDK stays small
```

## Numbers to remember

Plugin call limits 2 s (10 s with `classify`/`web`), 64 MB · consent levels
none / summary / full · data classes public / personal / sensitive · ladder
steps 1 rules, 2 local, 3 Jev, 4 cloud · hosted AI cap $20 a month by
default, $8 of it research · backups 7 daily, 4 weekly, 12 monthly.
