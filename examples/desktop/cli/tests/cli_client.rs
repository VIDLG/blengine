//! End-to-end checks of the CLI as a complete daemon client.
//!
//! Each test spawns the real `bleng-desktop serve` over a temporary Unix socket and drives the
//! real `bleng-desktop` binary, so argument parsing, the lease handshake, scan-by-name, GATT
//! discovery, value encoding and output formatting are exercised across a process
//! boundary. The backend is the development fake: no radio, no permission prompt.

#![cfg(unix)]

use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};
use std::time::{Duration, Instant};

/// Cargo builds the binary and points this at it for integration tests.
const BLENG_DESKTOP: &str = env!("CARGO_BIN_EXE_bleng-desktop");

fn socket_path(tag: &str) -> PathBuf {
    // Short path: macOS `temp_dir()` can exceed the Unix-socket limit.
    PathBuf::from("/tmp").join(format!("bleng-cli-{tag}-{}.sock", std::process::id()))
}

fn wait_for_socket(path: &Path) -> bool {
    let deadline = Instant::now() + Duration::from_secs(10);
    while Instant::now() < deadline {
        if path.exists() {
            return true;
        }
        std::thread::sleep(Duration::from_millis(25));
    }
    false
}

/// One running fake daemon; kills it on drop.
struct Daemon {
    child: std::process::Child,
    socket: PathBuf,
}

impl Daemon {
    fn start(tag: &str) -> Self {
        let socket = socket_path(tag);
        let _ = std::fs::remove_file(&socket);
        let child = Command::new(BLENG_DESKTOP)
            .args([
                "serve",
                "--backend",
                "fake",
                "--grace-ms",
                "200",
                "--socket",
            ])
            .arg(&socket)
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .expect("spawn bleng-desktop serve");
        if !wait_for_socket(&socket) {
            panic!("the daemon never bound {}", socket.display());
        }
        Self { child, socket }
    }

    fn run(&self, args: &[&str]) -> Output {
        let output = Command::new(BLENG_DESKTOP)
            .args(args)
            .arg("--socket")
            .arg(&self.socket)
            .output()
            .expect("run bleng-desktop");
        assert!(
            output.status.success(),
            "bleng-desktop {args:?} failed: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        output
    }
}

impl Drop for Daemon {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
        let _ = std::fs::remove_file(&self.socket);
    }
}

#[test]
fn gatt_and_read_resolve_a_peer_by_name() {
    let daemon = Daemon::start("gatt");
    let gatt = daemon.run(&["gatt", "--name", "FakePeripheral"]);
    let tree = String::from_utf8_lossy(&gatt.stdout);
    assert!(tree.contains("peer: "), "{tree}");
    assert!(tree.contains("connection: "), "{tree}");
    assert!(tree.contains("gatt session: "), "{tree}");
    // The fake's 16-bit UUIDs are expanded in the discovered database.
    assert!(
        tree.contains("0000fff0-0000-1000-8000-00805f9b34fb"),
        "{tree}"
    );
    assert!(
        tree.contains("0000fff1-0000-1000-8000-00805f9b34fb"),
        "{tree}"
    );
    assert!(
        tree.contains("[read write write-without-response notify indicate]"),
        "{tree}"
    );

    // The short form resolves against the 128-bit database.
    let read = daemon.run(&["read", "--name", "FakePeripheral", "fff1"]);
    let value = String::from_utf8_lossy(&read.stdout);
    assert!(value.contains("characteristic: fff1"), "{value}");
    assert!(value.contains("value: "), "{value}");

    let json = daemon.run(&["read", "--name", "FakePeripheral", "fff1", "--json"]);
    let document = String::from_utf8_lossy(&json.stdout);
    assert!(document.contains("\"characteristic\":"), "{document}");
    assert!(document.contains("\"hex\":"), "{document}");
}

#[test]
fn subscribe_prints_the_peers_notification_and_exits() {
    let daemon = Daemon::start("subscribe");
    let output = daemon.run(&[
        "subscribe",
        "--name",
        "FakePeripheral",
        "fff1",
        "--count",
        "1",
        "--timeout",
        "10",
    ]);
    let text = String::from_utf8_lossy(&output.stdout);
    assert!(text.contains("subscribed: "), "{text}");
    // The fake emits the fixed payload "notify" when a peer subscribes.
    assert!(text.contains("notify"), "{text}");
}

#[test]
fn descriptors_rssi_mtu_priority_cache_and_bonds() {
    let daemon = Daemon::start("facts");

    // The fake device owns one managed CCC descriptor on `fff1`.
    let read = daemon.run(&[
        "descriptor",
        "read",
        "--name",
        "FakePeripheral",
        "fff1",
        "2902",
    ]);
    let text = String::from_utf8_lossy(&read.stdout);
    assert!(text.contains("descriptor: 2902"), "{text}");
    assert!(text.contains("value: "), "{text}");

    let write = daemon.run(&[
        "descriptor",
        "write",
        "--name",
        "FakePeripheral",
        "fff1",
        "2902",
        "0100",
        "--hex",
    ]);
    let text = String::from_utf8_lossy(&write.stdout);
    assert!(text.contains("wrote descriptor 2902"), "{text}");
    assert!(text.contains("01 00"), "{text}");

    let rssi = daemon.run(&["rssi", "--name", "FakePeripheral"]);
    let text = String::from_utf8_lossy(&rssi.stdout);
    assert!(text.contains("rssi: -50 dBm"), "{text}");

    let mtu = daemon.run(&["mtu", "--name", "FakePeripheral"]);
    let text = String::from_utf8_lossy(&mtu.stdout);
    assert!(text.contains("mtu: 517 (write 514/514)"), "{text}");

    let requested = daemon.run(&["mtu", "--name", "FakePeripheral", "--request", "100"]);
    let text = String::from_utf8_lossy(&requested.stdout);
    assert!(text.contains("mtu: 100 (write 97/97)"), "{text}");

    let priority = daemon.run(&["priority", "--name", "FakePeripheral", "high"]);
    let text = String::from_utf8_lossy(&priority.stdout);
    assert!(text.contains("priority accepted: high"), "{text}");

    let cache = daemon.run(&["refresh-cache", "--name", "FakePeripheral"]);
    let text = String::from_utf8_lossy(&cache.stdout);
    assert!(text.contains("gatt cache refresh requested"), "{text}");

    let bond = daemon.run(&["bond", "--name", "FakePeripheral", "--json"]);
    let text = String::from_utf8_lossy(&bond.stdout);
    assert!(text.contains("\"state\":\"bonded\""), "{text}");

    let unbond = daemon.run(&["unbond", "--name", "FakePeripheral", "--json"]);
    let text = String::from_utf8_lossy(&unbond.stdout);
    assert!(text.contains("\"state\":\"none\""), "{text}");
}

#[test]
fn inventory_and_adapter_need_no_peer() {
    let daemon = Daemon::start("inventory");
    let devices = daemon.run(&["devices", "connected"]);
    let text = String::from_utf8_lossy(&devices.stdout);
    assert!(text.contains("no connected devices"), "{text}");

    let adapter = daemon.run(&["adapter"]);
    let snapshot = String::from_utf8_lossy(&adapter.stdout);
    assert!(snapshot.contains("adapter: poweredOn"), "{snapshot}");
    assert!(snapshot.contains("platform: test"), "{snapshot}");
}

/// `serve --verbose` is the diagnostic surface for a real desktop problem: one compact line
/// per lifecycle fact on stderr, never a payload. The point of the test is that the facts a
/// person needs (who attached, what scan started, what link came and went) are actually there.
#[test]
fn verbose_serve_logs_lifecycle_facts_on_stderr() {
    let socket = socket_path("verbose");
    let log_path = PathBuf::from("/tmp").join(format!("bleng-verbose-{}.log", std::process::id()));
    let _ = std::fs::remove_file(&log_path);
    let log = std::fs::File::create(&log_path).expect("log file");
    let mut child = Command::new(BLENG_DESKTOP)
        .args([
            "serve",
            "--backend",
            "fake",
            "--grace-ms",
            "200",
            "--verbose",
            "--socket",
        ])
        .arg(&socket)
        .stdout(Stdio::null())
        .stderr(Stdio::from(log))
        .spawn()
        .expect("spawn bleng-desktop serve");
    if !wait_for_socket(&socket) {
        let _ = child.kill();
        let _ = child.wait();
        panic!("the daemon never bound {}", socket.display());
    }
    let output = Command::new(BLENG_DESKTOP)
        .args(["gatt", "--name", "FakePeripheral", "--socket"])
        .arg(&socket)
        .output()
        .expect("run bleng-desktop gatt");
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let _ = child.kill();
    let _ = child.wait();
    let _ = std::fs::remove_file(&socket);

    let text = std::fs::read_to_string(&log_path).expect("read the daemon log");
    let _ = std::fs::remove_file(&log_path);
    for expected in [
        "daemon.start backend=fake",
        "client.hello",
        "scan.start",
        "scan.stop",
        "connect ",
        "disconnect ",
    ] {
        assert!(text.contains(expected), "missing {expected:?} in:\n{text}");
    }
    // No payloads: the log must never carry a value or a peer address.
    assert!(!text.contains("value="), "{text}");
}

#[test]
fn discover_forwards_scan_filters_to_the_daemon() {
    let daemon = Daemon::start("discover");

    // A matching service filter still reports the fake peer.
    let matched = daemon.run(&["discover", "--service", "fff0", "--timeout", "1"]);
    let text = String::from_utf8_lossy(&matched.stdout);
    assert!(text.contains("FakePeripheral"), "{text}");
    assert!(text.contains("scan finished: 1 advertisement(s)"), "{text}");

    // A service the peer does not advertise is excluded by the radio, not by the
    // client: the run reports nothing at all.
    let filtered = daemon.run(&["discover", "--service", "1815", "--timeout", "1"]);
    let text = String::from_utf8_lossy(&filtered.stdout);
    assert!(!text.contains("FakePeripheral"), "{text}");
    assert!(text.contains("scan finished: 0 advertisement(s)"), "{text}");

    // `--json` is one object per advertisement, with ids as the protocol's decimal strings.
    let json = daemon.run(&[
        "discover",
        "--name-prefix",
        "Fake",
        "--timeout",
        "1",
        "--json",
    ]);
    let document = String::from_utf8_lossy(&json.stdout);
    assert!(document.contains("\"peripheral\":\""), "{document}");
    assert!(
        document.contains("\"name\":\"FakePeripheral\""),
        "{document}"
    );
}

#[test]
fn discover_refuses_an_unusable_filter_before_scanning() {
    let daemon = Daemon::start("discover-usage");
    let output = Command::new(BLENG_DESKTOP)
        .args(["discover", "--service", "not-a-uuid"])
        .arg("--socket")
        .arg(&daemon.socket)
        .output()
        .expect("run bleng-desktop");
    assert_eq!(
        output.status.code(),
        Some(2),
        "a usage error must exit 2: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(
        String::from_utf8_lossy(&output.stderr).contains("not a valid Bluetooth UUID"),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
}

#[test]
fn scan_json_matches_discover_json_wire_shape() {
    let output = Command::new(BLENG_DESKTOP)
        .args(["scan", "--backend", "fake", "--timeout", "1", "--json"])
        .output()
        .expect("run bleng-desktop scan --json");
    assert!(
        output.status.success(),
        "scan --json failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    let stdout = String::from_utf8_lossy(&output.stdout);
    let first_line = stdout.lines().next().expect("at least one advertisement");
    let value: serde_json::Value = serde_json::from_str(first_line).expect("valid json line");
    assert!(
        value.get("peripheral").is_some_and(|v| v.is_string()),
        "peripheral must be a decimal string: {first_line}"
    );
    assert_eq!(
        value.get("name").and_then(|v| v.as_str()),
        Some("FakePeripheral"),
        "{first_line}"
    );
}

#[test]
fn serve_handles_sigterm_and_removes_uds_socket() {
    let socket = socket_path("sigterm");
    let _ = std::fs::remove_file(&socket);
    let mut child = Command::new(BLENG_DESKTOP)
        .args(["serve", "--backend", "fake", "--socket"])
        .arg(&socket)
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .expect("spawn bleng-desktop serve");
    assert!(wait_for_socket(&socket), "socket never appeared");

    let kill_status = Command::new("kill")
        .args(["-TERM", &child.id().to_string()])
        .status()
        .expect("send SIGTERM");
    assert!(kill_status.success(), "kill -TERM failed");

    let deadline = Instant::now() + Duration::from_secs(10);
    let exit_status = loop {
        if let Some(status) = child.try_wait().expect("wait child") {
            break status;
        }
        assert!(
            Instant::now() < deadline,
            "bleng-desktop serve did not exit promptly on SIGTERM"
        );
        std::thread::sleep(Duration::from_millis(25));
    };
    assert!(
        exit_status.success(),
        "serve should exit cleanly on SIGTERM, got {exit_status:?}"
    );
    assert!(
        !socket.exists(),
        "serve must unlink its UDS socket on graceful SIGTERM shutdown"
    );
}
