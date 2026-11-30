# Desktop lane: Tailwind + shadcn/ui, structure review, code audit (2026-11-27)

Extends [`2026-11-27-desktop-cli-ui-tests.md`](2026-11-27-desktop-cli-ui-tests.md).
Candidate evidence for `PLAN.md` §5.7. Fake backend only: **no RF evidence**, no mobile
ABI change.

> **Superseded 2026-11-27, styling only.** §2 (and the styling half of §4) describes
> Tailwind CSS 4 + shadcn/ui, which were replaced the same day by Astryx + StyleX per
> the user's decision to stop owning widgets; see
> [`2026-11-27-desktop-astryx-migration.md`](2026-11-27-desktop-astryx-migration.md).
> The structural conclusions (§1, §3, the rest of §4, §5, §6) still stand.

## 1. Structure review: is `examples/desktop/{host,server,ui}` right?

Yes, with one decision made explicit. The desktop lane is **one product, three
projects with different owners**, not one crate:

| Project | Owner | Why it is separate |
|---|---|---|
| `host` | the BLE side | a library; knows nothing about sockets, clients or UI |
| `server` | transport + multi-client policy | daemon lib + the `blehub` binary (CLI stays here because it shares the protocol and the daemon) |
| `ui` | presentation | a JS project; only its build output belongs to the Rust binary |

Target tree once Tauri lands:

```text
examples/desktop/{host,server,ui}          # unchanged
integrations/tauri-plugin-bleng        # framework adapter, depends on host (+ crates)
examples/desktop/README.md                 # where new code goes
```

`cli` does **not** get its own folder: the approved decision is one binary that is both
the one-shot CLI and the daemon, so splitting it would duplicate the protocol client.

### Where `host` lives (decided, with promotion criteria)

It stays in `crates/bleng-host`, not `crates/`, not `integrations/`:

- it is a **composition root** (backend selection, supervisor assembly, Apple link, dev
  fake), and `crates/` is the contract tier where everything is reviewed and
  snapshotted — freezing a moving root for one consumer is a net loss;
- it is not an **integration**: a library that several framework adapters use is not
  itself an adapter, and `integrations/ → integrations/` is a dependency direction this
  repo should not have.

Promotion (to `crates/bleng-desktop` for the generic half) when **two of**: a second
real Rust consumer exists, the generic half stopped moving, or something outside this
repo needs it. Recorded in `PLAN.md` §5.7 and `examples/desktop/README.md`.

## 2. Styling and components: Tailwind CSS 4 + shadcn/ui

`@tailwindcss/vite` + `@import "tailwindcss"` with the standard shadcn theme tokens
(`:root` / `prefers-color-scheme: dark`, mapped through `@theme inline`). The UI
primitives are **shadcn/ui** components vendored into `src/components/ui` (Button,
Input, Badge, Card) with `clsx` + `tailwind-merge` (`cn()`) and
`class-variance-authority` for variants. `components.json` + the `@/` alias make
`npx shadcn@latest add <component>` work for anything needed later.

Why a component layer here: the page is a dev tool with a fixed, small vocabulary, so
vendored source beats a runtime design system — and vendored Tailwind classes are the
only styling model that keeps `style-src 'self'` intact.

```text
dist/index.html                 0.40 kB
dist/assets/index-*.css        16.92 kB   (theme tokens + the used utilities)
dist/assets/index-*.js        271.80 kB   (gzip 84 kB)
```

### Astryx: evaluated, not adopted

`@astryxdesign/core` is real — Meta's design system (`github.com/meta/astryx`),
`0.7.17`, React ≥19 peer, **StyleX**-based, MIT, ~33 MB unpacked / 5 278 files. It is
not a runtime-CSP problem in principle (StyleX compiles to atomic CSS), but adopting it
would mean:

- replacing Tailwind with a second styling system and its own theme/spacing model;
- adding a StyleX babel plugin + CSS extraction to the build, for five widgets;
- pinning a 0.x design system that changes quickly, with its own i18n payload.

The honest trade for this surface is shadcn/ui: components you own, Tailwind already
present, nothing injected at runtime, and no new styling model. If a product UI later
needs a full design system, that decision belongs to that app, not to the daemon's
dashboard.

## 3. Transport seam (browser now, Tauri later)

`src/transport.ts` is the only module that touches `WebSocket`, `location` or
`sessionStorage`. `useDaemon({ transport, token })` takes a `TransportFactory`;
the browser default is `webSocketTransport`, and a Tauri host renders the same
components with an `invoke`-backed transport. This is what makes “the Tauri app reuses
the UI” a one-file change instead of a rewrite.

Tauri placement (recorded in `PLAN.md` §5.7 and `examples/desktop/README.md`):
`integrations/tauri-plugin-bleng` is the **adapter**; a runnable Tauri host is an
**app** and belongs in `examples/desktop/tauri`.

## 4. Audit of the new `apps/` code — what was found and fixed

| Finding | Severity | Fix |
|---|---|---|
| **Reattach did not restore the lease snapshot** — the plan requires adapter + active scan + *this client's* connections/subscriptions; `hello` carried only adapter + scan, so a browser that lost its socket silently lost its link | real, plan requirement | `hello` now carries `connections` and `subscriptions` (with connection/session/characteristic/subscription); `SubscriptionRecord` stores the characteristic id. The UI restores the connection and the subscription map, and says the topology must be re-discovered (it is a machine fact, not a guess) |
| `gatt_cache_refreshed` left stale characteristic/descriptor values on screen while the engine had dropped the topology | real (misleading UI) | the reducer clears `c*`/`d*` values, keeps link facts (RSSI/MTU/bond) |
| "rejected — check the token" also appeared when the daemon was simply **not running** (browsers do not expose the handshake status) | real (misleading) | the label is now "cannot connect — check the daemon and token" |
| 30 identical `ConnectionId { value: id }`-style constructions in the host | duplication | one-line `connection/session/characteristic/descriptor/subscription/peripheral` helpers |
| `http_tests` had two raw TCP GET blocks | duplication | one `http_get(endpoint, path, host)` helper |
| Inline `style` attribute in the embedded placeholder page (would be blocked by CSP) | cosmetic/fail-safe | placeholder is now unstyled markup, no CSP violation |

Also confirmed by re-reading: the asset route only matches exact embedded keys (no path
traversal), `Host` is checked on every asset route, `/ws` keeps Host+Origin+token, and
`build.rs` embeds at build time only (no Node at runtime).

## 5. Tests

| Suite | Result |
|---|---|
| `cargo test -p bleng-session` | **29 passed** (`serve` 12, `http` 11, `protocol` 4, `client` 2) |
| `cargo test -p bleng-session --test cli_status` | 3 passed (spawns the binary) |
| `cargo test -p bleng-host` | 1 passed |
| `cd examples/desktop/ui && npm test` | **10 passed** (adds: reattach restores connection+subscription; cache refresh clears stale values but keeps link facts) |
| `cargo clippy … --no-deps -- -D warnings` | clean |

New Rust test `a_reattached_lease_reports_its_connection_and_subscription`: connect →
discover → subscribe → drop the socket → reattach inside grace → `hello` reports the
connection and the subscription with its characteristic → the same client disconnects
its own link. It also tolerates a value the subscription produced while the socket was
gone (that value is legitimately queued ahead of the acknowledgement).

## 6. Binary smoke (fake backend, no radio)

```text
$ bleng-desktop serve --backend fake --no-socket --http 127.0.0.1:17691
$ curl -s http://127.0.0.1:17691/
  <script type="module" crossorigin src="/assets/index-*.js"></script>
  <link rel="stylesheet" crossorigin href="/assets/index-*.css">
  (0 matches for `style=` or inline `<script>`; the names are content-hashed)
$ /assets/index-*.js  → 200 text/javascript
$ /assets/index-*.css → 200 text/css (16.92 kB: theme tokens + the utilities in use)
```

## Not proven here

- A browser actually rendering the page (no DOM/browser automation; reducer tests only).
- Visual/accessibility review of the Tailwind layout.
- The Apple link, TCC and any RF run remain human/device gates.
