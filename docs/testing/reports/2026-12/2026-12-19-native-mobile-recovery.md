# 2026-12-19 Candidate 19 on all six mobile hosts

All 108 standalone probes passed on one nRF52840 DK A, one iPhone and one Android phone. The [v6 index](2026-12-19-native-mobile-recovery.json) covers all 18 catalog scenes on each of the six App binaries from the [previous matrix](2026-12-19-native-mobile-reconnect.md). The run used the newly installed candidate 19, frozen host 22 and a separately verified Rust CLI. The phone applications were reused by digest. The reviewed Python coordinator still supplied the Profile and managed the phone sessions.

## Scope and counts

- Generations 3 → 279 form one uninterrupted series. There were 8,004 App steps, 216 distinct run and phone session IDs and 109 independent idle boundaries with full SWD verification. All 108 sessions released successfully. All 54 Android sessions restored their Bluetooth permission grants.
- The 192 fixture windows comprise 162 real connections and 30 peer-free advertising intervals. The disconnect counter advanced from 1 to 163. A separate frozen Python reference had accounted for the first disconnect. There were 42 notifications, six indications, 18 deliberate ATT rejections and six released reads.
- The [recovery coordinator](../../../../tools/rf/native_recovery.py) checked 78 separately bound link ends across 12 recovery probes. The other 84 connections belong to the preceding 16 scene types. The 18 two-window probes and the 12 recovery probes check intermediate transitions with native receipts. The full SWD checks bracket each scene.

| App | Generations | Three cycles, ms | Ten cycles, ms | Observed background interval |
|---|---|---:|---:|---:|
| Flutter Android | 3 → 49 | 19596 | 64395 | 19.01 s |
| React Native Android | 49 → 95 | 20175 | 65333 | 18.94 s |
| Tauri Android | 95 → 141 | 21637 | 70235 | 18.93 s |
| Flutter iOS | 141 → 187 | 13436 | 42089 | 18.32 s |
| React Native iOS | 187 → 233 | 13928 | 38728 | 18.38 s |
| Tauri iOS | 233 → 279 | 12405 | 41159 | 18.36 s |

Durations are single App receipt measurements, including the scan pacing and fixture coordination in each plan. The Android runner applies the existing UID scan rate limit to repeated scan starts. The three Android hosts each observed a second notification after rejected disable. The iOS hosts all retained `unverified` and counted one value. All hosts completed a subsequent disable. The link facts probes observed Android write limits `20/20` → `244/244` and unchanged iOS limits `512/182`. The 64-byte read rendering includes length and the first 16 bytes only.

## Recovery contract

The App retains a single owner through each three- or ten-cycle scene. Each cycle scans, connects, discovers the Profile target and reads the expected value before the App issues its `drop` handoff. The coordinator checks the live phone, confirms the connection notice and sends one approval carrying that binding. The Rust SDK rechecks the peer and database before `END_LINK`. After the controller reports disconnection, CLI evidence must show zero restarts, one more disconnect, the next generation idle and unchanged notification history. Each new CLI process uses the previous verified idle snapshot. A missing receipt, mismatched binding, unexpected counter or late handoff fails the probe.

On the phone, every cycle reported `linkEnd=unrequested`. The first cycle additionally preserved the rendered value through the quiet window and withdrew link-dependent controls. Each cycle checked its own ledger and excluded an App-initiated disconnect. These observations apply to a peripheral ending an established link. They do not measure radio toggles, permission changes, phone process restoration or spontaneous loss rates.

## Independent inputs and replay

| Object | SHA-256 |
|---|---|
| Candidate 19 A manifest | `56f575f32bd7126bd880ee8d18f2f3c60b65f3aa22621d4a1ab1550e9a9c4ca3` |
| A BIN, 195,336 bytes | `bb36d1a62683ff7df2e2e30487a4f3848dba6574ab3458118fadef9cb482bd57` |
| Host 22 A manifest | `724ea83f103ec2167fc3d615f0efac3867ad26904d9b565d633114c74123a707` |
| Rust CLI | `428e7986a05211680e377db5593dcca91243efeace2bf91f9acfdbcefc8c67d5` |
| SWD worker | `85592187974bb4e798231e06ac8a850965a9ca93eab2e1bdde8c4c326c572d7f` |
| Frozen Python reference | `c84e0eaac385464b9349847097f0f588ddefd3b74d261621059a3c288f64941f` |

Run on the evidence machine with the private session, phone, binding and fixture files retained in place. The [operator guide](../../../../tests/peripherals/README.md#mobile-probes-with-the-rust-cli) describes live admission.

```sh
pixi run --locked --no-install python -B -m tools.rf.verify_native_mobile .work/dk-mobile-19 --index docs/testing/reports/2026-12/2026-12-19-native-mobile-recovery.json --pin aabd35584db32e52f9e0d9fb8911bef4467cce1fbbc06780e12a7c22b76baa9a --source .work/dk-mobile-19/host-a-22 --image .work/dk-mobile-19/build-a-19 --binary .work/dk-mobile-19/nrfix --binding .work/dk-mobile-19/python-reference c84e0eaac385464b9349847097f0f588ddefd3b74d261621059a3c288f64941f
```

## Post-review checks

Review moved the binding and counter continuity checks to each live transition, before permitting the next cycle. The same rules rechecked the full matrix offline. Two additional ten-cycle runs exercised the revised live coordinator. Flutter Android advanced 279 → 289 (`0d21b93e6e146c6adc6189a395bbd960f1f9749d82ac597c25db8692ddb66909`) and Tauri iOS advanced 289 → 299 (`d2cd8a08fe040e73b5a0a20bedda7f78ead1cfa6ebf1ceef145a5478ea527c4d`). These runs are separate from the 108. The final independent readback matched the installed image and four startup settings were unchanged.

The probe verdict remains `host_gate_status=pending`. This evidence covers the pinned DK A and App files. Full paired comparison against the reference stack, concurrent physical fixtures, other boards and release admission remain independent decisions. No default fixture package was replaced.
