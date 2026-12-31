use super::*;
use std::path::Path;

fn plan(home: &str, program: &str, backend: &str) -> AgentPlan {
    AgentPlan::for_home(Path::new(home), PathBuf::from(program), backend.to_owned())
}

#[test]
fn the_declaration_names_one_absolute_program_and_a_pinned_socket() {
    let plan = plan("/Users/anna", "/opt/bleng-desktop/bleng-desktop", "apple");
    let plist = plan.plist();

    assert_eq!(
        plan.plist_path,
        Path::new("/Users/anna/Library/LaunchAgents/dev.blengine.desktop.plist")
    );
    // The job execs exactly the binary recorded at install time, with an explicit
    // backend and socket: launchd has no shell, PATH or working directory to inherit.
    for expected in [
        "<string>dev.blengine.desktop</string>",
        "<string>/opt/bleng-desktop/bleng-desktop</string>",
        "<string>serve</string>",
        "<string>--backend</string>",
        "<string>apple</string>",
        "<string>--socket</string>",
        "<string>/Users/anna/Library/Application Support/bleng-desktop/desktop.sock</string>",
        "<key>RunAtLoad</key>",
    ] {
        assert!(
            plist.contains(expected),
            "missing {expected:?} in:\n{plist}"
        );
    }
    assert!(plist.starts_with("<?xml version=\"1.0\" encoding=\"UTF-8\"?>"));
    assert!(plist.trim_end().ends_with("</plist>"));
}

#[test]
fn a_crash_restarts_the_daemon_but_a_clean_exit_does_not() {
    let plist = plan("/Users/anna", "/usr/local/bin/bleng-desktop", "fake").plist();
    assert!(plist.contains(
        "<key>KeepAlive</key>\n  <dict>\n    <key>SuccessfulExit</key>\n    <false/>\n  </dict>"
    ));
    // Bluetooth callbacks must not be throttled as background work.
    assert!(plist.contains("<key>ProcessType</key>\n  <string>Interactive</string>"));
    // launchd has no terminal, so both streams go to files under the user's Library.
    assert!(plist.contains("<string>/Users/anna/Library/Logs/bleng-desktop/stdout.log</string>"));
    assert!(plist.contains("<string>/Users/anna/Library/Logs/bleng-desktop/stderr.log</string>"));
}

#[test]
fn xml_is_escaped_so_a_quotable_home_directory_still_parses() {
    let plist = plan("/Users/a&b<weird>", "/opt/a&b/bleng-desktop", "fake").plist();
    assert!(!plist.contains("<weird>"), "{plist}");
    assert!(plist.contains("/Users/a&amp;b&lt;weird&gt;/Library/Logs/bleng-desktop/stderr.log"));
}

#[test]
fn the_socket_and_logs_live_under_the_user_library_not_a_temp_directory() {
    let home = Path::new("/Users/anna");
    assert_eq!(
        socket_path(home),
        Path::new("/Users/anna/Library/Application Support/bleng-desktop/desktop.sock")
    );
    assert_eq!(
        log_path(home, "stderr"),
        Path::new("/Users/anna/Library/Logs/bleng-desktop/stderr.log")
    );
    let commands = plan("/Users/anna", "/opt/bleng-desktop", "fake").human_commands();
    assert!(commands.contains("launchctl bootstrap gui/$(id -u)"));
    assert!(commands.contains("launchctl bootout gui/$(id -u)/dev.blengine.desktop"));
}

#[test]
fn an_unbindable_socket_path_is_refused_at_install_time() {
    let long_home = format!("/Users/{}", "a".repeat(80));
    let plan = plan(&long_home, "/opt/bleng-desktop", "fake");
    let error = plan.write().expect_err("the kernel cannot bind this path");
    assert!(
        error.contains("Unix socket address holds at most"),
        "{error}"
    );
    assert!(error.contains("--socket with a shorter path"), "{error}");
    // Nothing was written: a plist whose job can never start is not a declaration.
    assert!(!plan.plist_path.exists());
}

#[test]
fn writing_creates_the_declaration_and_tightens_the_socket_directory() {
    use std::os::unix::fs::PermissionsExt;

    // `/tmp`, not `temp_dir()`: the socket path must stay under the 104-byte limit.
    let root = PathBuf::from("/tmp").join(format!("bleng-agent-plist-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    let plan = AgentPlan::for_home(
        &root,
        PathBuf::from("/opt/bleng-desktop"),
        "fake".to_owned(),
    );

    plan.write().expect("write the declaration");
    let mode = std::fs::metadata(&plan.plist_path)
        .expect("plist exists")
        .permissions()
        .mode()
        & 0o777;
    assert_eq!(
        mode, 0o644,
        "launchd reads the plist, so it is world-readable"
    );
    let socket_parent = plan.socket.parent().expect("socket parent");
    let mode = std::fs::metadata(socket_parent)
        .expect("socket directory exists")
        .permissions()
        .mode()
        & 0o777;
    assert_eq!(mode, 0o700, "the socket's directory is the access boundary");

    assert!(installed_plist(&plan.plist_path).is_some());
    assert!(remove(&plan.plist_path).expect("remove"));
    assert!(!remove(&plan.plist_path).expect("remove is idempotent"));
    assert!(installed_plist(&plan.plist_path).is_none());

    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn validate_rejects_relative_and_bare_socket_paths() {
    for relative in [
        PathBuf::from("./desktop.sock"),
        PathBuf::from("desktop.sock"),
    ] {
        let mut plan = AgentPlan::for_home(
            Path::new("/tmp/bleng-agent-home"),
            PathBuf::from("/usr/local/bin/bleng-desktop"),
            "fake".to_owned(),
        );
        plan.socket = relative;
        let err = plan
            .validate()
            .expect_err("relative socket path must be rejected before launchd plist generation");
        assert!(err.contains("absolute"), "unexpected error: {err}");
    }
}

#[test]
fn validate_rejects_control_characters_in_socket_path() {
    for bad in [
        "/tmp/bleng\n.sock",
        "/tmp/bleng\r.sock",
        "/tmp/bleng\x7f.sock",
    ] {
        let mut plan = AgentPlan::for_home(
            Path::new("/tmp/bleng-agent-home"),
            PathBuf::from("/usr/local/bin/bleng-desktop"),
            "fake".to_owned(),
        );
        plan.socket = PathBuf::from(bad);
        let err = plan
            .validate()
            .expect_err("control characters in socket path must be rejected");
        assert!(
            err.contains("control characters"),
            "unexpected error: {err}"
        );
    }
}

#[test]
fn write_handles_bare_plist_path_without_failing_on_empty_parent() {
    let root = PathBuf::from("/tmp").join(format!("bleng-agent-bare-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(&root).unwrap();
    let mut plan = AgentPlan::for_home(
        &root,
        PathBuf::from("/opt/bleng-desktop"),
        "fake".to_owned(),
    );
    // Use an empty-parent bare filename relative to a temp working directory? Even simpler:
    // test with an absolute path under root and verify validate()+write() handle bare parents
    // cleanly by temporarily pointing plist_path to a bare name inside a unique file cleaned up.
    let bare_name = format!(".bleng-bare-agent-test-{}.plist", std::process::id());
    plan.plist_path = PathBuf::from(&bare_name);
    let result = plan.write();
    let _ = std::fs::remove_file(&bare_name);
    let _ = std::fs::remove_dir_all(&root);
    result.expect("bare plist_path with empty parent must not fail in create_dir_all(\"\")");
}
