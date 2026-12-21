# 2026-12-20 Managed mobile sessions with Rust DK A

BLEngine working tree `d231547` ran `scene` and `sequence` with `--fixture-backend native` on one Android phone, one iPhone and one nRF52840 DK A. The final [ordered index](2026-12-20-managed-native.json) contains **108 scenes in six released sessions**. Each session installed and launched the App once. All six sessions passed independent offline replay. Each ran the full 18-scene catalog. The six App builds match the [candidate 23 dual-link run](2026-12-20-native-mobile-dual-rust.md).

| Surface | Platform | Opening → closing generation | App steps | Session |
|---|---|---|---:|---|
| Flutter | iOS | 333 → 379 | 1,334 | released |
| Tauri | iOS | 379 → 425 | 1,334 | released |
| React Native | iOS | 425 → 471 | 1,334 | released |
| React Native | Android | 471 → 517 | 1,334 | released |
| Flutter | Android | 517 → 563 | 1,334 | released |
| Tauri | Android | 563 → 609 | 1,334 | released |

## Execution and evidence

The [managed driver](../../../../tools/rf/managed_native.py) selects the existing scene order, applies the mobile session deadline and binds once to the owned App. Every child checks its own run ID, device, original installation, App digest and process identity. The [native scene implementation](../../../../tools/rf/native_mobile.py) shares plans and handoffs with the pinned single-board probes. Android waits for scan capacity before a short window. The [boundary verifier](../../../../tools/rf/native_boundary.py) invokes only the pinned `dk verify` command after the previous transport has exited. The first check precedes opening the phone. Every subsequent scene is authorized by the preceding verified snapshot.

The 8,004 App steps used 192 fixture windows, 162 connections and 78 fixture-initiated link ends. The six batches produced 24 distinct terminal tickets, comprising 18 rejections and six completed held reads. The peripheral reported 42 notifications and six indications. Following a refused disable, the three Android Apps observed the second notification and the three iOS Apps reported `unverified`. The 64-byte value presentation still covers the length and first 16 bytes.

Each session has 19 independently checked UART → SWD → UART receipts. Adjacent batches share five identical boundary digests across the six sessions, giving 109 distinct boundaries. The [batch verifier](../../../../tools/rf/managed_evidence.py) replays child seals, App observations, tickets, all intermediate recovery and reconnect snapshots, the session release and the pinned reference. The matrix requires six complete lanes in physical order, distinct sessions and runs, the same fixture and a continuous snapshot history. The independent `nrfix` readback at generation 609 matched 197,336 bytes. DK B remained idle at generation 80.

## Retained attempts and limits

- The initial single RN Android `io` run passed at generations 80 → 82. Its index SHA-256 is `d28a45af550359092c8d4d0debad4ce9ae7e44e828d4a4a84547534e856c9551`. Earlier complete Android and RN iOS runs are outside the final index.
- The earlier Flutter iOS sequence stopped at `connect-failure` after nine successful children. The phone released. The App receipt was absent. An `EvidenceError` and the stage were recorded. The original cause is unresolved. `failed.json` SHA-256 is `fd4b545561bac268d83680a43d5888a68e115690339d436f44443cce379806f9`. A new independent check confirmed DK A idle at generation 332. The failure path now retains redacted source locations and keeps raw advertising witnesses in a separate private directory.
- The new Flutter iOS `connect-failure` run passed at 332 → 333 with index SHA-256 `b2bfe2ec8f09993ca7c78800ecaf3be1c2597d386a657f7ec5f59860fd7daa25`. The entire matrix was then run afresh. No failed bundle or prefix was reused.
- `zephyr-v2` remains the default. The explicit native path still uses the pinned Python wheel for Profile and reference checks, plus a frozen same-boot reference. The desktop provider and the reference release remain separate. `host_gate_status` remains `pending`. This matrix does not establish a new paired comparison with Zephyr or an ABI freeze.

## Replay

Use the [managed operator guide](../../../../tests/peripherals/README.md#managed-scenes-with-the-rust-cli) for live inputs. The independent worker SHA-256 is `07593ea8ecf56a16366c03c46d8af4f22721bb354d84d6ea2d100523ab790428`. The CLI SHA-256 is `428e7986a05211680e377db5593dcca91243efeace2bf91f9acfdbcefc8c67d5`. The native build and frozen host pins remain the candidate 23 A values in the dual-link report. Raw phone and board identifiers stay private.

```sh
pixi run --locked --no-install python -B -m tools.rf.verify_native_mobile .work/managed-native-23 \
  --index docs/testing/reports/2026-12/2026-12-20-managed-native.json \
  --pin c38541ba30e05274c8685939c993e22ef7b30e1201220a6adf7401220196afee \
  --source .work/dk-native-dual-22/host-a-26 --binary .work/dk-native-dual-22/nrfix \
  --image .work/dk-native-dual-22/build-a-23 \
  --binding .work/dk-native-dual-22/ref-a 96f7c4c422439f243593df0c8bd383cf4326e4adba2e4f76d01a19f5d8b3a2cf
```
