# Backend infrastructure extraction: `crates/blehub-backend`

Date: 2026-11-30
Scope: the first extraction round for the code two backends were writing twice. It records what
moved, what deliberately stayed, and the re-verification that the move changed no observable
behaviour. Device: OnePlus PHB110 (`3ac5cc09`) for Android; the macOS workbench window for Apple.

## What moved

| Module | Replaces | Why it is shared |
|---|---|---|
| `timer::{TimerService, TimerHandle}` | `platforms/apple-rust/src/timers.rs`, `platforms/android-rust/src/timers.rs` | the two files were copies. One thread per backend, one deadline per in-flight native operation, expiry on the timer thread |
| `scan::{matches, Facts}` | Apple's `shared::matches_options` + `shared::manufacturer_filter_matches`, Android's `ScanSession::accepts` | the predicates the radio cannot express: name prefix, exact name, company id, manufacturer payload (prefix or masked equality), minimum RSSI |
| `shared::{EventSink, Shared<S>, deliver}` | Apple's `Shared::{act, push}`, Android's `Shared::{act}` + free `deliver` | "mutate under the lock, deliver the events after it", the rule that keeps the caller-owned sink from re-entering a locked backend |
| `identity::IdentityIndex` | Apple's `peripheral_ids` + `next_peripheral_id`, Android's `peripherals`/`addresses`/`next_peripheral` | a two-way, idempotent, never-reusing index keyed by the platform's own peer identity |
| `ids::Monotonic` | Apple's `next_attribute_id`, Android's three `next_service`/`next_characteristic`/`next_descriptor` counters | "an attribute id is never reused, and exhaustion refuses rather than wraps" |
| `notifications::{CLIENT_CONFIGURATION_UUID, is_client_configuration}` | Apple's `mapper::CLIENT_CONFIGURATION_DESCRIPTOR` + `characteristic_is_client_configuration`, Android's `is_client_configuration` | one spelling of the client characteristic configuration descriptor, recognised in both the 16-bit and 128-bit forms |
| `command_completed`, `invalid_state`, `not_supported` | both crates' local copies | one shape for a terminal and for the two refusals |
| `DEFAULT_IO_TIMEOUT` | both crates' `30 s` constants, each commented as mirroring the other | one watchdog budget, so expiry means the same thing on both platforms |

## What was deliberately *not* extracted, and why

`select_notification_mode` looked like a duplicate and is not one. Apple refuses
`RequireIndication` on a characteristic that also advertises notification, because CoreBluetooth
can only reach indication when the characteristic does not support notification; Android may pick
either mode, so it accepts the request. The two answers differ **on purpose**, and the shared crate's
`lib.rs` names this as the standing example of a divergence that must not be "unified".

`retire_io` was left alone as well. Its rule — the active operation gets the real failure, queued
work gets an abort — is shared, but the rest of the function is not: Apple's discovery lives on
`State` and is completed by the caller, Android's lives on the link, and each platform retires its
native handles differently. Extracting it would need a trait with four hooks, and the interesting
line would remain per-platform.

The per-link operation lane, the state structures, and the error-name tables stay for the reasons the
crate's own documentation gives.

## Two rules the extraction made single-implementation

- **The watchdog's shutdown cannot hang.** Both copies stopped the thread by dropping the last
  `Sender`, so a clone left in backend state kept the channel connected and turned `join` into a
  wait for the next deadline — up to an hour with nothing armed. That is the defect that once made
  an Android scene look like it never started. The thread now stops on an explicit sentinel, and
  `crates/blehub-backend/src/timer_tests.rs` pins it: `shutdown` returns in under two seconds with a
  live handle clone, and arming through that clone afterwards is answered rather than panicking.
- **Delivery is decided from the ingress the mutation could see.** The shared `act` snapshots the
  sink inside the lock, so a mutation that ran while the owner was still installed delivers what it
  produced, and one that found the owner retired delivers nothing. The two copies disagreed about
  the read point; the shared one takes the stronger reading.

## What deliberately stays in `platforms/`

State structures, native handles, delegate/callback plumbing, and the error-name tables: a
`CBATTErrorDomain` string and an Android status integer are different facts, not two spellings of
one. The id spaces stay too — Apple keeps one attribute counter while Android keeps one per kind,
and the two disagree about exhaustion (`Option` versus infallible), which is a platform decision
rather than a shared rule. The per-link operation lane stays for the same reason: its operation
type carries native handles and its retirement semantics are driven by the platform's own
callbacks.

## Verification

Nothing about this round is RF evidence for a new capability; the point is that the existing
evidence still holds.

- Host tests: `pixi run cargo test -p blehub-backend` (25 passed: 4 timer, 4 shared, 7 scan, 4
  identity, 3 ids, 3 notifications). Workspace total went from 765 to **794** passing.
- `pixi run cargo clippy -p blehub-backend -p blehub-apple -p blehub-android --all-targets -- -D warnings`.
- `pixi run -e android cargo check -p blehub-android --target aarch64-linux-android` and
  `pixi run -e apple-ci cargo check -p blehub-apple --target aarch64-apple-ios-sim`.
- `pixi run just lint`, `pixi run just docs-check-mermaid`, `pixi run just verify`
  (`dist_packages=5 verified=5`).
- Android device: rebuilt APK with `android-rust-backend`, `radio-gatt` → `scene=passed`
  (`backend=android-rust`): scan, connect, 21 characteristics, `fff30000` read as `42 6c 65 48 75 62`,
  disconnect.
- macOS workbench window: `just tauri::apple-rust-scene-radio radio-gatt` against the nRF52840
  fixture → `scene radio-gatt: passed (15 step(s), 8529 ms)` and `bleng: resources at exit: {}`,
  which is the ownership claim the shared `Shared` and the shared timer exist to keep.
