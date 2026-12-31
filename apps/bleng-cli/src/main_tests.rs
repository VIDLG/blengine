use super::*;

#[test]
fn scan_args_validates_scan_options_as_usage_error() {
    let args = ScanArgs {
        backend: BackendChoice::parse("fake").expect("fake backend choice"),
        timeout: DEFAULT_SCAN_SECS,
        service: None,
        name_prefix: Some(String::new()),
        json: false,
    };
    let error = args
        .scan_options()
        .expect_err("empty name prefix must be rejected as usage error");
    assert!(
        matches!(error, CliError::Usage(_)),
        "expected CliError::Usage, got {error:?}"
    );
}

#[test]
fn resolve_http_options_skips_default_socket_token_file_when_no_socket_set() {
    let socket = PathBuf::from("/tmp/bleng-primary.sock");
    let addr: std::net::SocketAddr = "127.0.0.1:7654".parse().unwrap();

    let with_socket = ServeArgs {
        backend: BackendChoice::parse("fake").expect("fake backend choice"),
        socket: None,
        no_socket: false,
        http: Some(addr),
        token_file: None,
        stdio: false,
        once: false,
        grace_ms: DEFAULT_GRACE_MS,
        verbose: false,
    };
    assert_eq!(
        resolve_http_options(&with_socket, &socket).and_then(|o| o.token_file),
        Some(PathBuf::from("/tmp/bleng-primary.sock.token")),
    );

    let no_socket = ServeArgs {
        no_socket: true,
        ..with_socket
    };
    assert_eq!(
        resolve_http_options(&no_socket, &socket).and_then(|o| o.token_file),
        None,
    );

    let explicit_token = ServeArgs {
        token_file: Some(PathBuf::from("/tmp/custom.token")),
        ..no_socket
    };
    assert_eq!(
        resolve_http_options(&explicit_token, &socket).and_then(|o| o.token_file),
        Some(PathBuf::from("/tmp/custom.token")),
    );
}

#[cfg(unix)]
#[tokio::test]
async fn unix_cli_validates_missing_peer_and_subscribe_timeout_before_opening_socket() {
    let missing_socket = "/tmp/bleng-nonexistent-preflight-test.sock";

    let gatt_cli = Cli::try_parse_from(["bleng-desktop", "gatt", "--socket", missing_socket])
        .expect("clap parses gatt");
    let Command::Unix(cmd) = gatt_cli.command else {
        panic!("expected unix subcommand");
    };
    let err = unix_cli::run(cmd)
        .await
        .expect_err("missing peer selector must fail pre-flight");
    assert!(
        matches!(err, CliError::Usage(ref msg) if msg.contains("--peripheral")),
        "expected CliError::Usage before socket connect, got {err:?}"
    );

    let sub_cli = Cli::try_parse_from([
        "bleng-desktop",
        "subscribe",
        "--socket",
        missing_socket,
        "--peripheral",
        "1",
        "--timeout",
        "18446744073709551615",
        "fff1",
    ])
    .expect("clap parses subscribe");
    let Command::Unix(cmd) = sub_cli.command else {
        panic!("expected unix subcommand");
    };
    let err = unix_cli::run(cmd)
        .await
        .expect_err("out-of-range --timeout must fail pre-flight");
    assert!(
        matches!(err, CliError::Usage(ref msg) if msg.contains("--timeout")),
        "expected CliError::Usage before socket connect, got {err:?}"
    );

    let scan_cli = Cli::try_parse_from([
        "bleng-desktop",
        "scan",
        "--backend",
        "fake",
        "--timeout",
        "18446744073709551615",
    ])
    .expect("clap parses scan");
    let Command::Scan(scan_args) = scan_cli.command else {
        panic!("expected scan subcommand");
    };
    let err = cmd_scan(scan_args)
        .await
        .expect_err("out-of-range scan --timeout must fail pre-flight");
    assert!(
        matches!(err, CliError::Usage(ref msg) if msg.contains("--timeout")),
        "expected CliError::Usage before backend assembly, got {err:?}"
    );

    let devices_cli = Cli::try_parse_from([
        "bleng-desktop",
        "devices",
        "connected",
        "--socket",
        missing_socket,
        "--service",
        "not-a-uuid",
    ])
    .expect("clap parses devices");
    let Command::Unix(cmd) = devices_cli.command else {
        panic!("expected unix subcommand");
    };
    let err = unix_cli::run(cmd)
        .await
        .expect_err("invalid devices --service must fail pre-flight");
    assert!(
        matches!(err, CliError::Usage(_)),
        "expected CliError::Usage before socket connect, got {err:?}"
    );

    let bad_peer_cli = Cli::try_parse_from([
        "bleng-desktop",
        "gatt",
        "--socket",
        missing_socket,
        "--peripheral",
        "not-an-id",
    ])
    .expect("clap parses gatt");
    let Command::Unix(cmd) = bad_peer_cli.command else {
        panic!("expected unix subcommand");
    };
    let err = unix_cli::run(cmd)
        .await
        .expect_err("non-decimal --peripheral must fail pre-flight");
    assert!(
        matches!(err, CliError::Usage(_)),
        "expected CliError::Usage before socket connect, got {err:?}"
    );

    let bad_mtu_cli = Cli::try_parse_from([
        "bleng-desktop",
        "mtu",
        "--socket",
        missing_socket,
        "--peripheral",
        "1",
        "--request",
        "10",
    ])
    .expect("clap parses mtu");
    let Command::Unix(cmd) = bad_mtu_cli.command else {
        panic!("expected unix subcommand");
    };
    let err = unix_cli::run(cmd)
        .await
        .expect_err("below-minimum MTU request must fail pre-flight");
    assert!(
        matches!(err, CliError::Usage(_)),
        "expected CliError::Usage before socket connect, got {err:?}"
    );

    for bad_pin in ["abc", "12345678901234567"] {
        let bad_bond_cli = Cli::try_parse_from([
            "bleng-desktop",
            "bond",
            "--socket",
            missing_socket,
            "--peripheral",
            "1",
            "--pin",
            bad_pin,
        ])
        .expect("clap parses bond");
        let Command::Unix(cmd) = bad_bond_cli.command else {
            panic!("expected unix subcommand");
        };
        let err = unix_cli::run(cmd)
            .await
            .expect_err("invalid --pin must fail pre-flight");
        assert!(
            matches!(err, CliError::Usage(_)),
            "expected CliError::Usage for pin {bad_pin:?} before socket connect, got {err:?}"
        );
    }

    let oversized_hex = "ab".repeat(bleng_core::MAX_WRITE_VALUE_BYTES + 1);
    let bad_write_cli = Cli::try_parse_from([
        "bleng-desktop",
        "write",
        "--socket",
        missing_socket,
        "--peripheral",
        "1",
        "fff1",
        &oversized_hex,
    ])
    .expect("clap parses write");
    let Command::Unix(cmd) = bad_write_cli.command else {
        panic!("expected unix subcommand");
    };
    let err = unix_cli::run(cmd)
        .await
        .expect_err("oversized write payload must fail pre-flight");
    assert!(
        matches!(err, CliError::Usage(_)),
        "expected CliError::Usage before socket connect, got {err:?}"
    );

    // GATT commands reject invalid UUID selectors pre-flight before opening socket.
    for argv in [
        vec![
            "bleng-desktop",
            "read",
            "--socket",
            missing_socket,
            "--peripheral",
            "1",
            "not-a-uuid",
        ],
        vec![
            "bleng-desktop",
            "read",
            "--socket",
            missing_socket,
            "--peripheral",
            "1",
            "--service",
            "bad-svc",
            "fff1",
        ],
        vec![
            "bleng-desktop",
            "write",
            "--socket",
            missing_socket,
            "--peripheral",
            "1",
            "not-a-uuid",
            "01",
        ],
        vec![
            "bleng-desktop",
            "subscribe",
            "--socket",
            missing_socket,
            "--peripheral",
            "1",
            "not-a-uuid",
        ],
        vec![
            "bleng-desktop",
            "descriptor",
            "read",
            "--socket",
            missing_socket,
            "--peripheral",
            "1",
            "fff1",
            "not-a-desc",
        ],
        vec![
            "bleng-desktop",
            "descriptor",
            "write",
            "--socket",
            missing_socket,
            "--peripheral",
            "1",
            "fff1",
            "not-a-desc",
            "01",
        ],
    ] {
        let cli = Cli::try_parse_from(argv.clone()).expect("clap parses gatt command");
        let Command::Unix(cmd) = cli.command else {
            panic!("expected unix subcommand");
        };
        let err = unix_cli::run(cmd)
            .await
            .expect_err("invalid UUID selector must fail pre-flight");
        assert!(
            matches!(err, CliError::Usage(_)),
            "expected CliError::Usage for {argv:?}, got {err:?}"
        );
    }

    // Empty and over-length --name selectors must fail pre-flight.
    let overlong_name = "a".repeat(bleng_core::MAX_LOCAL_NAME_BYTES + 1);
    for bad_name in ["", overlong_name.as_str()] {
        let cli = Cli::try_parse_from([
            "bleng-desktop",
            "gatt",
            "--socket",
            missing_socket,
            "--name",
            bad_name,
        ])
        .expect("clap parses gatt --name");
        let Command::Unix(cmd) = cli.command else {
            panic!("expected unix subcommand");
        };
        let err = unix_cli::run(cmd)
            .await
            .expect_err("invalid --name must fail pre-flight");
        assert!(
            matches!(err, CliError::Usage(_)),
            "expected CliError::Usage for --name len={}, got {err:?}",
            bad_name.len()
        );
    }

    // `serve` validates --http loopback and carrier presence pre-flight before opening backend.
    for argv in [
        vec!["bleng-desktop", "serve", "--http", "0.0.0.0:7654"],
        vec!["bleng-desktop", "serve", "--no-socket"],
    ] {
        let cli = Cli::try_parse_from(argv.clone()).expect("clap parses serve");
        let Command::Serve(serve_args) = cli.command else {
            panic!("expected serve subcommand");
        };
        let err = cmd_serve(serve_args)
            .await
            .expect_err("invalid serve flags must fail pre-flight");
        assert!(
            matches!(err, CliError::Usage(_)),
            "expected CliError::Usage for {argv:?}, got {err:?}"
        );
    }
}
