# `packaged/` — the artifact-only consumer

This lane answers one question: **can a stranger with nothing but the tarballs in `dist/` install
them, compile against them, and load them?** It resolves no source checkout of `integrations/` or
`crates/`; the only local inputs are the packed artifacts.

```sh
pixi run just package::smoke   # = package::all, then install, typecheck and jest
```

`package::smoke` depends on `package::all`, so the lane can never pass against a stale artifact.

## What it proves, in three steps

| Step | Command | A defect it catches |
|---|---|---|
| install | `pnpm install --ignore-scripts` | a `file:` path that no pack would produce; a dependency the tarball forgot to declare |
| compile | `tsc --noEmit` | an export that was renamed or dropped; a wire type the guest no longer re-exports |
| run | `jest --runInBand` | an entry point that throws at load; behavior that drifted from the shipped code |

The runtime step is where a packaging defect actually surfaces. The React Native barrel imports
`react-native` and the Nitro bridge at module load, and the Tauri guest imports the Tauri API; if
the packed tree is missing a file or names a module it does not declare, `tsc` is still happy and
jest is not.

## What it is not

It does not replace `tests/consumers/react-native-bleng`. That App is a **source-checkout host**:
it links `integrations/react-native-bleng` directly, so an edit is testable immediately. This lane
answers the other question — "did the *packed* thing keep working?" — and is deliberately slower
because it repacks first. One directory cannot be both without either slowing the inner loop or
letting the artifact proof go stale.

Native escalation: `tests/consumers/android|apple` already consume artifacts (the staged UniFFI
image and the AAR/SwiftPM packages) rather than backend sources. This lane is the same rule applied
to the JavaScript package line. `.work/staged` is a **build input**, never a deliverable — see
[`packaging.md` §4.0](../../../../docs/research/integrations/packaging.md).

## The pinned paths

`package.json` names each tarball as
`file:../../../dist/<name>/<version>/<scope>-<name>-<version>.tgz`. Those three paths are the only
place a version bump has to be written twice; `tools/test_dist_consumer.py` and
`tools/test_versions.py` fail when they disagree with `VERSION` and the packed source's own
`package.json`, so a bump cannot silently leave this lane pointing at a tarball that will not be
built.

`pnpm-workspace.yaml` carries one `overrides` entry: `@blengine/tauri-bleng` depends on
`@blengine/bleng-protocol@0.0.1`, a version that exists only in `dist/`, and pnpm resolves each spec
independently — a direct `file:` dependency does not satisfy the transitive range. This is also why
the lane is real evidence: it proves an integrator can install *both* tarballs and get a
compilable graph.

`pnpm-lock.yaml` is not tracked (see `.gitignore`): the lane must run against whatever `dist/`
currently holds, and the artifact's own `manifest.json` is where its sha256 lives.

## The two facts worth copying into an App

1. **The packages ship TypeScript source**, so they must pass the transform. In `jest.config.js`
   that is the `@blengine` allowlist; under pnpm the package physically lives at
   `node_modules/.pnpm/<hash>/node_modules/@blengine/...`, so the pattern names both layouts.
   Without it jest fails on the first `export type`.
2. **`react-native`, `react-native-nitro-modules` and `@tauri-apps/api` are stubbed here**, and
   only here: this lane has no native binary and no Tauri runtime. Everything else under test is
   the installed tarball, unmocked.

## Files

| File | Why |
|---|---|
| `src/react-native.ts`, `src/tauri.ts` | downstream programs: compile-time proof (a renamed export fails here) |
| `src/react-native.test.ts`, `src/tauri.test.ts` | runtime proof: the installed entry loads and keeps its behavior |
| `src/native/*.mock.ts` | the three stubs above, each stating what it replaces |
| `tsconfig.json` | `strict`, `noEmit`, `skipLibCheck`; no `paths`/`baseUrl`, so no alias can point at the checkout |
| `jest.config.js` | `@swc/jest` transform (this lane is not about RN rendering), `testEnvironment: 'node'` |
