set working-directory := "../.."

# Run the complete workspace test suite, including bleng-testkit conformance.
default: all

all:
    @python -m tools.io.run_quiet --test .work/logs/test-all.log -- cargo test --workspace

# Run the public bleng-core contract and gate tests with filtered Cargo output.
bleng-core:
    @python -m tools.io.run_quiet --test .work/logs/test-bleng-core.log -- cargo test -p bleng-core --all-targets

# Run bleng runtime, owner, reservation, and facade tests with filtered output.
bleng:
    @python -m tools.io.run_quiet --test .work/logs/test-bleng.log -- cargo test -p bleng --all-targets

# Include native FFI submission and view tests.
uniffi:
    @python -m tools.io.run_quiet --test .work/logs/test-uniffi.log -- cargo test -p bleng-ffi --all-targets --features "bindgen"

# Run the core Rust packages affected by contract/runtime changes.
core: bleng-core bleng uniffi

# Run only the platform-independent backend contract and caller projection gate.
conformance:
    @python -m tools.io.run_quiet --test .work/logs/test-conformance.log -- cargo test -p bleng-testkit

# Measure fake ingress to Rust FFI view delivery. Run alone on an idle machine.
delivery-bench:
    cargo bench --locked -p bleng-ffi --bench delivery

# Only the named in-memory lifecycle probes; never run a blanket set of ignored tests.
offline-stress:
    @python -m tools.offline_stress

# Run the shared facade vectors against the checkout. Reuse installed tooling; never install or pack.
facade-contract:
    @python -m tools.io.run_quiet --test .work/logs/facade-rn.log -- npm --prefix tests/consumers/react-native-bleng test -- --testPathPattern=integrations/react-native-bleng/tests/
    @python -m tools.io.run_quiet --test .work/logs/facade-tauri.log -- npm --prefix tests/consumers/react-native-bleng test -- --config ../../../tools/abi/tauri-guest.jest.cjs
    @python -m tools.io.run_quiet --test --cwd integrations/flutter-bleng .work/logs/facade-flutter.log -- flutter test --no-pub --suppress-analytics test/facade_contract_test.dart test/errors_test.dart test/facade_lanes_test.dart test/central_lifecycle_test.dart test/lifecycle_channel_test.dart test/gatt_session_test.dart

# Run all hardware-free Python tooling tests under `tools/tests/` (parallel by file; `-k` filters).
tools filter="":
    @python -m tools.io.run_quiet --test .work/logs/tools.log -- python -m pytest tools/tests -q -n auto --dist loadfile --durations=10 {{ if filter != "" { "-k " + quote(filter) } else { "" } }}

# Stable hardware-free responsibility slices; each remains a filter over the same discovery.
tools-android-safety: (tools "android_")

tools-lifecycle: (tools "lifecycle")

# The device-observed population: real device answers, not synthesized payloads.
tools-observed: (tools "regression_")

# Exercise host, provider, and Android OS controllers together via unittest (no RF/build/install).
# Stays on `unittest discover` so pytest never collects `tests/peripherals/nrf52840`.
tools-fixture:
    @python -m tools.io.run_quiet --test .work/logs/tools-fixture.log -- python -c 'import unittest; loader = unittest.TestLoader(); suite = unittest.TestSuite([loader.discover("tools/tests", pattern="test_*.py", top_level_dir="."), loader.discover("tests/peripherals/nrf52840", pattern="test_*.py", top_level_dir=".")]); result = unittest.TextTestRunner(verbosity=2, durations=10).run(suite); raise SystemExit(not result.wasSuccessful())'

# Run the hardware-free nRF52840 peripheral fixture software tests.
nrf52840:
    just peripheral::nrf52840-test

# Run the direct Rust RF integration harness offline contract tests (`FakeBackend` + typed `nrfix` schemas).
rf-rust:
    @python -m tools.io.run_quiet --test .work/logs/rf-rust.log -- cargo test -p bleng-rf-rust

# Run the real-hardware macOS CoreBluetooth + nRF52840 DK direct Rust RF scenes
# (auto-discovers DK-A/DK-B from blengine.local.toml; BLENG_RF_* env vars override).
[macos]
rf-rust-apple *args:
    CARGO_TARGET_DIR=.work/cargo-target/rf-rust-apple cargo test -p bleng-rf-rust --features apple-backend -- --ignored --test-threads=1 --nocapture {{ args }}
