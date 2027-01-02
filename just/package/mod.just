# Distributable packages under `dist/` (npm tarballs, Flutter pub archive, Maven repo,
# Apple SwiftPM tree, release bundle, version sync, and bilingual changelogs).
set working-directory := "../.."

dist_root := env_var_or_default("BLENG_DIST", justfile_directory() + "/dist")
default_tag := "v" + trim(read(justfile_directory() + "/VERSION"))

# Pack `@blengine/react-native` into `dist/` and verify it.
rn:
    test -x integrations/react-native-bleng/node_modules/.bin/tsc || npm --prefix integrations/react-native-bleng ci --ignore-scripts --no-audit --no-fund
    npm --prefix integrations/react-native-bleng run build
    python -m tools.packaging.dist npm integrations/react-native-bleng --dist {{ quote(dist_root) }}

# Pack `@blengine/tauri` guest with its verified package-local TypeScript projection.
tauri-guest:
    python -m tools.abi.shared_js check
    test -x integrations/tauri-plugin-bleng/guest-js/node_modules/.bin/tsc || npm --prefix integrations/tauri-plugin-bleng/guest-js ci --ignore-scripts --no-audit --no-fund
    npm --prefix integrations/tauri-plugin-bleng/guest-js run build
    python -m tools.packaging.dist npm integrations/tauri-plugin-bleng/guest-js --dist {{ quote(dist_root) }}

# Pack `flutter_bleng` into `dist/` and verify it.
flutter:
    python -m tools.packaging.dist pub integrations/flutter-bleng --dist {{ quote(dist_root) }}

# Pack the staged `dev.blengine:bleng` Android Maven repository into `dist/`.
maven:
    python -m tools.packaging.dist maven --repo .work/staged/android-bleng-maven --dist {{ quote(dist_root) }}

# Pack the staged Apple SwiftPM tree (`BlengFfi` + `BlengFfiNative.xcframework`) into `dist/`.
apple:
    python -m tools.packaging.dist swiftpm --source .work/staged/apple-bleng --dist {{ quote(dist_root) }}

# Stage a trusted, already built Apple Silicon CLI after checking its MCP identity.
[macos]
desktop-cli binary=".work/cargo-target/release/bleng-desktop":
    python -m tools.packaging.dist desktop-cli --binary {{ quote(binary) }} --dist {{ quote(dist_root) }}

# Build the packed Apple SwiftPM tree outside the checkout without signing or booting a simulator.
[macos]
apple-smoke:
    python -m tools.packaging.apple_smoke --dist {{ quote(dist_root) }}

# Pack all packages that require no native staging prerequisite (`rn`, `tauri-guest`, `flutter`).
all: rn tauri-guest flutter

# Re-check every package under `dist/` against its manifest, SHA-256, and delivery rules.
verify:
    python -m tools.packaging.dist verify {{ quote(dist_root) }}

# Check whether any packed artifact under `dist/` is stale relative to its recorded inputs.
stale:
    python -m tools.packaging.dist stale {{ quote(dist_root) }}

# Strict staleness check that also fails when recorded staging inputs are missing.
stale-strict:
    python -m tools.packaging.dist stale --strict {{ quote(dist_root) }}

# Install development tarballs in an isolated consumer (pass `--offline` for a warm pnpm store).
smoke mode="--allow-registry": all
    python -m tools.packaging.release_smoke --development --dist {{ quote(dist_root) }} {{ quote(mode) }}

# Run packaging unit tests and verify any artifacts already present under `dist/`.
gate: test
    python -m tools.packaging.dist verify --allow-empty {{ quote(dist_root) }}

# Print a concise table of packages currently staged under `dist/`.
list:
    python -m tools.packaging.dist list {{ quote(dist_root) }}

# Export all five SDK archives, the macOS CLI, `SHA256SUMS`, `release.json`, and `RELEASE.md`.
release:
    python -m tools.packaging.dist release {{ quote(dist_root) }}

# Smoke-test exported public npm release archives without rebuilding.
release-smoke mode="":
    python -m tools.packaging.release_smoke --dist {{ quote(dist_root) }} {{ if mode == "" { "" } else { quote(mode) } }}

# Preview the React Native `Package.swift` rewritten to a published GitHub Release XCFramework URL.
rn-spm-manifest tag=default_tag:
    python -m tools.packaging.dist spm-release --base-url {{ quote("https://github.com/VIDLG/blengine/releases/download/" + tag) }} --dist {{ quote(dist_root) }}

# Preview the Flutter iOS `Package.swift` rewritten to a published GitHub Release XCFramework URL.
flutter-spm-manifest tag=default_tag:
    python -m tools.packaging.dist spm-release --base-url {{ quote("https://github.com/VIDLG/blengine/releases/download/" + tag) }} --manifest integrations/flutter-bleng/ios/flutter_bleng/Package.swift --dist {{ quote(dist_root) }}

# Synchronize `VERSION` and all owned manifests, lockfiles, and package READMEs.
bump-version version:
    python -m tools.packaging.bump_version {{ quote(version) }}

# Verify every owned manifest, lockfile, and bilingual changelog matches `VERSION`.
version-check:
    python -m tools.packaging.bump_version --check

# Print a commit summary and draft changelog skeleton since the latest `v*` tag.
changelog-draft version:
    python -m tools.packaging.changelog draft {{ quote(version) }}

# Verify `CHANGELOG.md` and `CHANGELOG.zh-CN.md` are synchronized and cover `VERSION`.
changelog-check:
    python -m tools.packaging.changelog check

# Preview the bilingual GitHub Release notes rendered for `version`.
release-notes version=trim(read(justfile_directory() + "/VERSION")):
    python -m tools.packaging.changelog render {{ quote(version) }}

# Run offline packaging unit tests (no pnpm, no network).
test:
    @python -m tools.io.run_quiet --test .work/logs/packaging.log -- python -m unittest discover -s tools/tests/packaging -t . -q
