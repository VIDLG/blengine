set working-directory := "../.."

# Run the complete workspace test suite, including bleng-testkit conformance.
default: all

all:
    rtk cargo test --workspace

# Run the public BLeng Core contract and gate tests with filtered Cargo output.
bleng-core:
    rtk cargo test -p bleng-core --all-targets

# Run BLeng runtime, owner, reservation, and facade tests with filtered output.
bleng:
    rtk cargo test -p bleng --all-targets

# Include native FFI submission and view tests.
uniffi:
    rtk cargo test -p bleng-ffi --all-targets --features "bindgen"

# Run the core Rust packages affected by contract/runtime changes.
core: bleng-core bleng uniffi

# Run only the platform-independent backend contract and caller projection gate.
conformance:
    rtk cargo test -p bleng-testkit

# Run all hardware-free Python tooling tests under `tools/tests/` (parallel by file; `-k` filters).
tools filter="":
    python -m pytest tools/tests -q -n auto --dist loadfile --durations=10 {{ if filter != "" { "-k " + quote(filter) } else { "" } }}

# Stable hardware-free responsibility slices; each remains a filter over the same discovery.
tools-android-safety:
    python -m pytest tools/tests -q -n auto --dist loadfile --durations=10 -k android_

tools-lifecycle:
    python -m pytest tools/tests -q -n auto --dist loadfile --durations=10 -k lifecycle

# The device-observed population: real device answers, not synthesized payloads.
tools-observed:
    python -m pytest tools/tests -q -n auto --dist loadfile --durations=10 -k regression_

# Exercise host, provider, and Android OS controllers together via unittest (no RF/build/install).
# Stays on `unittest discover` so pytest never collects `tests/peripherals/nrf52840`.
tools-fixture:
    python -c 'import unittest; loader = unittest.TestLoader(); suite = unittest.TestSuite([loader.discover("tools/tests", pattern="test_*.py", top_level_dir="."), loader.discover("tests/peripherals/nrf52840", pattern="test_*.py", top_level_dir=".")]); result = unittest.TextTestRunner(verbosity=2, durations=10).run(suite); raise SystemExit(not result.wasSuccessful())'

# Run the hardware-free nRF52840 peripheral fixture software tests.
nrf52840:
    just peripheral::nrf52840-test
