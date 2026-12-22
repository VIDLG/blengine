use super::*;

#[test]
fn next_event_timeout_returns_bounded_timeout_without_hanging() {
    let child = Command::new("/bin/sh")
        .args(["-c", "read _line"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .expect("spawn shell stub");
    let mut owner = NrfixOwner::from_child(child, Duration::from_millis(80)).expect("wrap child");
    let started = Instant::now();
    let err = owner.next_event().expect_err("silent child must time out");
    assert!(matches!(err, FixtureError::Timeout(_)));
    assert!(started.elapsed() < Duration::from_secs(2));
}

#[test]
fn drop_drains_large_stdout_burst_and_exits_cleanly_without_deadlock() {
    // Emit ~128 KiB (> macOS 16–64 KiB pipe buffer) on stdout, then wait for stdin finish and exit.
    let script = r#"
i=0
while [ $i -lt 2000 ]; do
  printf '{"event":"ack","op":"burst-%04d","pad":"0123456789abcdef0123456789abcdef"}\n' "$i"
  i=$((i + 1))
done
read _finish
printf '{"event":"finished"}\n'
"#;
    let child = Command::new("/bin/sh")
        .args(["-c", script])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .expect("spawn burst shell stub");
    let owner = NrfixOwner::from_child(child, Duration::from_secs(5)).expect("wrap child");
    // Give the child a moment to emit past the OS pipe buffer without the test reading any events.
    thread::sleep(Duration::from_millis(100));
    let started = Instant::now();
    drop(owner);
    // Clean finish via stdin should complete well under the 3s kill fallback.
    assert!(
        started.elapsed() < Duration::from_millis(1500),
        "drop stalled for {:?}",
        started.elapsed()
    );
}

#[test]
fn wait_for_buffers_unmatched_events_for_subsequent_waiters() {
    let script = concat!(
        r#"printf '{"event":"link-updated","timestamp_us":1,"conn_id":1,"generation":1,"mtu":247,"conn_interval_1250us":12,"tx_phy":"2m","rx_phy":"2m"}\n'"#,
        "\n",
        r#"printf '{"event":"ack","op":"configure-link"}\n'"#,
        "\n",
        "read _finish\n",
        r#"printf '{"event":"finished"}\n'"#,
        "\n",
    );
    let child = Command::new("/bin/sh")
        .args(["-c", script])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .expect("spawn shell stub");
    let mut owner = NrfixOwner::from_child(child, Duration::from_secs(2)).expect("wrap child");
    owner
        .wait_for(|e| matches!(e, FixtureEvent::Ack { op } if op == "configure-link"))
        .expect("ack should match");
    let evt = owner
        .wait_for(|e| matches!(e, FixtureEvent::LinkUpdated { tx_phy, .. } if tx_phy == "2m"))
        .expect("buffered LinkUpdated must still be observable");
    assert!(matches!(evt, FixtureEvent::LinkUpdated { mtu: 247, .. }));
}

#[test]
fn parse_local_toml_device_supports_single_quotes_and_hash_inside_quotes() {
    let sample = r#"
[peripheral_nrf52840.devices.dk_a]
port = '/dev/cu.usbmodem#1' # inline comment
probe_serial = "0010#5025" # another comment
profile = 'profiles/a#1.json'
"#;
    let (port, serial, profile) = parse_local_toml_device(sample, "dk_a");
    assert_eq!(port.as_deref(), Some("/dev/cu.usbmodem#1"));
    assert_eq!(serial.as_deref(), Some("0010#5025"));
    assert_eq!(profile.as_deref(), Some("profiles/a#1.json"));
}
