# The workbench drops the Kotlin Android backend

Date: 2026-11-30. Candidate: the worktree after the `handoff` vocabulary consolidation.

Scope: `tests/consumers/tauri-bleng` (the Tauri workbench) on Android. `platforms/android` and the
RN package are **not** touched yet — see "What is left" below.

## What changed

The Android backend has been Rust (`platforms/android-rust`) since P0. The workbench still carried
the Kotlin backend beside it and chose between them with a marker file. That choice is gone:

| Before | After |
|---|---|
| `BlengBootstrap` constructed `AndroidBleBackend` on its own looper thread, minted a handoff ticket, delivered the backend through the UniFFI binding, then asked Rust to install | `BlengBootstrap` asks for the permissions, hands the confirmed context to `BleHubSeam.initialize`, and asks Rust to build the backend and install the owner |
| two JNI entry points for the radio (`blengBackendTicket` + `blengInstallOwner(ticket, …)`) plus `blengInstallRustOwner` | one radio entry point (`blengInstallOwner(receiptPath)`) plus the fake one |
| `implementation("dev.blengine:blehub-android:0.0.1")`, an AAR, and an `excludes` rule for its `libblehub_uniffi.so` | no published artifact at all; the backend links into the app's own image |
| `--backend real \| fake \| android-rust` | `--backend real \| fake` — `real` **is** the Rust backend |
| the receipt said `backend=android-rust` for that lane | the real lane writes no backend line; only `fake` does |

`uniffi.component.blehub.libraryOverride` went with it: the app has no UniFFI Kotlin bindings any
more, so it loads its own image by name and calls the JNI seam.

## The patch tool now removes as well as adds

`tools/tauri_mobile/android_owner_bootstrap.py` patches the generated Gradle project after
`cargo tauri android init`. It used to *add* the AAR dependency, the packaged-image exclusion and
the staged-Maven repository. A re-run on a project patched by the previous version would have left
those behind — a dependency on a backend the app no longer has. So `missing()` gained two parts
(`retired-kotlin-backend`, `retired-repository`) and `apply()` deletes exactly those lines,
leaving the Tauri-generated `packaging { jniLibs { keepDebugSymbols … } }` block untouched.
`--check` on the current tree says `applied`.

Tests cover it: the patch adds no artifact, is idempotent in both directions, and a project in the
old shape comes out with `androidx.webkit` still in place.

## Evidence (real device, OnePlus PHB110 `3ac5cc09`)

```
cargo tauri android build --debug --target aarch64 --apk        # no --features android-rust-backend
pixi run python -m tools.android.install_apk … → android_apk_install=passed
pixi run just tauri::android-rust-radio → radio_sequence_status=0
```

Three fixture sessions, eight plans, every one `scene=passed`:

- `mobile-radio-scan-company`, `mobile-radio-scan`, `radio-gatt`, `mobile-radio-adopt-platform`,
  `mobile-radio-descriptor`, `mobile-radio-notify` (`notification=applied`);
- `mobile-radio-background` (`notification=applied background=away:12s`);
- `mobile-radio-auto-connect` with `peer-withdraw` / `peer-return` both acknowledged and the link
  appearing after the peer returned.

The fake lane still installs the in-memory backend through the surviving JNI entry point:
`scan` and `gatt` → `scene=passed backend=fake`.

The receipt for a real launch is now `bleng: backend=…`-free —
`bootstrap=installed`, `adapter=powered_on` — which is the point: there is one backend, so there is
nothing to name.

## A flake, not a regression

`just tauri::gate` failed once at `plugin-test` with
`adapter_next_reports_the_latest_snapshot_with_its_version` reading `powered_on` where the test had
recorded `powered_off`; the rerun passed 30/30 and the test, the plugin and the fake backend are
untouched by this change. The shape is a race between the fake backend's own initial adapter
observation and the test's `adapter.track(…)`, which only the timing of a concurrent Android build
exposed. Recorded here rather than silenced — it is a latent flake in a gate, and the next time it
appears it should be fixed at the source instead of rerun.

## What is left

`integrations/react-native-bleng/android` still constructs `AndroidBleBackend` in
`AndroidPlatformSession` and implements the supervisor's `ForeignPlatformOwnerSessionFactory` in
Kotlin, and its Gradle module depends on `dev.blengine:blehub-android:0.0.1`. Retiring Kotlin needs
that factory ported to the Rust owner while the Nitro/JS surface stays identical, then the RN
managed sequence as the evidence. Until then `platforms/android` remains a published artifact, so
packaging (`dist/`, the Maven package line) is unchanged by this report.
