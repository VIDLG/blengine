# 2026-12-19 Mobile comparison on DK A

Candidate 22 matched the Zephyr reference in **108 of 108** pairs. All four Rust candidates passed their own 108 standalone probes. Comparing the actual App observations exposed six differences in candidate 19 and three each in 20 and 21. `host_gate_status` remains `pending`.

## Observations

Each row used the same nRF52840 DK A, Profile, iPhone, Android phone and six App binaries. Each platform ran the same 18 scenes on React Native, Flutter and Tauri. `mtuWrites` shows the platform limits for writes with and without response in bytes. Every host on each platform produced the values below.

| Firmware | Android before and after MTU request | iOS before and after unsupported request | Pairs matching Zephyr |
|---|---|---|---|
| Zephyr reference | `20/20` → `248/248` | `512/248` → `512/248` | Reference |
| [19](2026-12-19-native-mobile-recovery.json) | `20/20` → `244/244` | `512/182` → `512/182` | 102/108 |
| [20](2026-12-19-native-mobile-mtu.json) | `20/20` → `248/248` | `512/182` → `512/182` | 105/108 |
| [21](2026-12-19-native-mobile-rx.json) | `20/20` → `248/248` | `512/182` → `512/182` | 105/108 |
| [22](2026-12-19-native-mobile-dle.json) | `20/20` → `248/248` | `512/248` → `512/248` | 108/108 |

All differences reported by the [comparator](../../../../tools/rf/mobile_compare.py) were in `link-facts`, field `mtuWrites`. Candidate 20 raised the ATT MTU ceiling from 247 to 251. Candidate 21 returned the local Server Rx MTU in the exchange response while retaining the negotiated minimum for operations. Candidate 22 enabled peripheral Data Length Extension (DLE) in the Nordic controller. This was the only board source change from 21 to 22. Subsequent iOS fixture samples included MTU 251 where candidate 21 had shown 185. An early sample can still show the initial MTU 23. These observations cover the tested phone and controller combination. There was no independent over-the-air trace of the link layer negotiation.

The platform limits do not establish the maximum stored attribute length. The candidate still limits characteristic values, fault payloads and publications to 244 bytes. The App's 64-byte readback presentation covers its length and the first 16 bytes. After a refused CCC disable, Android observed the second notification on all three hosts. All three iOS hosts reported `unverified` on both stacks.

## What was paired

The old December 13 sequences failed current admission. Their iOS App trees differed, the runtime identity was stale, and Android install receipts failed the current ordinary-shell policy. We retained those records separately. The new reference used six full managed sequences on one Zephyr boot. Each sequence released its session and all 18 child bundles passed current verification. The App executed 8,016 steps, including four extra permission prompt steps on each first iOS scan.

Each native matrix used a separate phone session per scene, 8,004 App steps and 109 pinned UART → SWD → UART boundaries. Candidate 22 covered 192 fixture windows, 162 connections and 78 fixture-initiated link ends across the two recovery scenes. The mobile sequence ran from generation 3 through 279, after an independent macOS cancellation reference. The [recovery contract](2026-12-19-native-mobile-recovery.md#recovery-contract) still applies.

The [offline entry](../../../../tools/rf/verify_native_mobile.py) replays both original evidence formats. It pairs by platform, surface and scene, checks App hashes, SDK, fixed Profile, physical binding, distinct boots and sessions, then compares reconstructed actions, read values, state fields, handoffs, advertisements, branch decisions and fault outcomes. Each side independently validates its deadlines, release and cleanup. Signal strength varies. Consecutive successful scan pulls may repeat. Recovery ledger snapshots must agree on their overlapping history. Only the first managed iOS scan may add the canonical prompt handling. A missing reference pin alongside native inputs is an error.

## Reproduction

The reference fingerprint covers the six session inventories and 108 sealed scene manifests. Keep the private evidence directories, App files and physical bindings local. See the [operator guide](../../../../tests/peripherals/README.md#compare-a-native-matrix-with-zephyr) for inventory and admission.

```sh
pixi run --locked --no-install python -B -m tools.rf.verify_native_mobile .work/dk-mobile-22 \
  --index docs/testing/reports/2026-12/2026-12-19-native-mobile-dle.json \
  --pin 0dd8873aa543e14d02700eb0057bf7bfa9d84fb88f047a008eeabf210004bc7a \
  --source .work/dk-mobile-22/host-a-25 --image .work/dk-mobile-22/build-a-22 \
  --binary .work/dk-mobile-22/nrfix \
  --binding .work/dk-mobile-22/python-reference 0fb8aeb813a40dbe10c049016f541fcde6c0e625667c17be7123c54464574d3c \
  --zephyr .work/dk-parity-19 5b78e8727b1f7805dd50518d4f1d0f33a483eca6e2a7641d6b02604f45ccb762
```

For earlier candidates substitute the corresponding `dk-mobile-<n>` root, build, host, index, index digest and same-boot Python receipt digest. The Zephyr fingerprint stays fixed. Runs 19–21 return exit code 1 with the differences above. The original [candidate 19 report](2026-12-19-native-mobile-recovery.md) retains its original pins.

| Candidate / host | Index SHA-256 | Python reference `passed.json` SHA-256 |
|---|---|---|
| 20 / 23 | `1ee5af09e0846c2634f201a0391e011e8c021dd856d0d47abb1b7898ab4c0596` | `527d631042bc7a2b437821c9720ddaa5f1f8f3c7ee229f32a62f9fe8090a18ea` |
| 21 / 24 | `e2d09fc88d102bc85efdf2f95da5edc58a3ee65221f1bbef532d96f10d64b8c4` | `e7635b29953efb35f8cc775702141bb615e9ceeb8de7abc89763f1bf2cf10cc2` |

The native CLI SHA-256 was `428e7986a05211680e377db5593dcca91243efeace2bf91f9acfdbcefc8c67d5` and the independent worker SHA-256 was `85592187974bb4e798231e06ac8a850965a9ca93eab2e1bdde8c4c326c572d7f`. The reference wheel SHA-256 was `5d25696b2c14b28db830c372b0156ca20b103e4593d873a13acbfa6d0e4a05b5`. The installed Zephyr image identity was `b12fe8657545b81d5d7c9a0ff80e430daf0ea342be74899e327665d143f2645e`. DK B remained untouched. Dual-board operation, long-running stability and a default provider switch remain outside this comparison.

## Same-board rollback rehearsal

After the mobile comparison, a separate installation of the same native archive and fresh copies of the build and host passed local admission. The fixture owner restored Zephyr on DK A and then reinstalled candidate 22. The [Apple comparison](../../../../tests/peripherals/README.md#physical-apple-comparison) used the same host 25 manifest (`c732e90b258e3803e4885a9adaa7d53564b15445510c1a0db4ebe63f95f0fa00`) and the same Central binaries for each boot. Each Rust receipt was paired with its matching Zephyr receipt. All four comparisons passed. The table records `passed.json` SHA-256 values.

| Boot | GATT | Queued read cancellation |
|---|---|---|
| 22 before rollback | `0172e768f094ec247d08a26f4e08a1d12e8876d87ac501ad582576af047c863a` | `70cd46852d7affd4fc4662e4109249f5605c3f0e54a7910e27db859567521b50` |
| Zephyr | `b24f93b2f0985a7133175567c8351f3ed3e59f9029926b8c5385033ae4f27bc4` | `8ab5a4c535477439f7f8ffc5d264d52b2b31079b5578bd9ee8562deab5843ffb` |
| 22 reinstalled | `c2d6e1b7e6a325116dcad6c65f010f9d0eca0034b4a82925c6d07ea49804e02e` | `2dd7f3d5cf0f65b9dbcfacef643b4774dfec24586c95df5b521be19de11922e7` |

The first cancellation attempt began 0.15 s after the GATT run. Its four retained fault receipts still occupied the slots. `ARM` returned `Busy` (`0x06`). The failed log SHA-256 is `71ba6856f8c2e7ef6882745dbc78cb2630a8a7581d71a935ec0017c85136989d`. The board closed idle at generation 283. A new session after a 61-second wait passed. The seven attempts used distinct sessions on one physical board and three distinct boots. The final board readback showed candidate 22 idle at generation 5. The mobile evidence above belongs to the earlier boot. A new live probe needs a fresh binding.
