# `nrfix gatt` contract snapshot v1

[English](README.md) · [简体中文](README.zh-CN.md) · [Peripheral ownership](../README.md)

[NDJSON](nrfix-gatt-v1.ndjson) and its [SHA-256 pin](nrfix-gatt-v1.ndjson.sha256) are a byte-for-byte test-data import from `nrfix` (`crates/nrfix/tests/contracts/`). The native host checks `SessionCommand` inputs through its dispatcher and serializes `OutEvent` from replies and synthetic board events. **v1 versions the examples**, not the device protocol, wheel or firmware. Neither fixture uses these files at runtime.

Read `event` first: even an ACK with an `op` is stdout. An `op` without `event` is stdin. After `finished`, the untagged object is a closing `Inspection`. One session closes cleanly; the second reports a frame resync and must fail the clean-close check despite returning to idle. Line order makes replay deterministic, not a guarantee of ACK order on live hardware. These synthetic identities, roles and handles are not live targets or RF evidence.

## Offline checks

Run from the BLEngine root. Neither command needs a provider checkout, installed CLI, device configuration or radio.

```sh
pixi run --frozen cargo test --locked --offline -p bleng-rf-rust --test nrfix_gatt_contract
pixi run --frozen python -B -m unittest tests.peripherals.nrf52840.tests.test_nrfix_gatt_contract
```

- [Rust](../../rf-rust/tests/nrfix_gatt_contract.rs) checks all 15 command and 18 event variants using `FixtureCommand` and `FixtureEvent`. Whole-object comparisons detect omitted, ignored or defaulted fields without requiring JSON key order.
- [Python](../nrf52840/tests/test_nrfix_gatt_contract.py) verifies the file pin, captures the controller's actual stdin and releases the matching stdout segment only after each write. Operations without a Python helper exercise transport only. Both suites check the two closing inspections.

## Updating the snapshot

1. Obtain only the host-reviewed `.ndjson` and `.sha256` files. Compare the pin with the upstream review, not just the bundled checksum. Do not read a sibling source tree or regenerate examples from a consumer.
2. In this directory run `shasum -a 256 -c nrfix-gatt-v1.ndjson.sha256`. Review the line diff, including both directions and the closing inspections. Keep the UTF-8 bytes and final LF intact. Use a new version for incompatible changes.
3. Run both checks above. The tests also run under `pixi run just rf::rust` and `pixi run just peripheral::nrf52840-test`, respectively. No wheel, frozen profile or prior evidence changes with this import.
