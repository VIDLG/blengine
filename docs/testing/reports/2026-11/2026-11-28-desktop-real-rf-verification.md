# Desktop on real RF (2026-11-28)

Two passes over the same hardware on the same day, against two different trees. The first is
[below](#results); the second, after wire v5, the fake split and the operation-table refactor, is
[`## Second pass`](#second-pass--after-wire-v5-the-fake-split-and-pendingoperation).

Real-hardware evidence for `PLAN.md` §5.7. Harness: the **Mac's own controller** through the
Swift `AppleBleBackend`, and **nRF52840 DK-A** running the attested multifunction image with a
`persistent` advertising session (`session-a-20261128T052431Z`, fixture pid 92099, service
`fd600000-0000-4000-8000-000000000000`). No signing, no notarization, no `launchctl`; the
terminal holds the Bluetooth grant (measured earlier and unchanged).

Why this run matters: the previous day's slices rewrote the session loop that every carrier
shares (one `run_session` over a request stream), added cancellation and per-connection UI
state. Those are transport and front-end changes, so the radio path needs to be re-proved, and
two features (scan filters, companion association) had only offline evidence.

## Results

| Step | Result |
|---|---|
| `desktop::apple-gate` | Apple-linked `blehub` built and `desktop_apple_link verify` passed: one Apple/BleHub symbol owner, no duplicate `uniffi_*` runtime |
| `desktop::scenes-radio` | `radio-ready` passed (7 steps): `platform=apple`, `powered_on`, both authorizations `authorized`, adapter name `null` (CoreBluetooth reports none); `radio-scan` passed (8 steps, 5.2 s) — real advertisements, `scan finished`, `resources at exit: {}` |
| `desktop::radio-fixture a` | fresh persistent session frozen, fixture `ready`, pid 92099 |
| `desktop::scenes-radio-peer` | `radio-connect` passed (12 steps, 1.0 s), `radio-reconnect` passed (14 steps, 5.7 s — the second connect rides the resumed advertisement), `radio-gatt` passed (15 steps, 6.5 s — 2 services, 5 fixture characteristics, `fff30000` read as `BleHub`); every receipt `resources at exit: {}` |
| `bleng-desktop discover --service fd600000-…` (Apple-backed daemon) | **13 reports, every one `BleHubMultiRfV2DKA [fd600000-…]`**, `scan finished: 13 advertisement(s)` |
| `bleng-desktop discover --service 1815` | `scan finished: 0 advertisement(s)` — the filter is the difference, not the absence of a scan |
| `bleng-desktop companion --service fd600000-…` | exit 1, `backend does not support this operation: companion-device association is an Android platform feature; CoreBluetooth exposes no equivalent` |
| `bleng-desktop devices companion` | exit 1, `CoreBluetooth has no companion-device associations; companion pairing is an Android platform feature` |
| `desktop::radio-fixtures` + `desktop::scene-radio radio-two-links` | **both** DKs live in one dashboard: `radio-two-links` passed (15 steps, 2.4 s), observations `first_link=connection 2`, `second_link=connection 3`, `tabs=2, 3`; GATT discovered on the second link (15 characteristics, the fixture's `fff1`…`fff5`), and after switching to the first link the characteristic count is **0** — per-connection state on real RF, `resources at exit: {}` |

Daemon stderr for the filter run: `scan.start id=c2 session=2 window_ms=Some(6000) filters=1` —
one predicate, forwarded, and nothing about *which* peer or service was filtered on.

## What this proves

- The carrier refactor is transparent: the window, the scenes and the daemon client all still
  drive a real controller, including the persistent-advertising reconnect path.
- **Scan filters reach CoreBluetooth's scan predicate.** An unfiltered scan sees the desk; a
  filtered one sees exactly the peer that advertises the service, and a non-matching service
  sees nothing at all. This is the real-RF counterpart of the offline `scan-filter` scene.
- **Companion association refuses honestly on the platform that has no such model**, with the
  reason, not a fabricated success.
- **Two live links in one dashboard** (new `radio-two-links` scene, both DKs): each link keeps
  its own GATT tree — discovering on B and switching to A shows nothing, which is what the
  per-connection reducer is for.
- A refused one-shot CLI command releases its lease (`client.release`, not `client.grace`).
  Found during this run: `bleng-desktop companion` used to return before closing the session, so every
  refusal left a lease until the 15 s grace expired; it now closes on both paths.

## Not proven here

- **Cancellation on real RF.** A connect to the DK completes in about a second, so there is no
  long wait to cancel; the mechanism is covered by the fake's unanswered peer and the daemon
  tests. A real "cancel a stuck connect" needs a peer that accepts the connection request and
  never answers.
- **The launchd agent.** `bleng-desktop agent install` was not run against the real `~/Library`
  (it is a persistent login-item change), so "launchd starts it at login", "a crash is
  restarted" and "the daemon holds its own TCC grant" remain unmeasured.
- Any mobile or Windows evidence: this is the desktop lane only.

## Second pass — after wire v5, the fake split and `PendingOperation`

Three structural changes landed under the desktop lane after the run above: wire v4/v5, the dev
fake moving out of every production library (`crates/blehub-fake`, `OwnerSource`), and
`bleng::PendingOperation` replacing `bleng-host`'s per-operation enum. None of them touches BLE
semantics — but "none of them should matter" is a claim until it is measured.

Same hardware, both DKs frozen into fresh `persistent` sessions (DK-A
`resource_identity=jlink:1050252028`, contract `8157d96f…`, profile `78896fa8…`). The terminal still
holds the Bluetooth grant, so no prompt appeared.

| Scene | Steps | ms | Receipt |
|---|---|---|---|
| `radio-ready` | 7 | 371 | `platform=apple`, both authorizations `authorized`, `powered_on`, `adapter_name=null` |
| `radio-scan` | 8 | 5 231 | four real advertisements, including DK-B at `-39 dBm` `BleHubMultiRfV2DKB [fd700000-…]` |
| `radio-connect` | 12 | 1 503 | A at `-43 dBm` → `connection 2` |
| `radio-reconnect` | 14 | 6 318 | second link `connection 3` (the `persistent` advertisement resumed) |
| `radio-gatt` | 15 | 6 562 | `gatt: 2 service(s)`, `fff30000` reads `BleHub` (`42 6c 65 48 75 62`) |
| `radio-io` | 16 | 7 575 | wrote `cli` to `fff10000`, read back `63 6c 69` |
| `radio-two-links` | 15 | 3 629 | two links at once (`connection 2`, `connection 3`), tab count 2 |
| `radio-two-peers` | 16 | 6 314 | A then B, `connection 2` and `connection 3` |

Every receipt: `verdict=passed` and `resources={"callbacks": 0}`.

### Peer-decided write faults (second pass)

| Lane | Scene | ms | App side | Peer receipt |
|---|---|---|---|---|
| `desktop::radio-write-reject` | 18 steps | 3 549 | error line names `att 14` | `role=read-write handle=0x0027 winner=REJECT outcome=INJECTED_REJECT before=00 after=00` |
| `desktop::radio-write-commit` | 18 steps | 2 224 | write reported, exact request read back | `winner=COMMIT outcome=COMMITTED before=00 after=78` |

The pair was stopped before the fault lanes (each starts and stops its own fixture); afterwards
`nrf52840_fixture_pair=absent` and no fixture process remained.

What the second pass adds: the window → plugin → `bleng-host` → supervisor → BLeng → Swift backend
→ CoreBluetooth → frame → DOM → receipt path survives all three refactors, including two
simultaneous links, a resumed advertisement, a real ATT refusal and a real commit. Still not
proven, exactly as above: a bundled/signed TCC identity, the launchd agent's own grant, Windows/Linux,
and anything about soak.
