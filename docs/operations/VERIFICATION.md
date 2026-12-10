# What is tested, and what you need to verify

The operator scripts (`deploy/fa`) were built without the real machines. This
page says which parts are proven in CI, on every pull request, and which only
a person with the hardware, accounts and domain can check. Each untested
item has the exact commands and what you should see. When you have checked
one, tick it here and add the date. When one fails, record what happened in
`docs/DECISIONS.md` (Open items).

Status as of 2026-12-09 (M9, PR #25).

## Proven in CI on every pull request

| What | How (job in `.github/workflows/ci.yml`) |
|---|---|
| `init desktop --local` on a fresh Ubuntu runner: settings, folders and modes, keys and recovery sheet, nightly backup schedule, run twice without changing the key | `init` |
| `start`, `status`, `plugins list`, `plugins install` (every plugin in the image), `backup`, `backup drill` with the key from the sheet, `doctor` (no failures in files, run, backup, plugins; the admin email masked), `update` check, `restart`, `stop` | `init` |
| `init` installs Docker Engine, Compose and buildx from Docker's repository on fresh Ubuntu 22.04 and 24.04, Debian 12 and 13 (amd64), and Debian 12 on arm64 | `init-packages` |
| The image with every plugin inside; a plugin installed through the running server; `ai check` with nothing configured | `image` (`deploy/smoke-test.sh`) |
| The arm64 image on a real arm64 machine; a home-server backup restored there | `image-arm64`, `pi` |
| A home-server backup restored into the cloud stack, served over HTTPS by Caddy (local certificate) | `image` (`deploy/cloud-test.sh`) |
| Every plugin and a freshly scaffolded one: build, clippy, validate, scenarios | `plugins` |
| shellcheck on every script; every documentation link; `doctor` against a broken settings file | `scripts` |
| AI key checks against a fake server (Anthropic, Gemini, OpenAI-compatible) | `check` (`crates/fa-gateway/tests/adapters.rs`) |

A runner is not your machine: it has no systemd-managed Docker you set up,
no SSH session to lose, no second disk, no GPU and no real domain. The items
below cover that gap.

## Untested: verify on your machines

Tick each one: `[x] 2026-12-.. by <name>`.

### Any host

- [ ] **Docker's signing key.** `init` prints the fingerprint of the key it
  downloads. CI saw `9DC8 5822 9FC7 DD38 854A E2D8 8D81 803C 0EBF CD88` on
  2026-12-09. Compare it with a source you trust (Docker's documentation, or
  someone who installed Docker before). If they match, set
  `DOCKER_APT_FINGERPRINT=9DC858229FC7DD38854AE2D88D81803C0EBFCD88` in
  `deploy/versions.env` so that every later `init` refuses a different key.
- [ ] **`deploy/versions.env` review.** Check each minimum version and limit
  against the source named beside it, then fill in the reviewer line (rule
  10: figures come from reviewed data).
- [ ] **Firewall over SSH.** On a machine you reach over SSH, run
  `sudo deploy/fa init desktop` and accept the firewall. Expect: your SSH
  session stays open, `sudo ufw status` shows only OpenSSH (plus 80 and 443 on
  cloud), and a new SSH login still works. Keep a console open in case it does
  not.
- [ ] **Nightly backup runs by itself.** The day after `init`:
  `sudo tail /var/log/fa-backup.log` shows a backup at 02:30, and
  `sudo deploy/fa doctor --only backup` passes BACKUP-001 and BACKUP-002.
- [ ] **Backups on a second disk.** Mount a second disk at `FA_BACKUP_DIR`.
  Expect: doctor's FILES-004 warning disappears.
- [ ] **Disk encryption detected.** On a LUKS-encrypted data disk, doctor
  passes FILES-007. On an unencrypted one, it warns.
- [ ] **Google sign-in.** Create the OAuth client (deploy/README section 4),
  fill `FA_GOOGLE_CLIENT_ID` and `_SECRET`, `sudo deploy/fa restart`. Expect:
  ENV-007 passes and the admin can sign in.
- [ ] **Email.** Fill the `FA_SMTP_*` settings, then
  `sudo deploy/fa doctor --online`. Expect: ENV-011 and NET-001 (the mail
  server accepts TLS with a valid certificate) pass, and a notification
  arrives by email.
- [ ] **Real AI keys.** Set `FA_CLOUD_API_KEY` (and the provider), then
  `sudo deploy/fa ai check`. Expect: `ok` for the cloud step and its model
  listed. Then set a wrong key: expect a failure that names the setting and
  never prints the key. The check lists models only and costs nothing.
- [ ] **Update, then roll back.** With a newer commit on `main`:
  `sudo deploy/fa update` lists it; `sudo deploy/fa update apply --only app`
  takes a backup, upgrades and reports healthy; `sudo deploy/fa rollback`
  returns to the previous image and its backup.
- [ ] **OS and Docker updates.** `sudo deploy/fa update apply --only os,docker`.
  Expect: packages upgraded, Docker's packages only in the docker step, and the
  server healthy again afterwards.
- [ ] **Image updates.** When `sudo deploy/fa update` reports a newer
  cloudflared, Caddy, Ollama or speech image, `update apply --only images`
  switches to it, and goes back by itself if that service does not start.
- [ ] **A plugin built elsewhere.** On a development machine,
  `scripts/plugin-bundle.sh /tmp/b car-care`. Copy `/tmp/b/car-care/<version>`
  to the host, then `sudo deploy/fa plugins install --from DIR`. Expect: the
  printed sha256 matches the bundle's `index.json`, and Settings, System asks
  you to approve it if its permissions are new.

### Desktop with the GPU (hosting phase H1, local AI)

- [ ] `sudo deploy/fa init desktop` and accept the local AI servers.
- [ ] `sudo deploy/fa ai gpu`. Expect: the Ollama log lines it shows name the
  GPU (ROCm), not CPU only.
- [ ] `sudo deploy/fa ai update`, then `sudo deploy/fa ai check`. Expect: the
  model downloaded, `ok` for step 2 and voice.
- [ ] Ask something in the app that goes to step 2. Note how long it takes;
  if it is too slow, try another model with `sudo deploy/fa ai use MODEL`.
- [ ] `sudo deploy/fa update --only models` a week later: lists the model,
  and `apply` re-pulls only what changed.

### Raspberry Pi 5 (hosting phase H2)

- [ ] On the Pi (64-bit Raspberry Pi OS): `sudo deploy/fa init pi`. Expect:
  Docker installed (as in CI on arm64 Debian), and the HOST checks pass or
  warn with a reason: HOST-003 memory, HOST-004 the 16 KB page kernel (the Pi
  5 default; whether the image runs on it is part of this check).
- [ ] The image: either build on the Pi (slow), or cross-build on the
  desktop and load it (deploy/README section 12). Then `sudo deploy/fa start`.
  Record in `docs/DECISIONS.md` the Pi model, the OS, the page size
  (`getconf PAGESIZE`) and how long the server takes to answer after start.
- [ ] Moving the desktop's data to the Pi: backup on the desktop, restore on
  the Pi (GETTING_STARTED section 6). Expect: the family signs in and sees
  their data. CI does this with test data, not real data.
- [ ] Optional, AI on the desktop for the Pi (deploy/README section 12):
  `sudo deploy/fa ai check` on the Pi reaches the desktop's models over the
  LAN.
- [ ] A week of use: `sudo deploy/fa doctor` shows no new warnings, and
  `vcgencmd get_throttled` says `throttled=0x0` (doctor does not check heat or
  power).

### Cloud VM (hosting phase H3)

- [ ] `sudo deploy/fa init cloud` on the VM, with a DNS record for your name.
- [ ] `sudo deploy/fa start`, then `sudo deploy/fa doctor --online`. Expect:
  RUN-003 and RUN-004 pass: a Let's Encrypt certificate and no Caddy
  certificate errors (CI only sees Caddy's local certificate).
- [ ] Move the home server's data there: backup at home, restore on the VM
  (GETTING_STARTED section 6), then sign in and see the family's data.
- [ ] The provider's firewall allows only 22, 80 and 443.
- [ ] Backups go to the second (block storage) disk, and the Drive copy
  works if it is on.

### Cloudflare Tunnel (desktop or Pi)

- [ ] Create the tunnel and set `TUNNEL_TOKEN` (deploy/README section 3).
  `sudo deploy/fa start`, then `sudo deploy/fa doctor --online`. Expect:
  RUN-003 (the public address answers with a valid certificate) and RUN-004
  (tunnel connected) pass, and HOST-010 lists no public ports except SSH.

## Accounts, data reviews and manual checks (from earlier milestones)

These come from the open items in `docs/DECISIONS.md` that need a person:
an account, a judgement, or a device this work could not use. They are
listed here so there is one checklist. When one is done, tick it here and
remove its row from the open items with a decision entry saying so.

### Before the first family member signs in

- [ ] Domain name, email sending method, backup disk (DECISIONS open item, M0).
- [ ] Google Cloud project: user type "Personal" if offered when you create
  it, otherwise External, published to production (M0).
- [ ] While adding the Calendar and Tasks scopes to the consent screen, note
  whether the Cloud Console marks them sensitive. Google's API pages
  (Calendar and Tasks "Choose scopes", read 2026-12-10) do not say; the
  console does, when the scope is added (M3).
- [ ] Before turning on the Drive backup copy: enable the Google Drive API in
  the Cloud project.
- [ ] After enrolling a hub display: in Settings, Sharing, share with the
  household only what belongs on a wall.

### AI accounts

- [ ] The cloud LLM key (Anthropic by default, DECISIONS 307), and its web
  search price against the $8 research share in the pricing data pack (M4).
- [ ] The TypeSafe (Jev) key from console.typesafe.ai; its homepage still
  said "early access" when checked (M4).

### Data packs: a person reviews the figures, then records their id and date

- [ ] `plugins/home-maintenance/assets/default-intervals.json`, against its
  sources' exact pages (before the plugin is turned on).
- [ ] The health-coach starting numbers and the thresholds that offer a habit
  (DECISIONS 553).
- [ ] `plugins/retirement-tax-planner/assets/us-federal-tax-2026.json`
  (`reviewed_by`, `reviewed_on`); until then the plugin refuses the tax
  estimate (DECISIONS 618). Also confirm with the IRS the 2026 IRA and
  employer-plan contribution deadlines and the filing date, then add them
  (DECISIONS 617).

### Raspberry Pi extras

- [ ] On the desktop, the `qemu-user-static` and `docker buildx create` steps
  of deploy/README section 12, then the cross-build.
- [ ] If the Pi uses the desktop's AI: test the `DOCKER-USER` firewall rules
  from a device other than the Pi; the AI ports must answer the Pi only
  (DECISIONS 894).

### Before release: accessibility, by hand

- [ ] A real screen reader (VoiceOver on iOS and macOS, TalkBack, NVDA or
  JAWS) over each screen in Senior and Standard mode: reading order, live
  regions spoken once (DECISIONS 848), the skip link and form error links.
- [ ] In a real browser: colour contrast as drawn (DECISIONS 842); text-only
  zoom and page zoom to 200% on a phone-width screen; a keyboard-only walk
  through each screen; touch target sizes in Senior mode; Windows
  high-contrast mode.
