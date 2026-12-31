# BLEngine dashboard (React + TypeScript + Astryx)

[English](README.md) · [简体中文](README.zh-CN.md)

The **shared front end** for the desktop lane. Both apps consume the same build:

- the [desktop CLI](../../apps/bleng-cli/README.md) embeds `dist/` and `bleng-desktop serve --http` serves it
  at `/` with the protocol at `/ws` from the same origin;
- the Tauri workbench (`tests/consumers/tauri-bleng`) reads it as its `frontendDist`, because the
  scenes drive this dashboard's own `data-testid` surface — a lookalike UI would prove nothing.

The Tauri **quickstart** (`examples/tauri-quickstart`) deliberately does **not** embed this package:
it has its own minimal front end in `examples/tauri-quickstart/ui/`, so a sample of "call the guest
API" does not ship the workbench's machine surface.

It depends on `crates/` (the generated protocol types) and `integrations/` (`@blengine/tauri-bleng`), never
on `apps/`, `examples/` or `tests/consumers/`.

## Components

**Astryx** owns the Dashboard theme, cards and form controls. The [shared React Strict DOM UI](../workbench-ui/README.md)
renders scan phases, device results, GATT rows and actions in the browser and Tauri. The scene
view shares navigation, session snapshots, command strips, status and evidence with the RN host.
Its inputs remain DOM controls; the normal Dashboard's live adapter data is not an initialization
snapshot. The Dashboard still builds filters and binds callbacks to the selected link,
GATT session and attribute IDs.

Vite 8 keeps React Compiler enabled through `@vitejs/plugin-react` v6 and Oxc. Astryx's existing
StyleX pass also recognizes the `css` export of `react-strict-dom`; it compiles both the web
entry's default styles and shared `css.create` calls into external CSS. Keep RSD out of dev
prebundling and Vitest SSR externalization so neither skips this transform. On a cold dev start,
`holdUntilCrawlEnd: false` lets RSD load React's optimized JSX runtime during the crawl. The pnpm workspace
shares Astryx's StyleX version and marks the unused native renderer peer optional for this build.

`src/styles.css` holds page layout and web-only wrapping for multiline readings, borrowing
Astryx's own CSS tokens so light/dark follows the theme. The
`Theme` provider is mounted in `src/main.tsx`; its slug list is the generated
`src/astryx-themes.ts` (`npx @astryxdesign/cli theme add <slug>` regenerates it).

This is a **build-time** tool only: the daemon has no Node runtime and the shipped
binary is Rust. `dist/` is generated (and git-ignored); if it is absent the Rust build
embeds a placeholder page that says how to build it.

## Develop

`pnpm` comes from `pixi` (`pixi run pnpm …`), and `pnpm-lock.yaml` is the one lockfile.
The install itself may use a nearby registry mirror; do not commit a mirror to the
repository (`.npmrc` is not tracked), pass it per command or set it in your own
pnpm config:

```sh
cd frontends/dashboard
pnpm install                      # or: pnpm install --registry=https://registry.npmmirror.com
pnpm run dev                      # http://localhost:5173
```

The dev server proxies `/ws` to `http://127.0.0.1:7654` and rewrites the `Origin`
header to that address, because the daemon only accepts its own origin. Start the
daemon first:

```sh
bleng-desktop serve --http 127.0.0.1:7654
# open http://localhost:5173/#token=<the token printed by the daemon>
```

## Build

```sh
pnpm run build       # tsc --noEmit && vite build → dist/
```

Or from the repository root: `pixi run just desktop::web`, which also records a content
fingerprint of the build's inputs, including `frontends/workbench-ui/{package.json,src/}`,
in `dist/ui-build.json` (`tools/desktop/assets.py`). Two hosts
embed `dist/` at compile time (the daemon and the Tauri workbench) while rebuilding it is a
separate step, so the stamp is what lets
`pixi run just desktop::web-stale` answer — by content, never by timestamps — whether the built
dashboard is still the one these sources produce. The Tauri `beforeBuildCommand` runs the same
build-and-stamp pair, and `tauri::gate` starts with the check.

## Rules

- **No inline scripts or styles.** The daemon serves
  `default-src 'none'; script-src 'self'; style-src 'self'; font-src 'self'`.
  `build.modulePreload.polyfill = false` keeps Vite from inlining a script,
  `astryxStylex` runs with `runtimeInjection: false` so StyleX emits a stylesheet
  instead of a runtime `<style>` tag, and a small Vite hook moves the layer-order
  `@layer` statement Astryx prepends to `index.html` into `src/styles.css` (which
  declares the same order). The build fails if any inline style remains, and the
  daemon's HTTP test refuses a served page that carries one. Never use a
  `style={{...}}` prop and never add a runtime CSS-in-JS library: both would be
  blocked, and `unsafe-inline` is not an option for a page that can drive a radio.
- **`data-testid` is a contract.** The window's scene driver and the Playwright lane
  address the pinned surface by `data-testid` (`phase`, `host-platform`,
  `adapter-state`, `advertisement`, `connection`, `characteristic`,
  `characteristic-write`, `descriptor`, `descriptor-write`, `device`, `log-line`, …).
  Keeping them is what lets `tauri::scenes` prove the UI without a human. Astryx
  forwards `data-*` to the native element, so `TextInput`'s test id lands on the real
  `<input>` the driver types into.
- **No secrets in the bundle.** The token comes from `location.hash` and is offered
  back as the `bleng-token.<token>` WebSocket subprotocol.
- **The protocol is typed once.** `src/protocol.ts` *re-exports* the generated daemon wire schema
  (`crates/bleng-wire/ts/`, imported as `@blengine/bleng-wire`) alongside `@blengine/bleng-core` and adds only behaviour.
  A wire change therefore fails `tsc` here instead of drifting from a hand-written
  copy; the Rust tests are what prove the shape.
- **A request is acceptance.** BLE results arrive as later frames; no component may
  treat a sent request as success.
- **Adapter state is unsolicited.** `adapter` frames arrive at any time; they update
  the Host section and never answer a request.

## Transport seam (browser and Tauri)

```mermaid
flowchart LR
    Src["Dashboard React + Astryx"] -->|"vite build + stamp"| Dist["dist/ + ui-build.json"]
    Dist -->|"embedded by build.rs"| CLI["bleng-desktop serve --http"]
    Dist -->|"frontendDist"| TW["Tauri Workbench"]
    Src --> Seam["src/transport.ts"]
    Seam -->|"Browser (#token)"| WS["WebSocket (/ws)"]
    Seam -->|"__TAURI_INTERNALS__"| IPC["@blengine/tauri-bleng invoke"]
```

`src/transport.ts` is the only place that knows how frames travel:

```ts
interface Transport {
  send(request: ClientRequest): void;
  close(): void;
}
type TransportFactory = (events: TransportEvents) => Transport;
```

`useDaemon({ transport, token })` defaults to the same-origin WebSocket
(`webSocketTransport`). A Tauri host renders **these same components** and passes a
transport backed by `invoke`; no component, reducer or protocol type changes. The
readme rule that follows from this: nothing outside `transport.ts` may touch
`WebSocket`, `location` or `sessionStorage`.
