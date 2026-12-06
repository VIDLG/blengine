# Desktop: the dashboard keeps one view per connection (2026-11-27)

Candidate evidence for `PLAN.md` §5.7. Offline only (fake backend, real browser); no radio, no
signing, no TCC. Front-end only: no protocol, host or daemon change.

## The gap

The daemon has always allowed several connections per lease (BLeng is multi-device), and the
CLI never cared. The dashboard did: `DaemonState` held a single `connection`, one `services`
tree, one `subscriptions` map and one `values` map, and the Connect button was disabled as
soon as any connection existed. A second link — from another client window, from the CLI, or
from a Tauri host — would have had its topology and readings written over the first one's.

## What changed

- `examples/desktop/ui/src/useDaemon.ts`: `ConnectionView { connection, gattSession, services,
  subscriptions, values }`, and the state holds `connections: Record<string, ConnectionView>`
  plus `activeConnection` (which view the section shows). Two helpers carry the rules:
  `withView` (a frame for a connection the page never saw added still gets its own view —
  dropping it would be a silent loss) and `withoutView` (dropping a link moves the view choice
  to one that still exists).
- Every per-connection frame now updates **its own** view: `gatt`, `read`, `notification`,
  `descriptor_read`, `rssi`, `mtu`, `bond_state`, `gatt_cache_refreshed` (which still drops the
  stale topology but keeps the link facts), `subscribed`, `unsubscribed`. `hello` rebuilds the
  set from the daemon's `connections[]` and hangs each reattached subscription on its own
  connection.
- `Daemon.select(connection)`: choosing a tab is local view state, not a daemon request.
- `App.tsx`: the Connection section shows one view at a time with a tab per connection when
  there is more than one; `ServiceView` / `CharacteristicView` / `DescriptorView` take the
  active `ConnectionView` instead of the whole state. Connect is no longer disabled by an
  existing link — the daemon decides.

## The engine rule this surfaced

A second connect to the **same** peripheral is refused by BLeng
(`BLeng operation is busy: Peripheral`). That is correct BLE behaviour (one link per peer), and
the dashboard now reports it as the typed error it is while keeping the existing connection —
which is what a browser test asserts. Two links require two distinct peers, so the fake
(one advertised peripheral) cannot exercise the two-tab path; `radio-two-peers` is the
device-gated scene for that.

## Evidence

- Dashboard unit tests (21, +1 new): two connections keep separate views and readings, the
  newest becomes active, and ending one leaves the other's topology intact and moves the
  selection to it.
- Playwright (6, +1 new): a second connect to the same peer shows
  `error [connect]: BLeng operation is busy: Peripheral`, the first connection and the phase
  stay as they were, and no tab strip appears (one connection).
- `desktop::scenes`: all 10 window scenes still pass (`data-testid="connection"` still renders
  the active connection's line, `resources at exit: {}` each) — this is the regression gate for
  the reducer rewrite.
- `tsc --noEmit` and `vite build` pass; Rust untouched (`desktop::test` still 69).

## Not proven

- **Two live links in one dashboard.** Needs two advertised peers: the fake advertises one, and
  `radio-two-peers` currently disconnects A before connecting B. Extending that scene (or
  adding `radio-two-links`) is a device-gated follow-up, not something this change can prove.
  → **Now proven on real RF (2026-11-28)**: the new `radio-two-links` scene connects both DKs,
  shows two tabs and keeps their GATT trees apart
  (`docs/testing/reports/2026-11-28-desktop-real-rf-verification.md`).
- Reattach of a *multi*-connection lease: the reducer rebuilds each view from the frame's
  `connections[]`. → **Daemon-level proof added 2026-11-28**:
  `a_reattached_lease_reports_every_connection_it_still_owns` holds two links (the second fake
  peer is advertised only when a scan asks for its service) and asserts `hello` restores both
  in order. Not exercised in a window scene.
- Per-connection subscription routing on a real device (the `unsubscribed` frame names the
  subscription, not the connection, so the reducer searches all views).
