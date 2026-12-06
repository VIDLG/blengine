# Host-side BLE air-capture, sniffer, and live fixture verification helpers.

# Passive BLE scan from this host using Bleak.
ble-scan *args:
    python -m tools.rf.scan_ble {{ args }}

# Validate a running BLE Peripheral fixture over real RF from this host.
verify-fixture *args:
    python -m tools.rf.verify_fixture {{ args }}

# Capture BLE air traffic with the independent nRF52840 sniffer dongle.
ble-sniffer-capture *args:
    python -m tools.rf.sniffer capture {{ args }}

# List live serial devices before selecting a sniffer port.
ble-sniffer-ports:
    python -m tools.rf.sniffer ports

# Extract observed BLE advertising addresses/names from a Nordic PCAP via Scapy.
ble-sniffer-pcap-devices pcap:
    python -m tools.rf.sniffer pcap-devices --pcap {{ quote(pcap) }}

# Summarize decoded BLE data/ATT writes/notifications from a Nordic PCAP via Scapy.
ble-sniffer-pcap-att pcap:
    python -m tools.rf.sniffer pcap-att --pcap {{ quote(pcap) }}
