# `bleng-protocol` — the one typed client protocol

`bleng-protocol` is the single place where the *desktop client protocol* is defined: one request enum,
one frame enum, one JSON shape, and the TypeScript that mirrors it. It is **not** the BLE ABI — that
is `blehub` — and it is not a transport: the same types travel over a socket, stdio, a WebSocket, and
(in the Tauri adapter) through no carrier at all.

## What is in here

| Item | Meaning |
|---|---|
| `PROTOCOL_VERSION`, `MAX_FRAME_BYTES` | wire revision (5) and the size guard (64 KiB); the daemon compares the version **exactly** at `hello`, so any shape change bumps it |
| `ClientRequest` | everything a front end may ask for (`hello`, `status`, `cancel`, `scan_start`, `scan_stop`, `connect`, `disconnect`, `discover_gatt`, read/write characteristic and descriptor, `read_rssi`, `query_mtu`, `request_mtu`, `set_connection_priority`, `refresh_gatt_cache`, `create_bond`, `remove_bond`, `query_devices`, `associate_companion`, `set_adapter_enabled`, `subscribe`, `unsubscribe`, `quit`) |
| `ServerFrame` | everything a daemon answers with, one variant per answer kind |
| `to_json`, `parse_request` | the one-JSON-object-per-message text form the WebSocket carrier uses; `parse_request` returns `serde_json`'s own error, because length-prefix framing belongs to `bleng-server` (`frame::JsonCodec`, `frame::FrameError`) |
| `ScanFilters`, `ScanFilters::scan_options` | the advertisement predicates, converted into the BLE contract's `ScanOptions`; an unusable filter is an error, never an unfiltered scan |
| `AdapterDto` | one adapter snapshot (power, both authorisations, name). The `adapter` frame carries it as a nested `adapter` field and `hello` carries the same field, so a host's `initialize` result, the frame and the handshake are one struct — one shape per fact, not two |
| `project_gatt` | `GattDatabase` → `Vec<GattServiceDto>` (ids as decimal strings) |
| `base64_encode` / `base64_decode` | bytes on the wire (canonical base64, padding required) |
| the wire vocabulary (`PlatformDto`, `AdapterStateDto`, `AuthorizationStateDto`, `BondStateDto`, `NotificationModeStateDto`, `ConnectionPriorityDto`, `DeviceQueryKindDto`, `WriteTypeDto`, `NotificationModeDto`, `ScanState`, `OperationKindDto`, `ErrorCategoryDto`) | every closed set on the wire, as an enum. `From` maps the contract's value in, `Display` is the one spelling, and a test pins `Display` to what serde emits |
| `ts/` | generated TypeScript — **one** `index.ts` for the whole schema |

Wire rules, in one sentence: **ids are decimal strings, bytes are base64, absent is `null`, a
frame's `type` is its snake_case variant name, and every closed set is an enum whose `Display` and
serde agree.**

Every closed set is an enum, including the three the engine host owns:
`OperationKindDto` (what a `cancel` names), `ConnectionEndByDto` (how a link ended) and
`NotificationEndReasonDto` (why a subscription stopped).
Their *source* types live in `bleng-host` or `bleng-supervisor`, which this
crate must not depend on — that would put
`tokio` and the `ts-rs` proc macro under every supervisor build, including a phone's — so the
conversions live one layer up: `connection_end_by` and `notification_end_reason` in `bleng-host`
(one exhaustive match beside the re-exports of those types), and `OperationKindDto` stated by the
host method that submits the operation and recorded with the handle
(`bleng_host::OperationSlot::record`) instead of derived from a match over operation types. That is
the same projection every contract enum gets (`AdapterState` → `AdapterStateDto`);
only the mapping's home differs, because the source type is one layer higher.

An error frame separates the two vocabularies instead of mixing them into one string: `category` is
this crate's closed `ErrorCategoryDto` — *which boundary* answered — and `code` is that boundary's
own finer code when it has one (`scan_active`, `invalid_filter`, …), deliberately open, because an
adapter projects its typed command failures there and those codes are not the daemon's vocabulary.
The daemon itself never fills `code`; `category` is what a front end switches on (the dashboard treats
`protocol` and `identity` as fatal).

One shape is shared rather than projected twice: `AdapterDto` is the `adapter` frame's payload, the
same field inside `hello`, and what a Tauri host returns from `initialize`. Neither frame flattens it:
a nested field keeps the generated TypeScript naming the struct too, which a host needs.

## Reading order

1. `src/lib.rs` — the module doc, then `ClientRequest` (what a front end can say).
2. `ServerFrame` — what it can hear back. Note `Hello` (a lease's whole state), `Event`
   (advertisement), `Gatt` (topology + session), `Notification`, `Error`.
3. `ScanFilters::scan_options` — the only place a client's filter becomes a backend predicate.
4. `project_gatt` and the vocabulary enums — the projection that keeps DTOs (and their spelling)
   out of `blehub`.
5. `src/lib_tests.rs` — round-trip and guard tests: the wire contract.
6. `ts/index.ts` — the same shapes for TypeScript consumers, as one module.

## Why it exists

`blehub`'s contract types carry UniFFI derives and **no serde**, deliberately: giving them serde
would freeze a second serialization into the ABI. So the desktop wire has its own projection here
(`GattServiceDto`, `DeviceDto`, `SubscriptionDto`, …) plus the label vocabulary. Every carrier
(socket, stdio, WebSocket, in-process pipe) and the Tauri adapter's tests speak these types.

## The generated TypeScript is checked in — and gated

```sh
pixi run cargo test -p bleng-protocol -- --ignored   # regenerate crates/bleng-protocol/ts/index.ts
pixi run cargo test -p bleng-protocol               # fails when the checked-in file is stale
```

The ordinary test run reads the checked-in file, renders the current schema into a temporary
directory, joins the per-type output into one module and compares byte for byte, so a field added in Rust without regenerating `ts/` is a
failure. `u64` is exported with `with_large_int("number")`: a `bigint` would make `JSON.stringify`
throw in the browser. Consumers import the generated files; nobody hand-maintains a second copy —
the dashboard types against them through `@blengine/bleng-protocol`, and the Tauri `guest-js` package imports
the same files by path.

Why `ts/` is committed rather than ignored: two consumers (the dashboard, `guest-js`) import it
without running a generator, and `the_checked_in_schema_is_current` fails when it drifts. A
generated file that fails either test is a build byproduct and is ignored instead — see
`.gitignore` (`.../generated/`, `.../permissions/autogenerated/`, `.../nitrogen/`).

**One limitation worth knowing before you read the generated types.** ts-rs 12 only allows
`#[ts(optional)]` on `Option<T>` fields, so a `#[serde(default)]` field of another type — the
`Vec`s in `query_devices`/`associate_companion`, `scan_start.filters`, `connect.auto_connect` — is
emitted as **required** even though serde accepts its absence. The generated TypeScript is
therefore the *fully populated* request shape: a caller writes the defaults out (`filters: {}`,
`services: []`). The wire has not changed; only the declaration is stricter than serde. Consumers in
this repository do exactly that, so there is no second, hand-written filter type to drift.

The types carry **no `#[ts(export)]`**. That attribute generates a per-type test that exports with
the *default* config (`u64` → `bigint`) into `./bindings` on every `cargo test`, i.e. a second,
contradictory schema. `TS::export_all` in `src/export_tests.rs` is the single writer; `bindings/`
is therefore an artifact of a mistake and is ignored, not tracked.

## The wire's contract test is a fixture, not a self-loop

`fixtures/{request,frame}/*.json` are the shared bytes:

- `tests/fixtures.rs` parses every one of them into `ClientRequest`/`ServerFrame`, re-encodes and
  re-parses, and asserts the invariants (ids are decimal strings, `value`/`data` are canonical
  base64, numbers stay numbers);
- `frontends/dashboard/src/fixtures.test.ts` reads the **same files** and pushes each frame through
  the real dashboard reducer, so the other language's reading is exercised, not assumed.

Round-tripping our own serde types only proves Rust is self-consistent. Adding a fixture without
stating what the other side should see fails the TypeScript suite on purpose.

## What does not belong here

- BLE semantics or state (that is `blehub` / `bleng` / `bleng-supervisor`).
- A carrier, a lease, a client policy (that is `bleng-server`).
- A second, "convenience" protocol for an adapter. The Tauri plugin's typed commands are *not* a
  protocol: they are Rust calls. It reuses these DTOs and labels so a front end reads one
  vocabulary either way.
