# `tests/` — what lives here, and which of it is *data*

Four directories, three kinds. The distinction matters because "a JSON file under `tests/`" can mean
very different things: an input a driver executes, an input a fixture image must satisfy, or a
byproduct of a build.

| Directory | Kind | Owns | Read by |
|---|---|---|---|
| [`consumers/`](consumers/README.md) | **host** | Downstream Apps and suites that consume packages (RN App, Tauri workbench, desktop browser suite, `packaged/` artifact consumer) | their own gates |
| [`scenes/`](scenes/README.md) | **data** — central side | Lane-neutral UI plans: `wait`/`tap`/`type`/`read`/`handoff` over `data-testid` controls | Tauri scene executor, desktop Playwright runner, iOS/Android in-process drivers, plan guards |
| [`conformance/`](conformance/README.md) | **data** — peer side | GATT fixture profiles (`profile_id`, services, characteristics) and what a built firmware image must answer | `peripherals/`, `tools/rf/` and desktop/Tauri RF recipes |
| [`peripherals/`](peripherals/nrf52840/README.md) | **harness** | Fixture implementation, protocol/control code, and software tests (`nrf52840/tests/`) | host actions of RF scenes; firmware build gates |

Production Android AAR and Apple SwiftPM packaging descriptors (`crates/bleng-ffi/{android,apple}/`) live outside `tests/`.

```mermaid
graph LR
    scenes["tests/scenes - central-side plans"]
    conformance["tests/conformance - peer-side profiles"]
    consumers["tests/consumers - Apps and suites"]
    peripherals["tests/peripherals - fixture harness"]
    consumers -->|executes| scenes
    peripherals -->|implements| conformance
    consumers -.->|talks over RF to| peripherals
```

## The two data roots, and why they are not merged

`scenes/` and `conformance/` are **opposite ends of the same link**:

- `scenes/` says what the Central (App, window) does, and asserts it through controls the UI must
  declare. A plan never names a service UUID.
- `conformance/` says what the Peripheral exposes: services, characteristics, properties, initial
  values, and the build contracts a flashed image must satisfy. A profile never names a control.

Merging them would put the peer's GATT database next to the App's click path and break the
`BLENG_SCENE_COORDINATION` handoff, whose whole point is that the two sides are described
separately. See [`conformance/README.md`](conformance/README.md).

## Why the profiles sit at the root of `conformance/`

Until 2026-11-29 they lived one level deeper, under `tests/conformance/scenarios/`. That level only
repeated the concept (`conformance` already says it), and worse, it made `scenarios` read like a
sibling of `scenes` when the two describe opposite ends of the link. The profiles are now the root
of `conformance/`; `fixture-contracts/` for build receipts is its only child.

Historical reports under `docs/testing/reports/` keep older paths on purpose: they describe what
was true when they were written.
