# 2026-12-20 Two native DKs before and after host exit

Three 12-probe matrices passed on one iPhone and one Android phone. The final v3 run bound every close record to the current run, phone session and both opening snapshots. The BLEngine working tree at `d231547` used the six App binaries from the [mixed dual-link run](2026-12-19-native-mobile-dual.md). The two nRF52840 DKs ran candidate 23 for slots A and B. They shared a source snapshot and toolchain inputs. Each had its own image, Profile, boot, physical lease, UART and Rust CLI process. The Python coordinator used the reviewed SDK to validate inputs and App evidence. It opened neither DK transport during a mobile probe.

## Observed results

| Matrix | Mobile results | App steps | Generations on A and B | Independent SWD readbacks |
|---|---|---:|---|---:|
| [Initial](2026-12-20-native-mobile-dual-rust.json) | 12/12 | 186 | 3 → 27 | 13 per DK |
| [After both exit experiments](2026-12-20-native-mobile-dual-recovered.json) | 12/12 | 186 | 29 → 53 | 13 per DK |
| [v3 with linked close receipts](2026-12-20-native-mobile-dual-bound.json) | 12/12 | 186 | 53 → 77 | 13 per DK |

Each matrix covers `native-pair` and `native-overlap` on RN, Flutter and Tauri for each OS. Pair reads A, disconnects A and reads B on the surviving link. Overlap starts the B read first. After the CLI reports `HELD`, the App must read A before the coordinator releases B's ticket once. B reports `read-completed` with the same ticket digest, target, value and connection generation. The CLI emits one `HELD` observation. The terminal reply confirms the decision. The interval below includes IPC, mobile execution and the COMMIT round trip.

| Host | Initial HELD to terminal, ms | Repeat, ms |
|---|---:|---:|
| RN Android | 1,472 | 1,418 |
| Flutter Android | 1,460 | 1,458 |
| Tauri Android | 1,719 | 1,752 |
| Flutter iOS | 959 | 1,464 |
| Tauri iOS | 1,436 | 1,438 |
| RN iOS | 963 | 951 |

The first two matrices used 48 unique run and phone session IDs, 12 distinct read tickets and 52 different SWD boundary files. The third matrix continued from the previous final boundary on each board. The total was 72 distinct run and phone session IDs, 18 distinct tickets, 558 App steps and 76 different SWD boundary files. All phone sessions released. Each DK recorded 37 disconnects through the final check, including one independent macOS reference per DK before the first matrix. All raw phone and fixture identities stay on the evidence host.

Between matrices, `nrfix` interrupted only its own witnessed advertising owner, first on B and then on A. The other DK completed a normal advertising window while the first lease expired. Each experiment ended with both boards idle and advanced each generation by one. No phone was connected during the two interruptions. The second matrix independently demonstrated subsequent real connections and reads on both DKs. These runs leave connected-host interruption during a dual read, bonding, long soaks and cold power loss open. `host_gate_status` remains `pending`.

## Review findings and the v3 run

A resealed v2 test could substitute another run's A or B closure. A failed B finish also lost the already completed A receipt. In v3 each side publishes its verified closure independently with the scope, slot, run ID, phone session ID and both opening pins. A failure records the pending stage and available operation evidence. The verifier rejects foreign context and partial closures. The Dashboard verifier additionally checks the actual handoff acknowledgement and raw link observations against the summary. The two original v2 matrices still replay explicitly with `close_context_verified=false`. They cannot supply individual v3 receipts.

The fresh v3 matrix returned `close_context_verified=true` with all 24 close contexts checked. A and B reached generation 77 idle on the original boots. The interval from B's HELD observation to the terminal ranged from 933 to 1,756 ms.

## Admission and replay

The [dual native guide](../../../../tests/peripherals/README.md#two-native-dks) covers the explicit B inputs. The [coordinator](../../../../tools/rf/native_dual.py) uses the same App plans as the mixed probes. The [verifier](../../../../tools/rf/native_mobile.py) rechecks original handoffs, both sets of device and boot bindings, operation receipts, phone release, and adjacent before/after boundaries. An index must contain all 12 distinct cases and both sets of 13 boundaries. Each CLI uses one reviewed executable SHA-256 `428e7986a05211680e377db5593dcca91243efeace2bf91f9acfdbcefc8c67d5`. The worker SHA-256 is `07593ea8ecf56a16366c03c46d8af4f22721bb354d84d6ea2d100523ab790428`.

| Slot | Build manifest SHA-256 | Frozen host 26 manifest SHA-256 |
|---|---|---|
| A | `46fed301f78fae7be610e3cc8635bcdc9c716b4c676b0eb42a3d19a411f7878c` | `3ac823e79856723a2763d4ea153ee0d2f7a662ca3039d14c23782df33aa7fe8e` |
| B | `f9130833cb10280160c53dcf38294119137bd63f5acba219c2236f0a96504fc4` | `2c6f461319146e5a5d6009fbbb26293bd3623326dea19315c2681fd2563981da` |

The private run directory retained its original name from preflight. The two pinned build manifests identify candidate 23. At generation 53 the local staging script refused a name already occupied by candidate 22. The prior file and the successful App receipt were preserved. The two final candidate 23 boundaries have separate names and were checked against the original close snapshots. No mobile command was repeated to resolve the file conflict.

```sh
pixi run --locked --no-install python -B -m tools.rf.verify_native_mobile .work/dk-native-dual-22 \
  --index docs/testing/reports/2026-12/2026-12-20-native-mobile-dual-bound.json \
  --pin 919a6019ed2ce46a8a1c93f5ed11bf5eb0a0cdaaa0effe0a813df93d9868dbbd \
  --binary .work/dk-native-dual-22/nrfix \
  --source .work/dk-native-dual-22/host-a-26 --image .work/dk-native-dual-22/build-a-23 \
  --binding .work/dk-native-dual-22/ref-a 96f7c4c422439f243593df0c8bd383cf4326e4adba2e4f76d01a19f5d8b3a2cf \
  --b-source .work/dk-native-dual-22/host-b-26 --b-image .work/dk-native-dual-22/build-b-23 \
  --b-binding .work/dk-native-dual-22/ref-b 2c357858d41145bb0ec199b845431bcfde06ce039227ffac8a2e32f1bd60a3d2
```

For the first pass, use `--index docs/testing/reports/2026-12/2026-12-20-native-mobile-dual-rust.json` and `--pin 65fa305d929ee28143cf0351cd67c44b4fe158328da64cff70b0e637679b93dc`. For the second pass, use `--index docs/testing/reports/2026-12/2026-12-20-native-mobile-dual-recovered.json` and `--pin 1d8ee50af0c18ceaa522d239bd966014ba0a1c10d5ee06b9a3804b5c9b0f6454` with the same frozen inputs and references. The separate single-board candidate 22 versus Zephyr comparison still returned 108/108 on its original evidence. The comparison scope remains specific to those earlier images and App builds.
