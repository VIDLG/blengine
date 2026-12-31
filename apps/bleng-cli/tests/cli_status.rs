//! Process-boundary diagnostics: `doctor` opens the fake locally and `status` talks
//! to a running fake daemon over its Unix socket.

#![cfg(unix)]

use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};
use std::time::{Duration, Instant};

use serde_json::{Value, json};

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

fn diagnostic(output: &Output) -> Value {
    assert!(
        output.status.success(),
        "diagnostic failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    serde_json::from_slice(&output.stdout).expect("exactly one JSON document on stdout")
}

fn fake_adapter() -> Value {
    json!({
        "state": "poweredOn",
        "scanAuthorization": "authorized",
        "connectionAuthorization": "authorized",
    })
}

#[test]
fn doctor_reports_the_fake_adapter_and_checked_cleanup() {
    let mut doctor = Command::new(BLENG_DESKTOP);
    doctor.args(["doctor", "--backend", "fake"]);
    let human = doctor.output().expect("run bleng-desktop doctor");
    assert!(human.status.success());
    let stdout = String::from_utf8_lossy(&human.stdout);
    for expected in [
        "backend: fake",
        "adapter state: PoweredOn",
        "adapter name:",
        "cleanup:",
    ] {
        assert!(
            stdout.contains(expected),
            "missing `{expected}` in:\n{stdout}"
        );
    }

    let output = doctor.arg("--json").output().expect("run doctor --json");
    assert_eq!(
        diagnostic(&output),
        json!({
            "backend": "fake",
            "platform": "test",
            "contractVersion": bleng_core::BLENG_CONTRACT_VERSION,
            "adapter": fake_adapter(),
            "cleanup": {"callbacks": 0, "connections": 0, "pending_io": 0, "peripherals": 0},
        })
    );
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

    let mut status = Command::new(BLENG_DESKTOP);
    status.args(["status", "--socket"]).arg(&socket);
    let output = status.output().expect("run bleng-desktop status");
    let json = status.arg("--json").output().expect("run status --json");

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
        "backend: fake",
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
    assert_eq!(
        diagnostic(&json),
        json!({
            "backend": "fake",
            "platform": "test",
            "contractVersion": bleng_core::BLENG_CONTRACT_VERSION,
            "adapter": fake_adapter(),
            "scanActive": false,
        })
    );
}

#[test]
fn status_json_requires_a_running_daemon() {
    let output = Command::new(BLENG_DESKTOP)
        .args(["status", "--json", "--socket"])
        .arg(socket_path("missing"))
        .output()
        .expect("run status without a daemon");
    assert_eq!(output.status.code(), Some(1));
    assert!(output.stdout.is_empty());
    assert!(!output.stderr.is_empty());
}

#[tokio::test]
async fn status_json_does_not_echo_an_unexpected_frame_on_stderr() {
    use bleng_server::frame::ServerCodec;
    use bleng_wire::{ClientRequest, ServerFrame};
    use futures_util::{SinkExt, StreamExt};
    use tokio::net::UnixListener;
    use tokio_util::codec::Framed;

    let socket = socket_path("unexpected");
    let listener = UnixListener::bind(&socket).unwrap();
    let mut status = Command::new(BLENG_DESKTOP);
    status.args(["status", "--json", "--socket"]).arg(&socket);
    let client = tokio::task::spawn_blocking(move || status.output().unwrap());
    let session = "123456789";
    tokio::time::timeout(Duration::from_secs(10), async {
        let (stream, _) = listener.accept().await.unwrap();
        let mut frames = Framed::new(stream, ServerCodec::new());
        assert!(matches!(
            frames.next().await,
            Some(Ok(ClientRequest::Hello { .. }))
        ));
        frames
            .send(ServerFrame::ScanStarted {
                session: session.into(),
            })
            .await
            .unwrap();
    })
    .await
    .expect("status handshake");
    let output = client.await.unwrap();
    let _ = std::fs::remove_file(&socket);
    assert_eq!(output.status.code(), Some(1));
    assert!(output.stdout.is_empty());
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(!stderr.is_empty() && !stderr.contains(session), "{stderr}");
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
    for expected in ["serve", "status", "scan", "doctor", "mcp"] {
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
