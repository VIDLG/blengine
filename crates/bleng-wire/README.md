# `bleng-wire` — the daemon wire protocol

[English](README.md) · [简体中文](README.zh-CN.md)

`bleng-wire` is the single place where the *desktop daemon wire protocol* is defined: one request
enum (`ClientRequest`), one frame enum (`ServerFrame`), one JSON shape, and the TypeScript schema
(`@blengine/bleng-wire`) that mirrors it. `bleng-core` owns the BLE ABI. The Tauri Rust plugin
depends directly on `bleng` and `bleng-core`, bypassing this daemon protocol. Its JavaScript
guest bundles its generated types without a dependency on `@blengine/bleng-core`.

```mermaid
flowchart LR
    Core["bleng-core (wire)"] -->|"zero-copy re-export"| Wire["crates/bleng-wire"]
    Wire -->|"ClientRequest / ServerFrame"| Daemon["bleng-server Carriers"]
    Wire -->|"ts-rs byte-gated"| TS["@blengine/bleng-wire"]
    Fixtures["fixtures/*.json"] -->|"round-trip"| Wire
    Fixtures -->|"reducer test"| Dash["frontends/dashboard"]
    TS --> Dash
```

## What is in here

| Item | Meaning |
|---|---|
| `PROTOCOL_VERSION`, `MAX_REQUEST_FRAME_BYTES`, `MAX_RESPONSE_FRAME_BYTES` | wire revision (13, backend identity in hello/status), inbound request guard (64 KiB), and outbound response guard (4 MiB); the daemon compares the version **exactly** at `hello`, so any shape change bumps it |
| `ClientRequest` | everything a front end may ask for (`hello`, `status`, `cancel`, `scanStart`, `scanStop`, `scanWatch`, `connect`, `disconnect`, `discoverGatt`, read/write characteristic and descriptor, `readRssi`, `queryMtu`, `requestMtu`, `queryPhy`, `requestPhy`, `setConnectionPriority`, `refreshGattCache`, `createBond`, `removeBond`, `queryDevices`, `adoptPeripheral`, `adoptPlatform`, `subscribe`, `unsubscribe`, `quit`) |
| `ServerFrame` | everything a daemon answers with, one variant per answer kind |
| `to_json`, `parse_request` | the one-JSON-object-per-message text form the WebSocket carrier uses; `parse_request` returns `serde_json`'s own error, because length-prefix framing belongs to `bleng-server` (`frame::JsonCodec`, `frame::FrameError`) |
| `ScanFilters`, `ScanFilters::scan_options` | the advertisement predicates, converted into the BLE contract's `ScanOptions`; an unusable filter is an error, never an unfiltered scan |
| the contract records this wire carries (`AdapterSnapshot`, `DeviceRecord`, `GattService`/`GattCharacteristic`/`GattDescriptor`/`CharacteristicProperties`, `MtuInfo`, `PhyInfo`/`PhyPreference`/`PhyMask`/`BlePhy`/`CodedPhyOption`, `BondState`, `CancelOutcome`, `Platform`, …) | re-exported from `bleng-core`, not copied: the contract type **is** the wire type, and its serde spelling is defined once beside the ABI record |
| `base64_encode` / `base64_decode` | bytes on the wire (canonical base64, padding required; re-exported from `bleng-core`) |
| the runtime vocabulary this wire carries (`OperationKind`, `ConnectionEndReason`, `NotificationEndReason`, `CompanionPresence`) | re-exported from `bleng-core`: the runtime produces the fact and the wire carries the same type, with its spelling written as a serde attribute |
| the wire-only vocabulary (`ScanState`, `ErrorCategory`, `AdoptSource`, `Subscription`) | closed sets that are the client protocol's, not a runtime fact |
| `ts/` | generated TypeScript — **one** `index.ts` for the whole schema |

Upgrade both peers together. Version 13 reports assembly provenance on hello/status and preserves a failed scan terminal as `scanDone.failure`. Version 12 adds connection PHY query and preference negotiation
(`queryPhy`, `requestPhy`, and the `phy` frame). Version 11 adds targeted `requestId` cancellation,
requires `subscription` on notification values and adds the unsolicited `gattInvalidated` frame. Its
`connection` and `session` identify the exact topology to discard. The link can remain connected.
Version 10 could silently ignore the target and cancel a different connect. Never retry a rejected
handshake with an older version.

Wire rules, in one sentence: **ids are decimal strings, bytes are base64, absent is `null`, every
JSON key and every tagged-enum `type` is camelCase, and the label-bearing enums spell a variant the
same way in `Display` and serde.**

The contract types are re-exported under their own names and carry no `From` projection. `bleng-core`
derives serde on them behind its `wire` feature; the ids have one `Serialize`/`Deserialize` impl each
(decimal text), and `BluetoothUuid` serializes as its canonical string. A field added to the contract
reaches the wire because the carrier uses the record itself, so there is no projection function to
forget. No type here is named `*Dto`: the suffix once marked the mirror copies, and the mirrors were
deleted.

Every closed vocabulary has one owner. The four facts a runtime also produces live in
`bleng-core` and are re-exported here, so there is no second enum and no `From` in `bleng`:

- `OperationKind` (what a `cancel` names) — stated by `Bleng::begin_*` on every `Operation<T>`;
- `ConnectionEndReason` and `NotificationEndReason` — the engine's lane facts, spelled for the
  wire by serde (the runtime's `NotificationEndReason::Disabled` is `requested` on the wire);
- `CompanionPresence` — one field-for-field presence transition.

The types declared **here** are the ones no runtime owns: `ErrorCategory`, `AdoptSource`,
`Subscription`, `WireManufacturerData` and `WireServiceData` (`ScanState` and `ScanFilters` live in
`bleng-core` and are re-exported).

An error frame separates three axes instead of mixing them into one string: `category` is this
crate's closed `ErrorCategory` — which boundary answered (`protocol`/`identity` for the wire and
lease, `request` for the daemon's validation, `host` for the engine, `adapter` for a product
adapter); `domain` is the shared
`FailureDomain` (`submission`, `operation`, `delivery`, …) when a host produced the failure, and
`null` for a carrier refusal that never reached one; `code` is the producer's finer word
(`bleng.timeout`, `delivery.pull_busy`, `central.busy`, `scan_active`, …),
deliberately open because each producer projects its own vocabulary. For a host refusal the daemon
fills `domain`/`code`/`platform` from the shared `OperationFailure` and sets `category: host`; its
own wire/lease/validation refusals set `protocol`/`identity`/`request` with `domain: null`. A
front end switches on `category` for fatality (the dashboard treats `protocol` and `identity` as
fatal) and on `domain` for retry semantics.

One snapshot is shared rather than projected twice: `AdapterSnapshot` is the `adapter` frame's
payload, the same field inside `hello`, and what a Tauri host returns from `initialize`. Neither
frame flattens it: a nested field keeps the generated TypeScript naming the struct too, which a host
needs.

## Reading order

1. `src/lib.rs` — the module doc, then `ClientRequest` (what a front end can say).
2. `ServerFrame` — what it can hear back. Note `Hello` (a lease's whole state), `Event`
   (advertisement), `Gatt` (topology + session), `Notification`, `Error`.
3. `ScanFilters::scan_options` — the only place a client's filter becomes a backend predicate.
4. `src/lib_tests.rs` — round-trip and guard tests: the wire contract.
5. `ts/index.ts` — the same shapes for TypeScript consumers, as one module.

## Why it exists

`bleng-core` is both the BLE ABI and the canonical data model, and its records already have exactly the
right fields. Giving a second crate a *copy* of each record (`AdapterDto`, `DeviceDto`,
`GattServiceDto`, …) plus a `From` impl only created a place to drop a field and a second name for
one fact — and that is where the `Dto` suffix came from. Those copies are deleted, so the suffix is
too. Instead `bleng-core` derives serde behind `wire` and ts-rs behind `ts`; this crate re-exports the
records and owns only what the client conversation adds. A phone build that never names `wire`
carries no serde.

The daemon uses these types over Unix sockets, stdio and WebSocket. Server tests also run the
same protocol over an in-process pipe.

## The generated TypeScript is checked in — and gated

```sh
pixi run cargo test -p bleng-wire -- --ignored   # regenerate crates/bleng-wire/ts/index.ts
pixi run cargo test -p bleng-wire               # fails when the checked-in file is stale
```

The ordinary test run reads the checked-in file, renders the current schema into a temporary
directory, joins the per-type output into one module and compares byte for byte, so a field added in Rust without regenerating `ts/` is a
failure. `ts-rs` is a **dev-dependency** and the `TS` derives are `#[cfg(test)]`: the schema is a
test artifact, so a normal build (including a phone's) never links `ts-rs`. `u64` is exported with `with_large_int("number")`: a `bigint` would make `JSON.stringify`
throw in the browser. The wire schema and dashboard share `@blengine/bleng-core` as internal
TypeScript source. Neither internal TypeScript project ships a separate tarball.

Keeping `ts/` in Git lets the dashboard import `@blengine/bleng-wire` without running a
generator. `the_checked_in_schema_is_current` fails when it drifts. Generated files without a
direct consumer or a drift check are ignored as build byproducts. See `.gitignore`
(`.../generated/`, `.../permissions/autogenerated/`, `.../cpp/generated/`).

**One limitation worth knowing before you read the generated types.** ts-rs 12 only allows
`#[ts(optional)]` on `Option<T>` fields, so a `#[serde(default)]` field of another type — the
`Vec`s in `query_devices`, `scan_start.filters`, `connect.auto_connect` — is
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

- BLE semantics or state (that is `bleng-core` / `bleng`).
- A carrier, a lease, a client policy (that is `bleng-server`).
- Owner assembly, a runtime, tokio or a platform backend (that is `bleng`). The dependency points
  the other way: the server produces wire values with these types; this crate must not know how an
  owner is assembled.
- A second, "convenience" protocol for an adapter. The Tauri plugin's typed commands are *not* a
  protocol: they are Rust calls. It reuses these types and labels so a front end reads one
  vocabulary either way.
