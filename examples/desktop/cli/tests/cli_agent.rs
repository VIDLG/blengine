//! End-to-end checks of `bleng-desktop agent` and the `BLENG_DESKTOP_SOCKET` contract it prints.
//!
//! Every test redirects `HOME` into a temporary directory, so nothing here reads or
//! writes the real `~/Library/LaunchAgents`. The declaration is *written* by these
//! tests and removed again; `launchctl` is never invoked — loading a login item is a
//! human action, and the commands that do it are only printed.

#![cfg(all(unix, target_os = "macos"))]

use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};
use std::time::{Duration, Instant};

const BLENG_DESKTOP: &str = env!("CARGO_BIN_EXE_bleng-desktop");

fn home(tag: &str) -> PathBuf {
    // `/tmp` on purpose: macOS `temp_dir()` lives under `/var/folders/…`, and the agent's
    // socket has to fit in a Unix socket address (104 bytes) once `Library/Application
    // Support/bleng-desktop/desktop.sock` is appended.
    let path = PathBuf::from("/tmp").join(format!("blehub-agent-{tag}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&path);
    std::fs::create_dir_all(&path).expect("create the temporary home");
    path
}

fn agent(home: &Path, args: &[&str]) -> Output {
    Command::new(BLENG_DESKTOP)
        .args(args)
        .env("HOME", home)
        .output()
        .expect("run bleng-desktop agent")
}

fn agent_ok(home: &Path, args: &[&str]) -> String {
    let output = agent(home, args);
    assert!(
        output.status.success(),
        "blehub {args:?} failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8_lossy(&output.stdout).into_owned()
}

fn plist_path(home: &Path) -> PathBuf {
    home.join("Library")
        .join("LaunchAgents")
        .join("dev.blengine.desktop.plist")
}

fn socket_path(home: &Path) -> PathBuf {
    home.join("Library")
        .join("Application Support")
        .join("bleng-desktop")
        .join("desktop.sock")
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

struct Daemon {
    child: std::process::Child,
}

impl Daemon {
    /// Starts a daemon that finds its socket the way `agent install` tells a user to:
    /// `BLENG_DESKTOP_SOCKET`, no `--socket` flag.
    fn start_via_env(home: &Path) -> Self {
        let child = Command::new(BLENG_DESKTOP)
            .args(["serve", "--backend", "fake", "--grace-ms", "200"])
            .env("HOME", home)
            .env("BLENG_DESKTOP_SOCKET", socket_path(home))
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .expect("spawn bleng-desktop serve");
        assert!(
            wait_for_socket(&socket_path(home)),
            "the daemon never bound the socket BLENG_DESKTOP_SOCKET named"
        );
        Self { child }
    }
}

impl Drop for Daemon {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

#[test]
fn install_writes_the_declaration_and_status_keeps_installed_and_answering_apart() {
    let home = home("install");

    let printed = agent_ok(&home, &["agent", "install", "--backend", "fake"]);
    let plist = std::fs::read_to_string(plist_path(&home)).expect("the plist exists");
    assert!(
        plist.contains("<string>dev.blengine.desktop</string>"),
        "{plist}"
    );
    assert!(plist.contains("--backend"), "{plist}");
    assert!(plist.contains("<string>fake</string>"), "{plist}");
    assert!(
        plist.contains(&socket_path(&home).display().to_string()),
        "{plist}"
    );
    // The binary the job will exec is the one that installed it.
    let program = std::fs::canonicalize(BLENG_DESKTOP).expect("resolve the binary");
    assert!(
        plist.contains(&program.display().to_string()),
        "the plist must name {}\n{plist}",
        program.display()
    );

    // The human steps are printed, never executed.
    assert!(
        printed.contains("launchctl bootstrap gui/$(id -u)"),
        "{printed}"
    );
    assert!(printed.contains("not loaded yet"), "{printed}");
    // The export line is the contract: it is exactly how the CLI finds this daemon.
    assert!(
        printed.contains(&format!(
            "export BLENG_DESKTOP_SOCKET=\"{}\"",
            socket_path(&home).display()
        )),
        "{printed}"
    );

    // Installed, but no daemon is answering yet.
    let status = agent_ok(&home, &["agent", "status"]);
    assert!(status.contains("(installed)"), "{status}");
    assert!(status.contains("no daemon answers"), "{status}");

    // Start a daemon the way the export line says, then re-ask.
    let daemon = Daemon::start_via_env(&home);
    let status = agent_ok(&home, &["agent", "status", "--json"]);
    assert!(status.contains("\"installed\":true"), "{status}");
    assert!(status.contains("\"owner\":\"client "), "{status}");
    assert!(status.contains("platform test"), "{status}");
    drop(daemon);

    // Uninstall removes the declaration only; the socket is not touched.
    let removed = agent_ok(&home, &["agent", "uninstall"]);
    assert!(removed.contains("removed"), "{removed}");
    assert!(!plist_path(&home).exists(), "the plist is gone");
    assert!(socket_path(&home).exists(), "the socket file is left alone");

    // Idempotent: nothing to remove is reported, not an error.
    let again = agent_ok(&home, &["agent", "uninstall"]);
    assert!(again.contains("no plist at"), "{again}");

    let _ = std::fs::remove_dir_all(&home);
}

#[test]
fn install_can_target_another_directory_and_reports_the_plan_as_json() {
    let home = home("directory");
    let directory = home.join("elsewhere");

    let output = agent_ok(
        &home,
        &[
            "agent",
            "install",
            "--directory",
            directory.to_str().expect("utf-8 path"),
            "--json",
        ],
    );
    let plist = directory.join("dev.blengine.desktop.plist");
    assert!(plist.exists(), "the plan honours --directory: {output}");
    assert!(output.contains("\"loaded\":false"), "{output}");

    let _ = std::fs::remove_dir_all(&home);
}

#[test]
fn the_written_declaration_is_a_plist_launchd_can_parse() {
    let home = home("plutil");
    agent_ok(&home, &["agent", "install", "--backend", "apple-rust"]);
    let plist = plist_path(&home);

    // `plutil` is the same parser launchd uses: a well-formed-looking file is not enough.
    let lint = Command::new("plutil")
        .arg("-lint")
        .arg(&plist)
        .output()
        .expect("run plutil");
    assert!(
        lint.status.success(),
        "plutil -lint: {}{}",
        String::from_utf8_lossy(&lint.stdout),
        String::from_utf8_lossy(&lint.stderr)
    );

    // Converting to JSON reads the file back through that parser, so these are the
    // values the job would actually get — not the strings this crate hoped to write.
    let dumped = Command::new("plutil")
        .args(["-convert", "json", "-o", "-"])
        .arg(&plist)
        .output()
        .expect("run plutil");
    assert!(dumped.status.success(), "plutil -convert json failed");
    let document: serde_json::Value =
        serde_json::from_slice(&dumped.stdout).expect("plutil emits JSON");
    assert_eq!(document["Label"], "dev.blengine.desktop");
    assert_eq!(document["RunAtLoad"], true);
    assert_eq!(document["KeepAlive"]["SuccessfulExit"], false);
    assert_eq!(document["ProcessType"], "Interactive");
    assert_eq!(
        document["StandardErrorPath"],
        home.join("Library")
            .join("Logs")
            .join("bleng-desktop")
            .join("stderr.log")
            .display()
            .to_string()
    );
    let arguments = document["ProgramArguments"]
        .as_array()
        .expect("ProgramArguments is an array");
    let argument = |index: usize| arguments[index].as_str().expect("a string argument");
    assert_eq!(
        argument(0),
        std::fs::canonicalize(BLENG_DESKTOP)
            .expect("resolve the binary")
            .display()
            .to_string()
    );
    assert_eq!(argument(1), "serve");
    assert_eq!(argument(2), "--backend");
    assert_eq!(argument(3), "apple-rust");
    assert_eq!(argument(4), "--socket");
    assert_eq!(argument(5), socket_path(&home).display().to_string());

    let _ = std::fs::remove_dir_all(&home);
}

#[test]
fn a_second_daemon_on_the_agents_socket_reports_the_live_owner() {
    let home = home("owner");
    let daemon = Daemon::start_via_env(&home);

    let output = Command::new(BLENG_DESKTOP)
        .args(["serve", "--backend", "fake"])
        .env("HOME", &home)
        .env("BLENG_DESKTOP_SOCKET", socket_path(&home))
        .output()
        .expect("run the second daemon");
    assert!(!output.status.success(), "a second owner must fail closed");
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        stderr.contains("already in use by a running `bleng-desktop serve`"),
        "{stderr}"
    );
    assert!(stderr.contains("platform test"), "{stderr}");

    drop(daemon);
    let _ = std::fs::remove_dir_all(&home);
}
