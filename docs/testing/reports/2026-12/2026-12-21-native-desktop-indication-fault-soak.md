# 2026-12-21 Native desktop indication, custom ATT reject, and 30s peer-loss soak

This report records fresh physical evidence on macOS CoreBluetooth against DK-A and DK-B running
the reviewed Rust/Embassy DK artifacts. It closes the remaining desktop indication, caller-selected
ATT rejection code, and 30-second desktop peer-loss soak items for this candidate; it is not by
itself a full Zephyr-retirement or release/ABI-freeze sign-off.

## Scope and topology

- Central: Apple CoreBluetooth Rust `bleng-desktop-window` (`1850616903a58fd73a049c487c93b89fd13a9610e866ef7b6c832e642f60a7bf`).
- Managed peripherals: DK-A and DK-B running the pinned Rust/Embassy DK artifacts.
- PCA10059: untouched (official passive nRF Sniffer only; outside the managed-fixture retirement gate).
- Zephyr / `DirectFixture`: not involved.

## Pinned inputs

| Input | SHA-256 |
|---|---|
| Rust host CLI | `c080ceaca43e5aede4dea744d809c0ec31937ab675df80fbd170c78182cea683` |
| DK-A manifest | `26eca49e8324af141ba9d9479a42642913951afd1c6e4c7a00d7abec81ac96a9` |
| DK-B manifest | `96e6cee902693f11662c4047f3d33fdd92080fd399330f33eabcc1775538c34c` |
| DK-A image | `705b43c2d9fa439dc6cbf405a26be173cbc855c002f215bab5e813ccd1000d15` |
| DK-B image | `c64e4b9c85a30a2a4e923434f54a2eeef4327211e62cbcff9dcfb8ab6946f07b` |
| Apple workbench window | `1850616903a58fd73a049c487c93b89fd13a9610e866ef7b6c832e642f60a7bf` |

## Observed results

### 1. Native desktop indication (`tools.desktop.native_subscription --mode indication`)

- Run directory: `.work/desktop-radio/native-indication-d5c3c01d-c33c-4c5f-adfe-48e465b2f508/`
- Opening DK-A idle snapshot: `f2136553b8df4009fa6bf02c18ddbf11a026f80dae51e047f6239286e4d5f8b7` (generation 11)
- `receipt.json` SHA-256: `9582660027c4c2c0daecc19532e449c6bf06f5f6983374d4d61af3230cc1ec24`
- `native-indication.json` SHA-256: `65d5547fb1c4771453b248e437c4e2d01a4a56a88d34fed69dd6dbaa568a4c6d`
- Observed facts: indication `ef` delivered on `indications` (`delivery=indicate`, `sequence=1`,
  `status_sha256=627c140d9dfcd72aea9bb6711a92cb96247d46bb87e15bd07c1530b162f7bf0e`), subscription
  enable and disable handoffs verified, and independent post-run `nrfix inspect` returned
  `idle=true`, `observation_enabled=false`, generation 13, snapshot
  `4537c90d47fc619cbed00f3f482f6539877170c1f8f034a03f6abc1465e424cd`.

### 2. Native desktop caller-selected ATT write reject (`--mode desktop-write-reject --write-error 0x03`)

- Run directory: `.work/desktop-radio/native-faults-634e9ffd-9160-4f61-a717-7e954fcdc9b8/desktop-write-reject/`
- Opening DK-A idle snapshot: `4537c90d47fc619cbed00f3f482f6539877170c1f8f034a03f6abc1465e424cd` (generation 13)
- `receipt.json` SHA-256: `6e7edc4a00e51add34b89530650457391358c521f281234605d34d909efaebf0`
- `nrfix-native-terminal.json` SHA-256: `63cfab39b56e31944f0767654fc35993c021eb1574b92bf7411200977046dd13`
- Observed facts: `operation=write`, `role=read-write`, `outcome=rejected`, `att_code=3` (`0x03`),
  `after=00` (unchanged), `ticket_sha256=a8ab2fd206bbe9e82868ea29b9186ea5ca442863b83990190ba4c667cdf9ce70`,
  Central observed `att 3`, and independent post-run `nrfix inspect` returned `idle=true`,
  `observation_enabled=false`, generation 15, snapshot
  `d3986c2ac6324068001d85da613e7abff46863b3198d4825c844d32b0e0bb322`.

### 3. Native desktop two-DK peer-loss 30-second soak (`--soak-seconds 30`)

- Run directory: `.work/desktop-radio/native-peer-loss-949da6b9-7a22-4df0-832e-9687b8a7a0dd/`
- Opening snapshots:
  - DK-A: `d3986c2ac6324068001d85da613e7abff46863b3198d4825c844d32b0e0bb322` (generation 15)
  - DK-B: `c0c4d2a37f1402ed873cee0e495ff6e86905440f2349320e16d07ae0f0eb10b4` (generation 1)
- `receipt.json` SHA-256: `f870d5ae61c0113b8d4b89ad4810e1d22de4cf3509db3ba1f70b19dc742832d1`
- `native-peer-loss.json` SHA-256: `fb0fdd44310c336f0bc698ce179752de54c73013881385f80d1795542edfe06a`
- Observed facts: 30-second split dwell (15s dual-link before drop + 15s surviving single-link
  after DK-A `GAP_DISCONNECT`), CoreBluetooth observed unrequested end on DK-A, DK-B survived and
  read back `READ_1`, and both owners closed idle. Independent post-run `nrfix inspect` matched
  both closing snapshots identically:
  - DK-A: `idle=true`, `generation=17`, `observation_enabled=false`, snapshot `b0be83817f2913e6d61880c4afd69b0633f0d5544673f3c0c0a7061f556bde4a`
  - DK-B: `idle=true`, `generation=3`, `observation_enabled=false`, snapshot `a069e22382a2a91d3a164c7bd7b0451c61de5eee31e683e956d0a59dfb081bc6`

## Remaining boundary

Multi-minute continuous soak beyond the 60-second single-owner `nrfix gatt` window, formal Python/PyO3
release consumer cutover, Windows/Linux host scope, and the final P7 Zephyr retirement review remain
separate gates.
