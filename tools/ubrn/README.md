# ubrn port tooling

[English](README.md) · [简体中文](README.zh-CN.md)

The React Native package's JSI bindings come from `uniffi-bindgen-react-native` (`ubrn`). Because
upstream still targets UniFFI 0.31 while this workspace pins UniFFI 0.32.2 — and because BLEngine
carries C++ JSI callback thread-safety and buffer-ownership fixes — the checked-in generator output
is produced from our pinned fork [`VIDLG/uniffi-bindgen-react-native`](https://github.com/VIDLG/uniffi-bindgen-react-native)
(tag `0.32.2-vidlg.1`), never by hand.

## Generated vs hand-written

Generated (delete-and-regenerate; never edit):

| Path | Producer |
| --- | --- |
| `integrations/react-native-bleng/src/generated/*.ts` | `ubrn generate jsi bindings` |
| `integrations/react-native-bleng/cpp/generated/*.cpp/.hpp` | `ubrn generate jsi bindings` |
| `integrations/react-native-bleng/cpp/includes/*.h` | copied from the generator's runtime |

Hand-written (owned source):

- `integrations/react-native-bleng/android/src/main/cpp/bleng_bridge.cpp` — JNI install
- `integrations/react-native-bleng/ios/NativeBlengBridge.{h,mm}` — ObjC++ install/retain/retire
- `integrations/react-native-bleng/android/CMakeLists.txt`
- `integrations/react-native-bleng/android/src/main/kotlin/**`
- `integrations/react-native-bleng/specs/**`, `src/**` (except `src/generated`)

`integrations/react-native-bleng/cpp/` therefore holds only platform-neutral generated input; the
Android-only bridge and its CMake file live under `android/`.

## Rebuild the generated set

```sh
# One-time setup fetches the pinned VIDLG fork and builds the JSI CLI.
pixi run just react-native::ubrn-build-port

# Or build offline from a sibling local checkout of the fork:
UBRN_REPO_PATH=../uniffi-bindgen-react-native pixi run just react-native::ubrn-build-port

# Regenerate after an intentional ABI change, or run the check alone to verify the tree.
pixi run just react-native::ubrn-generate
pixi run just react-native::ubrn-generated-check
```

Both commands read `.work/ubrn-port/target/debug/uniffi-bindgen-react-native` and
`.work/ubrn-port/cpp/includes` from the builder. Each builds the current `bleng-ffi` host
library under `$CARGO_TARGET_DIR/debug` (default `.work/cargo-target/debug`). The check generates
into scratch space and compares the TypeScript, C++ and runtime headers including their manifests.

Set `UBRN_PORT_ROOT` for a different build location. `UBRN_REPO_URL`, `UBRN_REF`, `UBRN_COMMIT`,
and `UBRN_REPO_PATH` override the generator source. `UBRN_BIN`, `UBRN_RUNTIME_INCLUDES`,
`UBRN_UNIFFI_TOML` and `UBRN_GENERATION_CWD` override individual generation inputs. `UBRN_IMAGE`
selects an explicit metadata image and skips the Cargo build. Relative paths resolve from the
invoking working directory.

## Fork & runtime alignment

- **Generator fork (`VIDLG/uniffi-bindgen-react-native`, branch `vidlg/uniffi-0.32.2`, tag `0.32.2-vidlg.1`):**
  branched from upstream `0.31.0-8` (`70d5794`) with three orthogonal commits:
  1. `2c2a724` — UniFFI `0.32.2` upgrade (`Cargo.toml` / `Cargo.lock` + `ubrn_bindgen` / `ubrn_common` adaptation);
  2. `ba7cf26` — JSI C++ callback thread-safety, per-runtime reload isolation, `PromiseGuard`, and `COwnedMutableBuffer` fixes;
  3. `bb50ec6` — fork version bump (`0.32.2-vidlg.1`).
- **Runtime package (`@ubjs/core@0.31.0-8`):** the fork does not alter `typescript/` (`@ubjs/core`),
  so `@blengine/react-native-bleng` continues to consume the published npm `@ubjs/core@0.31.0-8`.
- **Upstream tracking issues (`jhugman/uniffi-bindgen-react-native`):**
  - [#548](https://github.com/jhugman/uniffi-bindgen-react-native/issues/548) — classic JSI C++ callback thread-safety, teardown deadlock, and `CMutableBuffer` leaks (referencing `ba7cf26`).
  - [#549](https://github.com/jhugman/uniffi-bindgen-react-native/issues/549) — UniFFI `0.33.0` upgrade tracking (referencing `2c2a724` alongside upstream `#449` for `0.32`).

## Fork maintenance & upstream sync policy

Keep the fork topology minimal so it never accumulates stale branches: **one clean upstream mirror
(`main`), one active customization branch (`vidlg/uniffi-<major.minor>`), and immutable release
tags (`<uniffi>-vidlg.<n>`)**.

1. **Routine upstream mirror (`main` never receives fork commits):**
   ```sh
   git checkout main
   git fetch upstream --tags
   git merge --ff-only upstream/main
   git push origin main --tags
   ```
2. **When upstream `ubrn` releases a new tag (same `uniffi` version):**
   Only rebase/re-branch when the release carries fixes we need or merges our patches. Branch from
   the new upstream tag, `cherry-pick` only the commits upstream has not yet absorbed (`2c2a724`
   and/or `ba7cf26`), bump to `<uniffi>-vidlg.<n+1>`, tag and push, then update `UBRN_REF` and
   `UBRN_COMMIT` in `tools/ubrn/build-port.sh` (and `@ubjs/core` if changed).
3. **When `blengine` upgrades `uniffi` (e.g. `0.32.2` → `0.33.0`):**
   `blengine`'s `Cargo.toml` drives the upgrade. Cut a single new branch (`vidlg/uniffi-0.33.0`)
   from the latest upstream release tag, adapt for the new `uniffi` version (or start from
   upstream's native support), `cherry-pick` `ba7cf26` if `#548` is still open, tag
   `0.33.0-vidlg.1`, and delete the retired `vidlg/uniffi-0.32.2` branch once `blengine` migrates
   (old tags preserve history).
4. **Exit criterion (retire the fork):**
   Once upstream ships a release targeting `blengine`'s `uniffi` version with `#548` fixed (or
   after a deliberate future migration to a mature `jsi2` runtime), point `build-port.sh` back to
   upstream and drop the fork pin.

Both platforms consume the same generated C++; only the module that installs it into a runtime is
platform code (JNI on Android, ObjC++ on iOS). There is no second generator and no checked-in
Nitrogen tree.
