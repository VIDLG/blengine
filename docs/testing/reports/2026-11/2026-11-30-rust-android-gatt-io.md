# Rust Android backend — P0.3: descriptors, subscriptions, link facts

Date: 2026-11-30
Scope: the rest of the ordinary GATT surface in `platforms/android-rust` (crate `blehub-android`):
descriptor read/write, subscriptions, RSSI, MTU query/request, connection priority and GATT cache
invalidation. Device: OnePlus PHB110 (`3ac5cc09`), peer: nRF52840 DK A running the multifunction
fixture. Real-RF evidence for exactly the operations listed; nothing about peer-decided faults.

## What was added

| Piece | Owns |
|---|---|
| `Io::{ReadDescriptor, WriteDescriptor, Subscribe, Rssi, Mtu}` | the new operations on the one per-link lane. Each carries the correlation key the framework callback must name: a characteristic instance, a (characteristic instance, descriptor index) pair, or the link itself. |
| `IoKey` | that correlation, so a callback for a stale attribute can never complete the operation that is actually in flight. |
| `Link::subscriptions` / `Link::mtu` | the per-link bookkeeping: which subscription id watches which characteristic instance, and the platform's last ATT MTU. |
| `BleHubSeam` | `readDescriptor`/`writeDescriptor`/`descriptorValue`, `setCharacteristicNotification`, `requestConnectionPriority`, `refreshGatt` (reflective, because `BluetoothGatt.refresh()` is a hidden API), and the `onDescriptorRead`/`onDescriptorWrite`/`onCharacteristicChanged` callbacks. Still policy-free. |

Three decisions worth naming:

- **A subscription is one operation, not two.** The local registration
  (`setCharacteristicNotification`) and the client-characteristic-configuration write are started
  together on the lane, and the *write's* callback is the subscription's terminal — that is the
  exchange the peer acknowledges. A refused write undoes the registration, so the platform does not
  keep queueing values nothing owns.
- **A mode the peer cannot serve is refused at dispatch.** `select_notification_mode` is the same
  rule the Apple backend applies: an indication-only characteristic rejects a notification request
  instead of silently downgrading into the other mode.
- **A descriptor is addressed through its characteristic.** Android has no descriptor instance id,
  so the target is `(characteristic instance, descriptor index)` resolved from the current
  topology — a descriptor id left over from another discovery resolves to nothing.

## What was checked on the device

```
mobile-radio-descriptor   passed   CCCD of fff20000 read as 00 00, 01 00 after Subscribe,
                                  Unsubscribe logged after
mobile-radio-notify       passed   subscribed 17 → notification, then the peer's value in the
                                  surface (twice, on two fresh fixtures)
mobile-radio-indication   passed   subscribed 18 → indication, value received, unsubscribed
link-facts (RF variant)   passed   rssi -47 dBm; mtu 23 (write 20/20) on query;
                                  mtu 251 (write 248/248) after Request MTU 185;
                                  "connection priority requested: high"; "gatt cache refreshed";
                                  disconnect removed the row
mobile-radio-scan         passed   unchanged by this round
radio-gatt                passed   unchanged by this round
```

The shared `link-facts` plan asserts `rssi -50 dBm` and `mtu 517`, which are the in-memory backend's
constants; the same steps were run as a scratch RF variant that asserts what the platform actually
reports (the phone negotiated 251 for a requested 185, which is the peer's own preference). That
plan is deliberately not in `tests/scenes/`: a plan with peer-specific numbers would become a gate
that reads as a pass on the wrong peer.

Host-side checks: `pixi run cargo test -p blehub-android` (11 passed),
`pixi run cargo clippy -p blehub-android --all-targets -- -D warnings`,
`pixi run -e android cargo check -p blehub-android --target aarch64-linux-android`, and the seam
under `javac -Werror -source 17 -target 17` against android-37.

## What this does not establish

- The first `mobile-radio-notify` attempt failed with no notification in the surface. The fixture's
  coordination markers in that directory showed `value-applied` stamped *before*
  `subscription-enabled`, i.e. that fixture instance had already run its write phase; two fresh
  fixtures then passed with a `BleHubSeam` callback trace (`onCharacteristicChanged`, instance 41,
  one byte). The lane was not at fault, and the trace was removed after the diagnosis.
- Peer-decided faults (`mobile-radio-write-reject`, the two `ccc-*-reject` plans) are still
  unavailable: they depend on the inventories and on the CCCD-reject path this backend has not
  implemented.
- The connected/bonded inventories, `adopt_platform`, bonding, companion association, manufacturer
  data scan filters and Android scan tuning are still `NotSupported`, so `devices-query`,
  `devices-kinds`, `adopt`, `adopt-platform`, `auto-connect` and `link-facts`-as-written cannot run
  against this backend.
