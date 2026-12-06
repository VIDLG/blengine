# Desktop: the contract's companion association has a desktop entry point (2026-11-27)

Candidate evidence for `PLAN.md` §5.7. Offline only (fake backend); no radio, no signing, no
TCC. No change under `crates/`.

## Why

`BleHub` and BLeng have had `associate_companion_device` all along, and the daemon already
exposed the read side (`query_devices{kind: companion}`). The desktop lane had no way to ask
for an association, so the command surface was one operation short of the contract — and a
platform that *can* express it (a future Windows/Android desktop backend) had nothing to
attach to.

macOS and the dev fake have no companion-device manager, so the honest outcome on this lane
today is a typed refusal. That is the same rule `query_devices(companion)` already follows:
the platform cannot express it, so the answer is `NotSupported`, never an empty success.

## What changed

- `crates/bleng-host`: `associate_companion(service_uuids, display_name, timeout)`, tracked in
  the operation slot like every other operation (so `cancel` reaches it). `device_profile` is
  `None` and `notify_on_device_nearby` is fixed `false`: the latter grants the app a wake-up
  privilege, which a host must opt into itself rather than have a library do on its behalf.
- `crates/bleng-ipc`: `associate_companion{service_uuids?, display_name?}` and the
  receipt frame `companion_associated`. Additive, so `PROTOCOL_VERSION` stays 2. It is a
  receipt, not a device and not a link.
- `examples/desktop/cli`: the dispatch canonicalizes every service UUID first (an unusable one
  is a `request` error before the backend is asked) and forwards to the host.
- CLI: `bleng-desktop companion --service <uuid> [--display-name <label>]` as a daemon client,
  validating locally first.
- Dashboard: the Inventory section gains a **Companion** inventory button and an
  **Associate companion** control (service UUID + button), so the refusal is visible in the
  log instead of being unreachable.

## Evidence

- Protocol (1 new test): full round trip of the request with and without its optional fields,
  and the receipt frame.
- Daemon (1 new test): the fake refuses with `error[host]` naming the unimplemented operation;
  an invalid UUID is `error[request]` and never reaches the backend; the session stays usable.
- CLI process boundary (1 new test): `companion --service …` exits 1 with the typed refusal;
  `--service not-a-uuid` exits 2 and never scans or connects.
- Dashboard: `tsc`, 20 unit tests and `vite build` pass with the new controls.
- All **10** window scenes still pass (`resources at exit: {}` each) — the new Inventory
  controls sit beside the existing `Connected` / `Bonded` taps.

## Not proven

- A **successful** association on any platform: macOS has no companion model and the dev fake
  mirrors that. The success path needs an Android or Windows backend, and a real chooser.
- The dashboard click: no scene taps **Associate companion** (its outcome on this lane is a
  refusal, so a scene would only assert the error line; the log path is unit-tested and the
  daemon path is integration-tested).
- `device_profile` (for example `android.app.role.COMPANION_DEVICE_WATCH`) and
  `notify_on_device_nearby` are deliberately not exposed.
