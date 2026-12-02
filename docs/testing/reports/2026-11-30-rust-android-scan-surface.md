# Rust Android backend — the scan surface: manufacturer data and scanner tuning

Date: 2026-11-30
Scope: what an Android scan can now carry and accept in `platforms/android-rust`. Device: OnePlus
PHB110 (`3ac5cc09`).

## What changed

| Piece | Before | Now |
|---|---|---|
| `nativeScanResult` | `(address, name, rssi, connectable, serviceUuids)` | plus a manufacturer blob, decoded in Rust into `AdvertisementObservation.manufacturer_data` |
| `AdvertisementObservation.manufacturer_data` | always empty — the seam never parsed a section | the advertisement's own sections, in the order the peers broadcast them |
| `ScanOptions.company_id` / `manufacturer_data` | refused at dispatch (`NotSupported`, "manufacturer-data scan filters") | accepted and applied by the shared predicate in `crates/blehub-backend` |
| `ScanOptions.android` (mode, phy, report delay, legacy) | refused at dispatch ("Android scan tuning") | forwarded to `ScanSettings.Builder`; `-1` means "the caller kept the default" |
| `ScanOptions.allow_duplicates` | **ignored** — every advertisement the framework reported became a row | collapsed per peer unless the caller asked for every advertisement (the rule the Kotlin backend already had) |
| the fixture's advertisement | local name + service UUID only | plus one manufacturer section (`company_id: 0x0059`, two-byte payload), declared in the profile and encoded by the host (no re-flash: the image applies AD types generically) |

Two decisions worth naming:

- **The blob is one array, not an array of arrays.** Java encodes
  `[companyId LE][length][payload]` pairs and Rust decodes them; a truncated tail stops the decode
  instead of shortening a payload the peer did not finish sending. The encoding is documented on
  both sides, and `mapper::manufacturer_entries` is host-tested.
- **Tuning is a hint, never a match rule.** The predicates stay in Rust, so a platform that ignores
  a scanner hint reports the same peers, only later — it cannot change what counts as a match.

## What was checked

- Host: `pixi run cargo test -p blehub-android` (15 passed — the three new mapper tests cover the
  mode/PHY constants and the blob's complete and truncated forms), `cargo clippy -D warnings`,
  `-e android check --target aarch64-linux-android`, and the seam under `javac -Werror`.
- Dashboard: a **company id** field on the scan form (`data-testid="scan-company-id"`, decimal or
  `0x` hex, 0-65535, an out-of-range value is refused rather than truncated), with
  `pixi run just desktop::web-test` at **86 passed**.
- Device, with the rebuilt APK (`android-rust-backend`) and the new dashboard bundle:

  ```
  scene scan-company-none   type company id 65535 -> tap Scan 5s
                            log: scan started / scan finished
                            advertisement count 0        verdict: passed

  scene scan-company-any    no filter -> tap Scan 5s
                            advertisement count 35       verdict: passed
  ```

  The pair is the point: same binary, same harness, one scan that ran and reported nothing and one
  that reported 35 rows. A filter that was silently dropped would have shown rows in the first run.
  They stay scratch plans (`.work/`), not catalog scenes: `count 0` holds only while no peer in the
  room advertises company `0xFFFF`, so as a permanent gate it would be a claim about the room.

- Device, duplicates (its own pair, same build):

  ```
  mobile-radio-scan          duplicates off (default)
                             every row is "×1"                verdict: passed

  scene scan-dupes-on        tap scan-duplicates, then Scan 5s
                             rows read "×23", "×7", "×33" …    verdict: passed
  ```

  Before this round the same default scan produced `×41` on one row: the framework reports every
  advertisement it hears, and nothing collapsed them. The check now happens before the identity is
  allocated, so a collapsed repeat allocates nothing, and a repeat that a *filter* rejected never
  claims the peer (a later advertisement that does satisfy the filter still gets through — pinned by
  `model_tests`).

- Device, a manufacturer filter that does match (`tests/scenes/mobile-radio-scan-company.json`,
  now a catalog scene under the `scan` capability):

  ```
  type company id 89 -> tap Scan 5s
  -45 dBm BleHubMultiRfV2DK [fd600000-0000-4000-8000-000000000000] peripheral=0 ×1
  verdict: passed
  ```

  One row, and it is the fixture. With `65535` in the same field the same build reported none, and
  with the field blank it reported 35 ambient peers — so the predicate, not the radio, is what
  selected the row. The fixture's advertisement now carries that section because
  `advertising.manufacturer_data` is declared in its profile and encoded by the host over BTP; the
  nRF image applies AD types generically, so no re-flash was involved.

## What this does **not** establish

- **No positive manufacturer match on the *payload*.** The company-id predicate is proven both ways;
  a payload prefix/mask predicate is accepted and host-tested but not driven from a scene, because
  the dashboard has no field for it.
- **No device evidence for scanner tuning** (mode, PHY, report delay, legacy). The dashboard still
  has no fields for them; the mapping is host-tested and forwarded to `ScanSettings.Builder`, and
  nothing more is claimed.
- The advertisement's **service data** is still not parsed, so `service_data` stays empty for the
  same reason `manufacturer_data` used to be: an empty list means "not reported", never "none".
- `retail`/vendor stack variation on platform `ScanFilter`s is unchanged: service UUIDs are still
  handed to the scanner, which the Kotlin backend deliberately avoids (its comment records stacks
  that drop a result when a single non-canonical service filter is present).
