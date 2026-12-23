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

#[cfg(unix)]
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
