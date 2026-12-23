# Test Peripheral providers (nRF52840 Rust/Embassy via `nrfix`): profile checks, unit tests,
# USB inventory, and dual-board idle readiness verification.
set working-directory := "../.."

# Verify provider profiles have aligned GATT semantics and isolated RF identities.
profiles-check:
    python -m tools.rf.check_profiles

# Run hardware-free nRF52840 peripheral controller and profile software regressions.
nrf52840-test:
    python -W error::ResourceWarning -m unittest discover -s tests/peripherals/nrf52840/tests -t .

# Print a read-only J-Link USB and VCOM inventory for configured DKs in `blengine.local.toml`.
nrf52840-inventory:
    python -m tests.peripherals.nrf52840.inventory

# Inspect both Rust DKs via single-protocol `nrfix inspect` and verify idle handles.
[unix]
[positional-arguments]
nrf52840-multi-readiness +args:
    python -BS -m tests.peripherals.nrf52840.native_readiness "$@"
