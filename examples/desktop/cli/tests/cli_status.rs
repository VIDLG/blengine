//! End-to-end check of the CLI as a *front end*.
//!
//! These spawn the real `bleng-desktop` binary: `bleng-desktop status` talks to a `bleng-desktop serve`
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
    PathBuf::from("/tmp").join(format!("bleng-it-{tag}-{}.sock", std::process::id()))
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
        .expect("run bleng-desktop status");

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
        "adapter: poweredOn",
        "contract version: 9",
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
        .expect("run bleng-desktop --help");
    assert!(output.status.success());
    let stdout = String::from_utf8_lossy(&output.stdout);
    for expected in ["serve", "status", "scan", "doctor"] {
        assert!(stdout.contains(expected), "help is missing `{expected}`");
    }
}

#[test]
fn serve_shuts_down_cleanly_on_sigterm_and_unlinks_socket() {
    use std::ffi::c_int;

    unsafe extern "C" {
        fn kill(pid: c_int, sig: c_int) -> c_int;
    }

    const SIGTERM: c_int = 15;
    let socket = socket_path("sigterm");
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

    // Give the daemon a brief moment after bind to enter the select loop and arm signal handlers.
    let probe = Command::new(BLENG_DESKTOP)
        .args(["status", "--socket"])
        .arg(&socket)
        .output()
        .expect("probe running daemon");
    assert!(
        probe.status.success(),
        "daemon not ready before SIGTERM: {}",
        String::from_utf8_lossy(&probe.stderr)
    );

    let rc = unsafe { kill(daemon.id() as c_int, SIGTERM) };
    assert_eq!(rc, 0, "sending SIGTERM must succeed");

    let deadline = Instant::now() + Duration::from_secs(5);
    let status = loop {
        if let Some(status) = daemon.try_wait().expect("try_wait daemon") {
            break status;
        }
        if Instant::now() >= deadline {
            let _ = daemon.kill();
            let _ = daemon.wait();
            let _ = std::fs::remove_file(&socket);
            panic!("daemon did not exit promptly on SIGTERM");
        }
        std::thread::sleep(Duration::from_millis(20));
    };

    assert!(
        status.success(),
        "daemon should exit cleanly on SIGTERM, got {status:?}"
    );
    assert!(
        !socket.exists(),
        "daemon must unlink its Unix socket on clean SIGTERM shutdown"
    );
}
