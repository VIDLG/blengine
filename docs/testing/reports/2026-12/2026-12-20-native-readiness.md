# 2026-12-20 Native DK readiness without the reference SDK

The `d231547` working tree ran [dual readiness](../../../../tests/peripherals/nrf52840/README.md#rust-dk-readiness) on macOS arm64 with the two installed [candidate 23 images](2026-12-20-native-mobile-dual-rust.md). The host tool came from an independently verified native archive. The local run directory contained an executable and two copies of the sealed build directories. No adjacent source checkout, frozen Python host, probe worker or Zephyr image was needed for this command.

`python -BS` loaded the launcher without site packages. Both `nrfix` and `serial` were absent from the import path. The launcher read the two configured mappings, hashed the Profile files and staged a private executable. Device identifiers went through stdin. Only Rust acquired physical leases and opened UARTs. The CLI ran with an empty program search path.

```sh
pixi run --locked --no-install just peripheral::nrf52840-multi-readiness \
  --native .work/dk-readiness-23/nrfix 58bf3c3c45f168d77731ff2329262ae255759f1a4faffff3d5fcd5f885dca9f1 \
  --image .work/dk-readiness-23/a 46fed301f78fae7be610e3cc8635bcdc9c716b4c676b0eb42a3d19a411f7878c \
  --b-image .work/dk-readiness-23/b f9130833cb10280160c53dcf38294119137bd63f5acba219c2236f0a96504fc4 \
  --authorize-advertising
```

Both boards advanced from generation 77 to 78. A reported 2,023 ms advertising and B reported 2,020 ms. The conservative lower bound for overlapping board observations was 1,779 ms. The launcher output SHA-256 was `cd1532e50f6151fea91ea7e37c7b2b9fe1ed8defdde6f159bdc388dc99741c54`. A separate check holding B's lock rejected admission without changing either snapshot. Two later direct CLI checks advanced the boards to generation 80. The fixture repository retains the independent final readbacks in its `docs/testing/reports/native-readiness.md`.

This is a peer-free board readiness check. It does not establish mobile reception or replace the managed scene gate. `peripheral::nrf52840-zephyr-readiness` retains the earlier reference procedure for DKs already running Zephyr v2. The regular Pixi environment still installs the pinned wheel for other consumers.
