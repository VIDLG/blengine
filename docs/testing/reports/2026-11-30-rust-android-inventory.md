# Rust Android backend — P0.4: inventories, adoption and bonding

Date: 2026-11-30
Scope: `query_devices` (connected / bonded), `adopt_platform`, `create_bond` / `remove_bond` in
`platforms/android-rust` (crate `blehub-android`). Device: OnePlus PHB110 (`3ac5cc09`), peer:
nRF52840 DK A running the multifunction fixture.

## What was added

| Piece | Owns |
|---|---|
| `BleHubSeam.connectedAddresses` / `bondedAddresses` | the two system inventories, read from `BluetoothManager.getConnectedDevices(GATT)` and `BluetoothAdapter.getBondedDevices()` |
| `BleHubSeam.deviceName` / `knowsAddress` | the adapter-level name for a row, and whether the platform already holds an address |
| `BleHubSeam.bondState` / `createBond` / `removeBond` | the platform bond state and the two requests (`removeBond` is reflective — it is a hidden API) |
| `BleHubSeam.watchBonds` / `unwatchBonds` + `nativeBondState` | one `ACTION_BOND_STATE_CHANGED` receiver, registered on the first request and released when nothing is pending or the owner retires |
| `State::pending_bonds` | the accepted requests the platform has not answered yet, keyed by address |
| `Link::address` | bonding is addressed by the peer's framework address, not by a connection id |

Three decisions worth naming:

- **The key is this backend's own id.** An inventory row's `key` is the id `peripheral_id()` already
  allocated for that address, so it equals `peripheral.key()` for the same peer and adoption can
  take it directly; the MAC address stays a `platform_id` hint.
- **Adoption asks the platform, not the formatter.** `getRemoteDevice` only validates an address's
  shape, so it cannot answer "does the platform know this peer". The seam answers from the two
  inventories it can actually read, and an unknown identity is `NotFound`, never a new capability.
- **A bond's terminal is the platform's broadcast.** Already-satisfied states (bonded for a create,
  unbonded for a remove) answer immediately because they are exactly what was asked; everything
  else ends when the platform says `Bonded` (create) or `None` (remove). A create that ends without
  a bond is the peer's refusal. A request cannot outlive its link: the link's end completes it with
  the link's own error and releases the receiver.

Programmatic PIN entry is not implemented: `create_bond` with a `pin` is a typed `NotSupported`
naming it, so the system pairing dialog stays in charge instead of a library answering a prompt.

## What was checked on the device

The shared plans for these commands are **fake-lane** plans — `devices-query` waits for
`host-platform == "test"` and an advertisement named `FakePeripheral` — so they cannot be RF
evidence as written. The same steps were therefore run as a scratch RF plan against the fixture:

```
wait   phase=connected / adapter-state=powered_on
tap    Scan 5s                     -> advertisement BleHubMultiRfV2DK
tap    Connect                     -> connection 2
tap    Connected                   -> "connected inventory: 1 device(s)"
read   device                      -> "BleHubMultiRfV2DKA key=4 connected"
tap    Adopt platform              -> "adopted platform peer 4"      (same id as the row's key)
tap    Bonded                      -> "bonded inventory: 0 device(s)"
tap    Companion                   -> "error [adapter/bleng.dispatch_rejected.not_supported]:
                                        query_devices: this backend does not implement
                                        companion-device associations yet"
tap    Disconnect                  -> connection count 0
verdict: passed
```

`create_bond` / `remove_bond` are implemented and compiled but **not** run on a device: pairing
changes the phone's own state and can raise a system dialog, which is a human-gated step rather than
something an unattended scene should trigger. `mobile-radio-descriptor` and `radio-gatt` were
re-run after this round and still pass.

Host-side checks: `pixi run cargo test -p blehub-android` (12 passed),
`pixi run cargo clippy -p blehub-android --all-targets -- -D warnings`,
`pixi run -e android cargo check -p blehub-android --target aarch64-linux-android`, and the seam
under `javac -Werror -source 17 -target 17` against android-37.

## What this does not establish

- Bonding with a real peer, including the broadcast terminal and the CREATE-that-ends-in-`None`
  failure path.
- `associate_companion_device` and the companion inventory stay `NotSupported`, as does the
  standing `auto_connect` link: `connect` still refuses `auto_connect: true` with a detail naming it.
- Manufacturer-data scan filters and Android scan tuning remain unimplemented.
