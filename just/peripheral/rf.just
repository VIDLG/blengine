# Host-side BLE air-capture and sniffer helpers.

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
