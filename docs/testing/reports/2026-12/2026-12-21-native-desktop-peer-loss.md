# 2026-12-21 Native desktop peer-loss with Rust DK A/B

This report records fresh physical evidence for the Rust desktop peer-loss candidate. It is a
scoped RF result, not a Zephyr-retirement or release/ABI-freeze gate by itself.

## Scope and topology

- Central: Apple CoreBluetooth Rust `bleng-desktop-window`.
- Managed peripherals: DK-A and DK-B, both running the new Rust/Embassy DK artifact.
- PCA10059: not opened, flashed, reset, or used as a managed fixture; the official Sniffer remains
  passive-only auxiliary equipment.
- Zephyr/`DirectFixture`: not involved.
- Native recipe: `tauri::apple-native-peer-loss --soak-seconds 5`.

## Pinned inputs

| Input | SHA-256 |
|---|---|
| Rust host CLI | `c080ceaca43e5aede4dea744d809c0ec31937ab675df80fbd170c78182cea683` |
| DK-A manifest | `26eca49e8324af141ba9d9479a42642913951afd1c6e4c7a00d7abec81ac96a9` |
| DK-B manifest | `96e6cee902693f11662c4047f3d33fdd92080fd399330f33eabcc1775538c34c` |
| DK-A image | `705b43c2d9fa439dc6cbf405a26be173cbc855c002f215bab5e813ccd1000d15` |
| DK-B image | `c64e4b9c85a30a2a4e923434f54a2eeef4327211e62cbcff9dcfb8ab6946f07b` |
| Apple workbench window | `1850616903a58fd73a049c487c93b89fd13a9610e866ef7b6c832e642f60a7bf` |
| `receipt.json` | `b2cd9471b29165201bfda012d50ddb8667d0edd55e129942668d6615a7a15f5e` |
| `native-peer-loss.json` | `d6aa4093f2061f7f7feb9dc5ff245efd1f2542c81cfbf16cdd939d4ccafd920c` |

The preserved run directory is:

```text
.work/desktop-radio/native-peer-loss-adfba9eb-1299-451f-92c5-b508af92a392/
```

## Observed result

The final run passed. The receipt proves:

- both Rust owners connected;
- the owner on DK-A published the frozen `ef` value;
- DK-A received the exact bound `GAP_DISCONNECT` request;
- CoreBluetooth observed `link ended (unrequested): 2`;
- DK-A restarted persistent advertising;
- DK-B survived as `connection 3` and read back `READ_1`;
- the requested five-second dwell completed;
- final Dashboard resources were `callbacks=0`, `connections=0`, `pending_io=0`,
  `peripherals=0`;
- both final owner inspections reported `idle=true` and `observation_enabled=false`.

The post-run native inspections independently confirmed both boards still matched their pinned
Rust manifests and were idle. The final close snapshots were:

```text
DK-A: f2136553b8df4009fa6bf02c18ddbf11a026f80dae51e047f6239286e4d5f8b7
DK-B: d9f739f1f471404df56fd77dba210b414410c955bc67993154588210f925f3a3
```

## Fixes exercised by this evidence

- The DK UART adapter now accepts only an exact standard BTP `GAP_DISCONNECT` request for the
  currently bound peer, acknowledges it, and asks TrouBLE to disconnect; unrelated commands remain
  on the private control service.
- The Rust host waits through the `Starting/Closing` `restarts=0 -> 1` transition before requiring
  `Advertising + restarts=1`.
- The SWD worker recognizes the reviewed same-slot A/B RustBuild preserve-policy transitions.
- The desktop runner uses the declared local coordination markers and lets an already normally
  exited owner contribute its final idle receipt before cleanup.

Earlier failed attempts remain in `.work` as diagnostics and are not counted as passed evidence.

## Remaining boundary

This closes the fresh physical native peer-loss evidence gap for this Rust DK A/B candidate. It
does not by itself close long soak, mobile/desktop portability, formal Python/PyO3 release cutover,
Windows/Linux validation, or the final Zephyr retirement review. PCA10059 remains an optional passive
sniffer and is outside the managed-fixture retirement gate.
