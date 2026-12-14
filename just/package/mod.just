# Distributable packages: one directory per package name and version under `dist/`.
#
# `.work/staged/` stays a build cache (machine-local, no manifest, deletable at any time);
# `dist/` is what an integrator consumes. Four package kinds exist: npm tarballs (`pnpm pack`),
# a Flutter pub archive (`flutter_bleng`), a local Maven repository (`dev.blengine:bleng`), and an
# Apple SwiftPM tree (`BlengFfi`).
# `@blengine/bleng-wire` is internal to the desktop daemon/dashboard sample and is not shipped in
# `dist/`. Every payload is *re-checked* after it is built: no absolute paths, no tool output
# (`node_modules`, `.build`, `.cxx`, `.gradle`, `site`, `build`), no checkout-relative reference,
# and every declared entry actually present. See `docs/research/integrations/packaging.md`.
set working-directory := "../.."

dist_root := env_var_or_default("BLENG_DIST", justfile_directory() + "/dist")

# Pack the React Native package (`@blengine/react-native-bleng`) into dist/ and verify it.
rn:
    python -m tools.packaging.dist npm integrations/react-native-bleng --dist {{quote(dist_root)}}

# Pack the generated shared core schema (`@blengine/bleng-core`). It is the dependency the Tauri
# guest package imports by name, so it must ship before that package can resolve it.
core:
    python -m tools.packaging.dist npm crates/bleng-core/ts --dist {{quote(dist_root)}}

# Pack the Tauri guest package (`@blengine/tauri-bleng`) into dist/ and verify it.
tauri-guest: core
    python -m tools.packaging.dist npm integrations/tauri-plugin-bleng/guest-js --dist {{quote(dist_root)}}

# Pack the Flutter FFI plugin (`flutter_bleng`) into dist/ and verify it.
flutter:
    python -m tools.packaging.dist pub integrations/flutter-bleng --dist {{quote(dist_root)}}

# Merge the staged Android Maven repositories into one local repository package. Gradle consumers
# add a single `maven { url }`; the coordinates (`dev.blengine:*`) are the ones the RN module already
# declares. Requires the Android staging recipes to have run.
maven:
    python -m tools.packaging.dist maven --repo .work/staged/android-bleng-maven --dist {{quote(dist_root)}}

# Pack the staged Apple SwiftPM tree (`Package.swift` + `BlengFfiNative.xcframework` + Swift
# sources) into one package. Requires Apple staging (`just ffi::apple-bleng-package`).
apple:
    python -m tools.packaging.dist swiftpm --source .work/staged/apple-bleng --dist {{quote(dist_root)}}

# Build the already packed SwiftPM tree outside the checkout, without signing or booting a simulator.
[macos]
apple-smoke:
    python -m tools.packaging.apple_smoke --dist {{quote(dist_root)}}

# Every package line that can be built without a native staging prerequisite.
all: rn tauri-guest flutter

# Re-check every package already under dist/, by kind (manifest, sha256, delivery rules).
verify:
    python -m tools.packaging.dist verify {{quote(dist_root)}}

# Would a rebuild change what is published? Each package's *recorded* input is packed again into a
# scratch dist and the two payloads are compared file by file (content, not timestamps). Writes
# nothing under dist/ and never reaches the network. `unverifiable` means a recorded input
# (`.work/staged/…`) is gone, so freshness cannot be proven — `stale-strict` fails on that too.
stale:
    python -m tools.packaging.dist stale {{quote(dist_root)}}

stale-strict:
    python -m tools.packaging.dist stale --strict {{quote(dist_root)}}

# Install development tarballs in a fresh consumer. Pass --offline for a warm pnpm store.
smoke mode="--allow-registry": all
    python -m tools.packaging.release_smoke --development --dist {{quote(dist_root)}} {{quote(mode)}}

# The release-shape gate: tooling rules for every package already under dist/.
# Passes on a fresh checkout where nothing was packed yet; `smoke` is the artifact proof.
gate: test
    python -m tools.packaging.dist verify --allow-empty {{quote(dist_root)}}

# Print what dist/ holds, in the form an integrator reads: kind, name@version, payload, size.
list:
    python -m tools.packaging.dist list {{quote(dist_root)}}

# Turn dist/ into the exact file set to attach to one GitHub Release: each package as a single
# asset (the Maven repository and Apple SwiftPM tree become deterministic .tar.gz archives, plus a
# deterministic SwiftPM-ready `<Framework>-<v>.xcframework.zip`), SHA256SUMS, release.json and
# RELEASE.md. Uploading is a human step; this recipe never reaches the network.
release:
    python -m tools.packaging.dist release {{quote(dist_root)}}

# Consume the exported npm assets without rebuilding. CI may opt into registry dependencies.
release-smoke mode="":
    python -m tools.packaging.release_smoke --dist {{quote(dist_root)}} {{if mode == "" { "" } else { quote(mode) }}}

default_tag := "v" + trim(read(justfile_directory() + "/VERSION"))

# Render the React Native `Package.swift` rewritten from its local checkout symlink to a published
# SwiftPM `.binaryTarget(url:, checksum:)` pointing at a GitHub Release tag (read-only preview).
rn-spm-manifest tag=default_tag:
    python -m tools.packaging.dist spm-release --base-url {{quote("https://github.com/VIDLG/blengine/releases/download/" + tag)}} --dist {{quote(dist_root)}}

# Render the Flutter iOS `Package.swift` rewritten to a published SwiftPM `.binaryTarget(url:, checksum:)`.
flutter-spm-manifest tag=default_tag:
    python -m tools.packaging.dist spm-release --base-url {{quote("https://github.com/VIDLG/blengine/releases/download/" + tag)}} --manifest integrations/flutter-bleng/ios/flutter_bleng/Package.swift --dist {{quote(dist_root)}}

# Structurally synchronize `VERSION` and all owned manifests/lockfiles without touching 3rd-party deps.
bump-version version:
    python -m tools.packaging.bump_version {{quote(version)}}

# Verify every owned manifest, lockfile, doc declaration, and CHANGELOG*.md matches `VERSION`.
version-check:
    python -m tools.packaging.bump_version --check

# Print a commit summary and draft skeleton since the latest `v*` tag for curating CHANGELOG*.md.
changelog-draft version:
    python -m tools.packaging.changelog draft {{quote(version)}}

# Verify `CHANGELOG.md` and `CHANGELOG.zh-CN.md` are synchronized and cover `VERSION`.
changelog-check:
    python -m tools.packaging.changelog check

# Preview the exact bilingual GitHub Release notes block rendered for `version`.
release-notes version=trim(read(justfile_directory() + "/VERSION")):
    python -m tools.packaging.changelog render {{quote(version)}}

# Tooling tests (no pnpm, no network).
test:
    @python -m tools.io.run_quiet --test .work/logs/packaging.log -- python -m unittest discover -s tools/tests/packaging -t . -q
