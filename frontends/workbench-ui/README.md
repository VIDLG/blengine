# Shared BLE workbench UI

[English](README.md) · [简体中文](README.zh-CN.md)

The [RN quickstart](../../examples/react-native-bleng-quickstart/README.md),
[formal RN host](../../tests/consumers/react-native-bleng/README.md) and
[Dashboard](../dashboard/README.md) compile the same React Strict DOM (RSD) components from
[`src/index.ts`](src/index.ts). This private source package has no install step or BLE dependency.
Each app supplies one React runtime and `react-strict-dom@0.0.55`.

- `ScanOverview` separates scan, link, GATT and notification phases. Result rows count what the
  host displays, not distinct devices or a radio verdict.
- `DeviceList` renders either actionable sightings with host-provided keys and callbacks, or
  read-only sample text. The formal hosts retain only bounded observations for this view;
  connecting to the latest capability stays in their pinned consoles.
- `GattDetails` renders service or characteristic rows, topology counts and values. `null` means
  no discovered topology; omitting `topology` suppresses the formal summary. Hosts attach actions
  to their own connection/session, never to a displayed UUID or list index.
- `SessionHeader`, `SessionSnapshot`, `CommandOutcome`, `ActionLedger` and `SessionEvidence` share
  the formal hosts' presentation. An initialization snapshot is not a live adapter observation.
  The machine ledger follows the pinned commands; the longer evidence text belongs in content.
- `CommandStrip` owns the order and default labels for the scan, link, GATT, notification,
  pairing and inventory rows. Hosts supply the scene IDs and each action's enabled state,
  callback and optional title. The RN wrapper registers each command on commit.
- `NotificationHistory`, `ScanStatus`, `ActionRow` and `ActionButton` render observations and
  explicit actions. The host owns admission, cancellation, errors, retention and cleanup.
  RSD maps `data-testid` to native `testID` and `onClick` to the native press event.

## Rendering and checks

Metro watches the source directory and resolves React, RSD and Babel helpers from the app. The
RN preset uses `platform: 'native'`; Jest runs the [native tests](tests/Scan.native.test.tsx)
against the actual native export. TypeScript and Metro both use `src/index.ts`; there is no
separate declaration surface. Both quickstart checks and the formal host resolve the native
RSD declarations. Dashboard checks the same TSX against the web entry. Scene vocabulary imports
are type-only so the quickstart does not load the scene runtime. Do not install a second React here.

Vite 8 compiles RSD's web defaults and `css.create` through Dashboard's existing Astryx StyleX
pass. Keep styles static: the browser and Tauri policies prohibit inline style injection. A change
to `src/` or `package.json` invalidates Dashboard's build stamp, not the separate Tauri quickstart.

From the repository root with the hosts' dependencies prepared:

```sh
pixi run just react-native::quickstart-typecheck react-native::quickstart-compile
pixi run just react-native::formal-host-check react-native::formal-host-test
pixi run just desktop::web-gate desktop::web-stale
```
