# Single-protocol RF execution (Layer 1 direct Rust + Layer 2 mobile), evidence verification,
# and passive BLE air-capture sniffer helpers.
set working-directory := "../.."

# Run the 18 offline FakeBackend direct Rust RF contract scenes.
rust:
    @python -m tools.io.run_quiet --test .work/logs/rf-rust.log -- cargo test -p bleng-rf-rust

# Run the 21 live macOS CoreBluetooth + nRF52840 DK direct Rust RF scenes.
[macos]
[positional-arguments]
rust-apple *args:
    CARGO_TARGET_DIR=.work/cargo-target/rf-rust-apple cargo test -p bleng-rf-rust --features apple-backend -- --ignored --test-threads=1 --nocapture "$@"

# Run one managed mobile RF scene (`surface`: rn|flutter|tauri, `platform`: android|ios).
[positional-arguments]
scene surface platform name +args:
    #!/usr/bin/env sh
    set -eu
    shift 3
    exec python -m tools.rf scene --surface {{ quote(surface) }} --platform {{ quote(platform) }} --fixture-backend native --scene {{ quote(name) }} "$@"

# Run a batched managed mobile RF sequence (`surface`: rn|flutter|tauri, `platform`: android|ios).
[positional-arguments]
sequence surface platform *args:
    #!/usr/bin/env sh
    set -eu
    shift 2
    exec python -m tools.rf sequence --surface {{ quote(surface) }} --platform {{ quote(platform) }} --fixture-backend native "$@"

# Run one physical RF probe (`pair`, `overlap`, or `permission`) on a mobile host.
[positional-arguments]
probe surface platform name +args:
    #!/usr/bin/env sh
    set -eu
    shift 3
    exec python -m tools.rf probe --surface {{ quote(surface) }} --platform {{ quote(platform) }} --probe {{ quote(name) }} "$@"

# Verify one sealed mobile RF scene or sequence evidence directory offline (fail-closed).
verify attempt:
    python -m tools.rf.evidence {{ quote(attempt) }}

# List live serial devices before selecting a passive BLE sniffer port.
sniffer-ports:
    python -m tools.rf.sniffer ports

# Capture BLE air traffic with the independent nRF52840 sniffer dongle.
[positional-arguments]
sniffer-capture *args:
    python -m tools.rf.sniffer capture "$@"

# Extract observed BLE advertising addresses and names from a Nordic PCAP via Scapy.
sniffer-pcap-devices pcap:
    python -m tools.rf.sniffer pcap-devices --pcap {{ quote(pcap) }}

# Summarize decoded BLE data/ATT writes and notifications from a Nordic PCAP via Scapy.
sniffer-pcap-att pcap:
    python -m tools.rf.sniffer pcap-att --pcap {{ quote(pcap) }}
