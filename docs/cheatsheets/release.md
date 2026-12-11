# Release and QA cheat sheet

Guide: [roles/release.md](../roles/release.md).

## Is the merge commit releasable?

```sh
gh run list --branch main --limit 5               # every workflow green? (CI and E2E)
scripts/pin-images.sh --check                     # image pins still match
git diff --stat LAST_RELEASE..main -- wit schemas docs/DATA_FORMATS.md   # contract changed?
git diff LAST_RELEASE..main -- 'plugins/*/manifest.toml' | grep -n '^[-+]version'   # plugin versions raised?
```

## Try it on a trial host first

```sh
sudo deploy/fa init desktop --local               # once, on any Linux machine with Docker
sudo deploy/fa update apply --only app            # backup, pull, build, health check
sudo deploy/fa plugins install
sudo deploy/fa doctor --online --report
# rollback rehearsal, once per milestone (asks for the sheet's backup key):
sudo deploy/fa upgrade rehearsal && sudo deploy/fa rollback
```

## Acceptance scenarios (DESIGN_SPEC §13)

```sh
cd web && npm run e2e:build && npm run e2e        # the browser suite
npm run e2e -- tests/s04-plugin-upgrade.spec.ts  # one scenario (files s01…s12)
```

## Release note template

```
Version: <git describe>   Image: family-assistant/fa-server:<tag>
Changes: <user-visible, one line each>
Plugins: <id old → new, new permissions to approve>
Operators: sudo deploy/fa update apply --only app && sudo deploy/fa plugins install
Not tested automatically: <hardware, live services>
Rollback: sudo deploy/fa rollback (data entered after the upgrade is lost)
```
