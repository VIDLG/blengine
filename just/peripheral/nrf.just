# Run nRF software regressions without hardware or firmware tools.

nrf52840-test:
    python -W error::ResourceWarning -m unittest discover -s tests/peripherals/nrf52840/tests -t .

# Read-only inventory of every configured DK J-Link identity and its current VCOMs.
# Device names and serials come from blengine.local.toml; no DK count or name is assumed.
nrf52840-inventory:
    python -m tests.peripherals.nrf52840.inventory

# Two Rust DKs. Inspect both boards via single-protocol `nrfix inspect` and verify idle handles.
[unix]
[positional-arguments]
nrf52840-multi-readiness +args:
    python -BS -m tests.peripherals.nrf52840.native_readiness "$@"
