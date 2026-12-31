# Rust workspace, facade contract, and Python tooling unit/conformance test suites.
set working-directory := "../.."

# Run the complete Rust workspace test suite, including bleng-testkit conformance.
all:
    @python -m tools.io.run_quiet --test .work/logs/test-all.log -- cargo test --workspace

# Run the public bleng-core contract and gate tests with filtered Cargo output.
bleng-core:
    @python -m tools.io.run_quiet --test .work/logs/test-bleng-core.log -- cargo test -p bleng-core --all-targets

# Run bleng runtime, owner, reservation, and facade tests with filtered output.
bleng:
    @python -m tools.io.run_quiet --test .work/logs/test-bleng.log -- cargo test -p bleng --all-targets

# Run native FFI submission and view tests (with `bindgen` feature).
uniffi:
    @python -m tools.io.run_quiet --test .work/logs/test-uniffi.log -- cargo test -p bleng-ffi --all-targets --features "bindgen"

# Run the core Rust packages affected by contract/runtime changes.
core: bleng-core bleng uniffi

# Run only the platform-independent backend contract and caller projection gate.
conformance:
    @python -m tools.io.run_quiet --test .work/logs/test-conformance.log -- cargo test -p bleng-testkit

# Measure fake ingress to Rust FFI view delivery (run alone on an idle machine).
delivery-bench:
    cargo bench --locked -p bleng-ffi --bench delivery

# Run the named in-memory lifecycle, lease, and capacity stress probes.
offline-stress:
    @python -m tools.offline_stress

# Run the shared RN, Tauri guest, and Flutter facade contract vectors against the checkout.
facade-contract:
    @python -m tools.io.run_quiet --test .work/logs/facade-rn.log -- npm --prefix tests/consumers/react-native-bleng test -- --testPathPattern=integrations/react-native-bleng/tests/
    @python -m tools.io.run_quiet --test .work/logs/facade-tauri.log -- npm --prefix tests/consumers/react-native-bleng test -- --config ../../../tools/abi/tauri-guest.jest.cjs
    @python -m tools.io.run_quiet --test --cwd integrations/flutter-bleng .work/logs/facade-flutter.log -- flutter test --no-pub --suppress-analytics test/facade_contract_test.dart test/errors_test.dart test/facade_lanes_test.dart test/central_lifecycle_test.dart test/lifecycle_channel_test.dart test/gatt_session_test.dart

# Check the embedded catalog and speak real MCP stdio to the desktop binary without a radio.
agent:
    python -m tools.rf.desktop_catalog
    cargo test --locked -p bleng-desktop-cli --test cli_mcp
    cargo test --locked -p bleng-mcp --features lab --lib
    cargo test --locked -p bleng-desktop-cli --features lab --test cli_mcp

# Run all hardware-free Python tooling tests under `tools/tests/` (optional `-k` filter).
tools filter="":
    @python -m tools.io.run_quiet --test .work/logs/tools.log -- python -m pytest tools/tests -q -n auto --dist loadfile --durations=10 {{ if filter != "" { "-k " + quote(filter) } else { "" } }}

# Run both `tools/tests/` and `tests/peripherals/nrf52840` via `unittest discover` (no RF/build).
tools-fixture:
    @python -m tools.io.run_quiet --test .work/logs/tools-fixture.log -- python -c 'import unittest; loader = unittest.TestLoader(); suite = unittest.TestSuite([loader.discover("tools/tests", pattern="test_*.py", top_level_dir="."), loader.discover("tests/peripherals/nrf52840", pattern="test_*.py", top_level_dir=".")]); result = unittest.TextTestRunner(verbosity=2, durations=10).run(suite); raise SystemExit(not result.wasSuccessful())'
