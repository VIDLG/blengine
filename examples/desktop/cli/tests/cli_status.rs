//! End-to-end check of the CLI as a *front end*.
//!
//! These spawn the real `blehub` binary: `blehub status` talks to a `bleng-desktop serve`
//! daemon over its Unix socket, so argument parsing, the client codec and the
//! daemon handshake are all exercised together, across a process boundary.

#![cfg(unix)]

use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

/// Cargo builds the binary and points this at it for integration tests.
const BLENG_DESKTOP: &str = env!("CARGO_BIN_EXE_bleng-desktop");

fn socket_path(tag: &str) -> PathBuf {
    // Short path: macOS `temp_dir()` can exceed the Unix-socket limit.
    PathBuf::from("/tmp").join(format!("blehub-it-{tag}-{}.sock", std::process::id()))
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

#[test]
fn status_reports_a_running_daemon() {
    let socket = socket_path("status");
    let _ = std::fs::remove_file(&socket);

    let mut daemon = Command::new(BLENG_DESKTOP)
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
        let _ = daemon.kill();
        let _ = daemon.wait();
        panic!("the daemon never bound {}", socket.display());
    }

    let output = Command::new(BLENG_DESKTOP)
        .args(["status", "--socket"])
        .arg(&socket)
        .output()
        .expect("run blehub status");

    let _ = daemon.kill();
    let _ = daemon.wait();
    let _ = std::fs::remove_file(&socket);

    assert!(
        output.status.success(),
        "status failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    let stdout = String::from_utf8_lossy(&output.stdout);
    for expected in [
        "platform: test",
        "adapter: powered_on",
        "contract version: 7",
        "scan: idle",
    ] {
        assert!(
            stdout.contains(expected),
            "missing `{expected}` in:\n{stdout}"
        );
    }
}

#[test]
fn conflicting_carriers_are_a_usage_error() {
    // `--stdio` owns stdin/stdout, so it cannot also bind the browser carrier.
    let output = Command::new(BLENG_DESKTOP)
        .args(["serve", "--stdio", "--http", "127.0.0.1:0"])
        .output()
        .expect("run bleng-desktop serve");
    assert_eq!(
        output.status.code(),
        Some(2),
        "clap usage errors exit 2: {}",
        String::from_utf8_lossy(&output.stderr)
    );
}

#[test]
fn help_lists_every_command() {
    let output = Command::new(BLENG_DESKTOP)
        .arg("--help")
        .output()
        .expect("run blehub --help");
    assert!(output.status.success());
    let stdout = String::from_utf8_lossy(&output.stdout);
    for expected in ["serve", "status", "scan", "doctor"] {
        assert!(stdout.contains(expected), "help is missing `{expected}`");
    }
}
