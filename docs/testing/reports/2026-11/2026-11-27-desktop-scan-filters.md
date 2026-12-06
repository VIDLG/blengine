# Desktop: scan filters reach the radio instead of being post-filtered (2026-11-27)

Candidate evidence for `PLAN.md` §5.7. Offline only (protocol, fake backend, real Chrome,
real Tauri window); no radio, no signing, no TCC. It changes no BLE behaviour in `crates/`
and adds no canonical state anywhere.

## The gap

The public BLE contract already takes a full `ScanOptions` (`service_uuids`, `name_prefix`,
`exact_name`, `company_id`, `min_rssi`, `manufacturer_data`, `allow_duplicates`), and
`ScanOptions::matches` is BleHub's fixed scan predicate — the thing a backend uses so an
excluded peer is never even delivered.

The desktop daemon could not express any of it. `ClientRequest::ScanStart` carried only
`millis`, and `Daemon::scan_start` called `host.begin_scan(ScanOptions::default())`. So:

- the browser dashboard received **every** advertisement and had no way to narrow the radio;
- `blehub` as a daemon client had no filtered scan at all (`gatt --name` scans everything and
  matches a name substring client-side);
- an editor plugin had the same hole.

Filtering after delivery is not the same fact as filtering at the radio: a client cannot tell
"nothing else is nearby" from "I dropped what I did not want", and on a busy desk the second
reads as a broken scan.

## What changed

- `crates/bleng-ipc`: `ClientRequest::ScanStart` gains
  `#[serde(default)] filters: ScanFilters`; `ScanFilters` / `ManufacturerDataFilterDto` are the
  wire shape, and `ScanFilters::scan_options()` is the one mapping to `blehub::ScanOptions`.
  A `ClientRequest::scan(millis)` helper is the unfiltered request existing callers want.
- `examples/desktop/cli`: the dispatch arm converts the filters (an unusable one becomes a
  `request` error frame before any scan starts) and hands the options to `scan_start`, which
  forward to `DesktopHost::begin_scan(options)` — the path that already existed.
- `crates/bleng-host/src/dev_fake.rs`: the fake now applies `command.options.matches(...)`
  before pushing an `AdvertisementObserved`. It used to accept the options and ignore them,
  which would have made every filter test pass for the wrong reason.
- `examples/desktop/cli/src/main.rs`: new `bleng-desktop discover` — a **pure daemon client** (it
  assembles no host) with `--service`, `--name-prefix`, `--exact-name`, `--min-rssi`,
  `--duplicates`, `--timeout`, `--json`. It validates the filters locally first, so an
  unusable value is a usage error (exit 2) rather than a round trip.
- `examples/desktop/ui`: the Scan section gains service / name-prefix / minimum-RSSI inputs and a
  duplicates checkbox. `buildScanFilters` owns the rule "an empty field adds no predicate; a
  filled-in field that cannot be parsed stops the scan and says why" — a bad RSSI is not
  silently dropped into an unfiltered scan.
- `serve --verbose` (`scan.start`) now records `filters=<count>`: the number of predicates
  only, never the caller's UUIDs, names or manufacturer data.

## Semantics

1. **Additive, still protocol v2.** Omitted `filters` (or `{}`) is byte-for-byte the request
   older clients sent; `PROTOCOL_VERSION` stays `2`.
2. **A predicate, not a sieve.** The filters become `ScanOptions` and go to the backend's scan,
   so an excluded peer never produces an `event` frame. `allow_duplicates` is a reporting hint
   and does not change matching — same as in the contract.
3. **Fail closed.** An invalid UUID or non-canonical base64 is a `request` error; a mask whose
   length disagrees with `data` is refused by the scan contract at dispatch (the mapping does
   not duplicate that rule). Either way the caller never silently gets an unfiltered scan.
4. **One mapping.** Only `ScanFilters::scan_options()` builds `ScanOptions`; the daemon, the
   CLI and the tests all go through it.

## Evidence

- `bleng-ipc` → 8 tests. New: `scan_filters_default_to_the_unfiltered_scan`
  (legacy `{"millis":5000}` and `"filters":{}` both decode to `ScanFilters::default()`, and the
  default maps to `ScanOptions::default()`), `scan_filters_round_trip_and_become_a_platform_predicate`
  (full round trip, `"1815"` canonicalises to the base UUID, base64 data + mask survive),
  `an_unusable_scan_filter_is_an_error_not_an_unfiltered_scan`.
- `bleng-session` → `scan_filters_reach_the_platform_predicate`: a scan filtered on a
  service the fake peer does not advertise reports `scan_started` and then **only**
  `scan_done` (no `event`); the same peer does appear when the filter asks for its service;
  and `"not-a-uuid"` yields an `Error { category: "request" }` carrying
  `not a valid Bluetooth UUID`.
- Process-boundary CLI (`tests/cli_client.rs`, 7 tests total): `discover --service fff0` →
  `FakePeripheral` + `scan finished: 1 advertisement(s)`; `--service 1815` → no peer +
  `scan finished: 0 advertisement(s)`; `--name-prefix Fake --json` emits
  `"peripheral":"…"` / `"name":"FakePeripheral"`; `--service not-a-uuid` exits `2` with the
  message and never scans.
- `desktop::web-gate`: `tsc` + 18 vitest tests (three new for `buildScanFilters`, including the
  refused `"-7x"`) + `vite build`.
- `desktop::web-e2e`: 5 Playwright tests against a real `bleng-desktop serve` in real Chrome. The new
  one scans unfiltered (1 row), fills `scan-service` with `1815` and gets **0** rows after
  `scan finished`, then fills `fff0` and gets the peer back — the filter is the difference, not
  the absence of a scan.
- `desktop::scenes`: all **10** fake scenes pass in the real Tauri window, including the new
  `scan-filter` (12 steps, 5.3 s, `verdict=passed`, `resources at exit: {}`). That scene types
  `1815`, taps Scan, waits for `scan finished`, requires **0** `advertisement` nodes, then types
  `fff0` and requires the peer again — with the unfiltered default (`scan` scene) still green.
- `desktop::lint` is clean except the pre-existing `bleng-supervisor`
  `expect_operator_disconnect` dead-code warning.

Gate note: `desktop::test` now names `-p bleng-ipc` explicitly. Resolving the
crate only as a dependency compiled it but ran none of its tests, so the wire contract's
round-trips were outside the gate.

## Not proven

- Any real-RF filtering. The Mac controller path is unchanged in code
  (`DesktopHost::begin_scan` already took `ScanOptions`), and the Swift backend builds
  `CBScanOptions`-style predicates itself, but this slice did not re-run
  `desktop::scenes-radio` or a DK peer scan with a filter. A real `discover --service` against
  the nRF52840 fixture is the next device step.
- `manufacturer_data` matching on a real peer: the fake advertises none, so only the mapping
  and the `ScanOptions` validation are covered.
- Android tuning (`ScanOptions.android`) is deliberately not exposed: it is Android-only and
  Apple rejects it, and the desktop lane has no Android backend yet.
