nrf_control := "python -m tests.peripherals.nrf52840.provider"

# Run nRF software regressions without hardware or firmware tools.

nrf52840-test:
    python -W error::ResourceWarning -m unittest discover -s tests/peripherals/nrf52840/tests -t .
    python -W error::ResourceWarning -m unittest tools.tests.rf.test_rf_fixture

# Watch a captured DK-A read expire under the production Apple I/O watchdog.
[macos]
apple-watchdog policy="production":
    python -m tools.rf.apple_watchdog {{ quote(policy) }}

# Read-only inventory of every configured DK J-Link identity and its current VCOMs.
# Device names and serials come from blengine.local.toml; no DK count or name is assumed.
nrf52840-inventory:
    python -m tests.peripherals.nrf52840.inventory

# Read the installed image identity from the physical DK control plane.
# This never flashes, resets, advertises, or infers identity from a local build.
nrf52840-attestation probe_serial output:
    python -m nrfix.fixture.capture --probe-serial {{ quote(probe_serial) }} --output {{ quote(output) }}

# Run the non-destructive Core/GAP/GATT/profile doctor over the configured serial port.
nrf52840-doctor:
    {{ nrf_control }} doctor

# Two Rust DKs. Require the CLI and image pins and explicit advertising authorization.
[unix]
[positional-arguments]
nrf52840-multi-readiness +args:
    python -BS -m tests.peripherals.nrf52840.native_readiness "$@"

# Only for boards already running the Zephyr v2 reference.
nrf52840-zephyr-readiness:
    python -m tests.peripherals.nrf52840.multi_fixture readiness

# Freeze one desktop radio session for a DK slot (a or b) and print its request path.
# This is the immutable input `peripheral::nrf52840-direct-start` consumes; it never opens
# a device. The default policy is `persistent`, so a Central that disconnects is followed
# by the peer advertising again (see the advertising lifecycle in the tester image).
nrf52840-desktop-session slot="a" root=".work/desktop-radio":
    python -m tests.peripherals.nrf52840.desktop_session --slot {{ slot }} --root {{ root }}

# Start the direct provider-owned BTP fixture and wait for advertising readiness.
nrf52840-direct-start fixture_request="":
    if test -n {{ quote(fixture_request) }}; then {{ nrf_control }} direct-start --fixture-request {{ quote(fixture_request) }}; else {{ nrf_control }} direct-start; fi

# Run the long-lived direct provider-owned BTP fixture in the foreground.
nrf52840-direct-serve fixture_request="":
    if test -n {{ quote(fixture_request) }}; then {{ nrf_control }} direct-serve --fixture-request {{ quote(fixture_request) }}; else {{ nrf_control }} direct-serve; fi

# Verify that the nRF52840 fixture emitted its readiness marker.
nrf52840-ready:
    {{ nrf_control }} ready

# Report the external nRF52840 fixture process state.
nrf52840-status:
    {{ nrf_control }} status

# Stop the external nRF52840 fixture without flashing or resetting the target.
nrf52840-stop:
    {{ nrf_control }} stop
