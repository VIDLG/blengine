# Desktop dashboard toolchain: npm → pnpm (2026-11-27)

Candidate evidence for `PLAN.md` §5.7. Tooling only: no protocol, contract, ABI or UI
behaviour change.

## Decision

`examples/desktop/ui` is built with **pnpm 12.4.1**, provided by `pixi` (`pixi add pnpm`), and
`pnpm-lock.yaml` is the one committed lockfile (`package-lock.json` deleted). The user asked
for pnpm with a fast registry for installs; the mirror is **not** committed.

## What changed

| File | Change |
|---|---|
| `pixi.toml`, `pixi.lock` | `pnpm >=12.4.1,<13` added next to the existing `nodejs` |
| `examples/desktop/ui/package.json` | `"packageManager": "pnpm@12.4.1"` |
| `examples/desktop/ui/pnpm-lock.yaml` | new, 89 913 bytes, 273 resolved entries |
| `examples/desktop/ui/package-lock.json` | deleted |
| `examples/desktop/ui/pnpm-workspace.yaml` | new: `allowBuilds` + one `minimumReleaseAgeExclude` |
| `just/desktop/mod.just` | `web-deps` = `pnpm install --frozen-lockfile`; `web-check`/`web`/`web-test`/`web-e2e` use `pnpm` |
| `examples/desktop/tauri/tauri.conf.json` | `beforeDevCommand`/`beforeBuildCommand` = `pnpm --dir ../ui run …` |
| READMEs, `docs/testing/desktop.md`, `PLAN.md` §5.7 | commands and the lockfile/allowlist rules |

## Two pnpm 12 policies that had to be decided, not bypassed

**1. Install scripts are blocked by default.** pnpm 12 fails an install that would run an
unapproved `postinstall` (`ERR_PNPM_IGNORED_BUILDS`) and no longer reads the decision from
`package.json`. Three packages actually need one, so `pnpm-workspace.yaml` names exactly
those:

```yaml
allowBuilds:
  "@astryxdesign/cli": true
  "@astryxdesign/core": true
  esbuild: true
```

`@astryxdesign/core`/`cli` prepare their shipped assets in `postinstall`; `esbuild` selects
its platform binary. Nothing else runs at install time, and adding a fourth entry is a
reviewed change to this file.

**2. `minimumReleaseAge` is enforced (24 h).** The first resolve was rejected
(`ERR_PNPM_MINIMUM_RELEASE_AGE_VIOLATION`) because `vite@8.4.0` — required by
`@astryxdesign/build`'s peer range — was published about 20 hours earlier. Rather than turn
the gate off, the one deliberate pin is named:

```yaml
minimumReleaseAgeExclude:
  - vite@8.4.0
```

A future dependency that is too new still fails with a clear message.

## Mirror handling

Installs were run as `pnpm --dir examples/desktop/ui install --registry=https://registry.npmmirror.com`.
The lockfile records integrity hashes only: `grep -c npmmirror examples/desktop/ui/pnpm-lock.yaml`
→ `0`. No `.npmrc` is tracked; a machine that wants the mirror passes the flag or sets it in
its own pnpm config, and CI resolves from the default registry with `--frozen-lockfile`.

## Validation

| Check | Result |
|---|---|
| `pnpm install` (mirror) | 273 entries, postinstalls for exactly the three allowed packages |
| `pnpm install --frozen-lockfile` | `Lockfile is up to date`; supply-chain policy check passes |
| `desktop::web-gate` (pnpm typecheck + 13 Vitest tests + build) | passed |
| `desktop::web-e2e` (4 Playwright tests, real Chrome, real daemon) | 4 passed |
| `desktop::scenes` (8 fake feature scenes) | 8 passed |
| `desktop::scenes-radio`, `desktop::scene-radio radio-connect`, `desktop::scene-radio radio-gatt` | passed (see [`2026-11-27-desktop-radio-peer.md`](2026-11-27-desktop-radio-peer.md)) |
| `just --fmt --check` | passed |

The root `package.json` used by the docs workflows still installs with npm; only the desktop
dashboard moved, and no workflow file references the UI lockfile.

## Not decided here

- Whether the other npm projects in the tree should also move. This change is scoped to
  `examples/desktop/ui`, the only one whose build is embedded into a shipped binary.
- pnpm's `minimumReleaseAge` is a young setting; if a future dependency trips it, the same
  rule applies — name the exact pin in the exclude list with a reason, or wait.
