# `packaged/` — the artifact-only consumer

[English](README.md) · [简体中文](README.zh-CN.md)

This consumer installs two BLEngine npm packages, `@blengine/react-native-bleng` and
`@blengine/tauri-bleng`. The Tauri guest includes its generated contract types. A downstream
window imports types such as `AdapterSnapshot`, `ScanFilters` and `GattService` from the guest
entry point. No separate schema package, workspace alias or dependency override is needed.

## Run the checks

```sh
pixi run just package::smoke                 # pack development artifacts and test them
pixi run just package::release-smoke         # test an existing release export offline
```

`package::smoke` runs `package::all` first and allows registry access for external dependencies
by default. Pass `--offline` for a warm pnpm store. `package::release-smoke` consumes the existing
export without rebuilding it. Pass `--allow-registry` if its external dependencies are uncached.

Both commands create a fresh project outside the checkout. The runner copies the consumer and
its shared test vectors, verifies the copied tarballs, and sets two `file:` dependencies using
the filenames from the development manifests or `release.json`.

| Package | Development tarball | Release asset |
|---|---|---|
| `@blengine/react-native-bleng` | `blengine-react-native-bleng-<version>.tgz` | `react-native-bleng-<version>.tgz` |
| `@blengine/tauri-bleng` | `blengine-tauri-bleng-<version>.tgz` | `tauri-bleng-<version>.tgz` |

The checked-in `package.json` points to development tarballs under
`dist/@blengine/<name>/<version>/`. The packaging tests check those paths against `VERSION`
and the source manifests. Each smoke starts without a lockfile or `node_modules` so previous
installs cannot supply missing files.

## What the checks cover

| Step | Evidence |
|---|---|
| `pnpm install --ignore-scripts` | The runner checks installed package metadata and entry bytes against each verified archive. |
| `tsc --noEmit` | `src/react-native.ts` and `src/tauri.ts` use public exports with strict checking and no `paths` or `baseUrl`. The guest must preserve the types of scan filters and operation results. |
| `jest --runInBand` | The installed entry points load and the facade tests exercise their behavior. Only React Native and the Tauri API are stubbed. |

Both packages ship TypeScript source. `jest.config.js` lets `@swc/jest` transform `@blengine`
modules in both the regular `node_modules` layout and pnpm's `.pnpm` layout. These checks run in
Node. Native integration and device behavior require the corresponding platform hosts.
