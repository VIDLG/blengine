# ubrn/JSI C++ provenance

This directory is the package's ubrn (uniffi-bindgen-react-native) bindings path. It is the only
native bindings path on both platforms; the platform install files live beside their targets
(`android/src/main/cpp/bleng_bridge.cpp`, `ios/NativeBlengBridge.mm`).

| Path | Origin | Regenerated? |
| --- | --- | --- |
| `generated/bleng_core.cpp`, `generated/bleng_core.hpp` | `uniffi-bindgen-react-native generate jsi bindings --library` | yes (`npm run generate:ubrn`) |
| `generated/bleng_ffi.cpp`, `generated/bleng_ffi.hpp` | same | yes |
| `includes/*.h` | the generator's `cpp/includes` runtime support headers | yes (copied by the same script) |

The generated files are produced from the Stable UniFFI image in `crates/bleng-ffi` (the
unstripped macOS dylib under `.work/ubrn-port-0322` was used for metadata). The exact inputs/outputs
are pinned by `SHA256SUMS` in each subdirectory and re-checked with
`npm run check:ubrn` / `just react-native::ubrn-generated-check`.

`android/CMakeLists.txt` compiles `generated/*.cpp` plus `bleng_bridge.cpp` into `libbleng_bridge.so`
and links the image extracted from the resolved `dev.blengine:bleng` AAR. `generated/` and
`includes/` must not be edited by hand: change the Rust image or `ubrn.uniffi.toml`, then regenerate.
