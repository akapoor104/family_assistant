# Browser end-to-end suite (WP-6.8 part b)

Playwright (Chromium) drives the built web app against the real `fa-server`
router, store and wasm plugins. External services are fakes; the clock is fake.
Nothing here is live and nothing is copied from real life.

## What runs

`node e2e/harness/serve.ts` (started by Playwright's `webServer`) does this:

1. Starts the fakes (`harness/fakes.ts`): an OIDC identity provider, Google
   OAuth with a Calendar/Tasks recorder, a local model and speech service,
   Jev, and an Anthropic-shaped cloud model. Each records what it receives.
2. Starts `crates/fa-server/examples/e2e_server.rs`, a test-only example that
   wires the server like `main.rs` but with a fake clock and a control port.
   It is not in the release binary or the Docker image.
3. Seeds a synthetic family through the public API (`harness/seed.ts`).

Ports are fixed from 18080 (server, fakes, clock, ready). One worker, scenarios
in file order against one stack.

## Run it

From `web/`, after `npm ci` and `npx playwright install chromium`:

```
npm run e2e:build     # plugins (wasm32-wasip2), test server, web app; slow the first time
npm run e2e:check     # type-check the suite
npm run e2e           # run every scenario
```

To keep one stack up while writing a test: `node e2e/harness/serve.ts` in one
terminal, then `FA_E2E_REUSE=1 npx playwright test -c e2e/playwright.config.ts s06`.
The stack keeps its state (clock, data), so restart it for a clean run.

## Scenario map (DESIGN_SPEC section 13)

| # | Scenario | Spec | Status |
|---|---|---|---|
| 1 | Senior intake, confirm, Calendar | `s01-senior-intake` | Passes: the plain-task offer reads "on the 14th" as its due date (DECISIONS 884), so Calendar gets the event. No plugin claims "eye appointment" yet |
| 2 | Child PIN on the family tablet | `s02-child-pin` | Passes |
| 3 | Health summary to the other parent | `s03-health-summary` | Passes |
| 4 | Plugin upgrade and rollback | `s04-plugin-upgrade` | Passes, including the live version's name after rollback (DECISIONS 885) |
| 5 | Offline use | none | Not a browser scenario: home-maintenance and car-care never call `decide`, tasks are core, and the coaches' scenario tests run with `decide` unavailable (DECISIONS 886). No test cuts the network |
| 6 | Budget cap | `s06-budget-cap` | Passes, driven by shopper research (see DECISIONS 867) |
| 7 | Restore from backup | none | Not a browser scenario: `crates/fa-cli/tests/drive.rs` `backup_uploads_the_encrypted_archive_and_restore_fetches_it_back` (fake Drive) and the local backup/restore tests |
| 8 | Car Care not available | `s08-no-car-care` | Passes |
| 9 | Two households | `s09-two-households` | Passes |
| 10 | Health reminder generic title | `s10-health-reminder` | Passes. The exact "Health reminder" Calendar title is `test.fail`: Calendar gets "Private reminder" today |
| 11 | Birthday gift research | `s11-birthday-gift` | Passes; checks the cloud fake received an age and no name |
| 12 | Child task approval | `s12-child-task-approval` | Passes |
| extra | Hub display; Family and Feed | `s14-hub-and-family` | Passes |
| extra | Browser accessibility: contrast as drawn, reflow at 320 px, 200% browser text, keyboard focus, touch targets, forced colours, in Standard, Senior and Kid mode | `s15-browser-a11y` | Passes (DECISIONS 964) |

## Not covered

- Speech in the browser (headless Chromium has no microphone); see `crates/fa-server/tests/voice.rs`.
- Real Google, real models, real identity providers.
- Other browsers, phones, and visual regression. A screen reader is a manual check.
- Timing over days of real use; the fake clock jumps in steps of at most an hour.

## Known gaps the suite records

`test.fail` marks a step that does not match the product today. When the product
changes, the step starts passing and Playwright fails the run until the marker is removed.

- `s10`: the Calendar title is exactly "Health reminder". Today a sensitive task
  reaches Calendar under its public title ("Health check-in") or "Private
  reminder"; DESIGN_SPEC gives "Health reminder" only as an example, so this is
  accepted wording (DECISIONS 886), kept here in case the wording is aligned.
