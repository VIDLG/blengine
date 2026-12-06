# ubrn port tooling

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
  branched from upstream `0.31.0-8` (`70d5794`) with two clean functional commits:
  1. UniFFI `0.32.2` upgrade (`Cargo.toml` / `Cargo.lock` + `ubrn_bindgen` / `ubrn_common` adaptation);
  2. JSI C++ callback thread-safety, per-runtime reload isolation, `PromiseGuard`, and `COwnedMutableBuffer` fixes.
- **Runtime package (`@ubjs/core@0.31.0-8`):** the fork does not alter `typescript/` (`@ubjs/core`),
  so `@blengine/react-native-bleng` continues to consume the published npm `@ubjs/core@0.31.0-8`.
- **Upstream return path:** `main` on the fork tracks upstream cleanly. Once upstream ships a
  UniFFI 0.32+ release incorporating the C++ callback fixes, `blengine` can drop the fork pin.

Both platforms consume the same generated C++; only the module that installs it into a runtime is
platform code (JNI on Android, ObjC++ on iOS). There is no second generator and no checked-in
Nitrogen tree.
