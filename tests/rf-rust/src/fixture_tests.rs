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
fn reader_overflow_drains_child_and_poison_survives_pending_match_and_finish() {
    let child = Command::new("/bin/sh")
        .args([
            "-c",
            r#"
i=0
while [ "$i" -lt 20000 ]; do
  printf '{"event":"ack","op":"burst"}\n'
  i=$((i + 1))
done
"#,
        ])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let mut owner = NrfixOwner::from_child(child, Duration::from_secs(2)).unwrap();
    let deadline = Instant::now() + Duration::from_secs(3);
    while owner.child.try_wait().unwrap().is_none() {
        assert!(Instant::now() < deadline, "child blocked on a full pipe");
        thread::sleep(Duration::from_millis(10));
    }
    owner.pending_events.push_back(FixtureEvent::Finished);
    for result in [owner.next_event(), owner.wait_for(|_| true)] {
        assert!(
            matches!(result, Err(FixtureError::Protocol(ref why)) if why.contains("overflow")),
            "{result:?}"
        );
    }
    assert!(matches!(owner.finish(), Err(FixtureError::Protocol(why)) if why.contains("overflow")));
}

#[test]
fn unmatched_event_overflow_poison_is_not_a_sliding_window() {
    let child = Command::new("/bin/sh")
        .args([
            "-c",
            r#"
while read line; do
  i=0
  while [ "$i" -lt 256 ]; do
    printf '{"event":"ack","op":"other"}\n'
    i=$((i + 1))
  done
  printf '{"event":"ack","op":"expected"}\n'
done
"#,
        ])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let mut owner = NrfixOwner::from_child(child, Duration::from_secs(2)).unwrap();
    let result =
        (0..64).try_for_each(|_| owner.send_and_ack(&FixtureCommand::QueryState {}, "expected"));
    assert!(matches!(result, Err(FixtureError::Protocol(why)) if why.contains("overflow")));
    assert!(matches!(owner.next_event(), Err(FixtureError::Protocol(_))));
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

#[test]
fn send_and_ack_skips_stale_unread_ack_and_waits_for_fresh_reply() {
    // Emit a stale `ack` for `publish` before reading stdin, then only emit a fresh `ack`
    // after receiving the new command line (followed by clean finish).
    let script = concat!(
        r#"printf '{"event":"ack","op":"publish"}\n'"#,
        "\n",
        "read _cmd\n",
        r#"printf '{"event":"peer-connected","timestamp_us":2,"conn_id":1,"generation":1,"peer_hex":"001122334455","mtu":247,"conn_interval_1250us":12}\n'"#,
        "\n",
        r#"printf '{"event":"ack","op":"publish"}\n'"#,
        "\n",
        "read _finish\n",
        r#"printf '{"event":"finished"}\n'"#,
        "\n",
        r#"printf '{"mode":0,"active_connections":0,"active_fault_rules":0,"active_burst_id":0,"resyncs":0}\n'"#,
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
    // Give the stale ack time to arrive in the reader channel before sending.
    thread::sleep(Duration::from_millis(50));
    owner
        .send_and_ack(
            &FixtureCommand::Publish {
                conn_id: 1,
                role: Some("updates".to_owned()),
                handle: None,
                mode: "notify".to_owned(),
                value_hex: "01".to_owned(),
            },
            "publish",
        )
        .expect("fresh ack must be received");
    // Because send_and_ack waited past the stale ack, the PeerConnected emitted after `_cmd`
    // must now be buffered in `pending_events`.
    let conn = owner.wait_connected().expect("peer-connected buffered");
    assert_eq!(conn, 1);
    let summary = owner.finish().expect("clean close must succeed");
    assert_eq!(summary["mode"], 0);
}

#[test]
fn finish_rejects_dirty_closing_inspection() {
    let script = concat!(
        "read _finish\n",
        r#"printf '{"event":"finished"}\n'"#,
        "\n",
        r#"printf '{"mode":1,"active_connections":0,"active_fault_rules":0,"resyncs":0}\n'"#,
        "\n",
    );
    let child = Command::new("/bin/sh")
        .args(["-c", script])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .expect("spawn shell stub");
    let owner = NrfixOwner::from_child(child, Duration::from_secs(2)).expect("wrap child");
    let err = owner
        .finish()
        .expect_err("non-idle mode=1 must fail closed");
    assert!(matches!(err, FixtureError::Protocol(_)), "{err:?}");
}

#[test]
fn finish_rejects_malformed_json_before_summary() {
    let script = concat!(
        "read _finish\n",
        "printf 'not-json\\n'\n",
        r#"printf '{"event":"finished"}\n'"#,
        "\n",
        r#"printf '{"mode":0,"active_connections":0,"active_fault_rules":0,"active_burst_id":0,"resyncs":0}\n'"#,
        "\n",
    );
    let child = Command::new("/bin/sh")
        .args(["-c", script])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .expect("spawn shell stub");
    let owner = NrfixOwner::from_child(child, Duration::from_secs(2)).expect("wrap child");
    let err = owner
        .finish()
        .expect_err("malformed line before finished must fail closed");
    assert!(matches!(err, FixtureError::Json(_)), "{err:?}");
}

#[test]
fn finish_rejects_state_event_masquerading_as_closing_inspection() {
    let script = concat!(
        "read _finish\n",
        r#"printf '{"event":"finished"}\n'"#,
        "\n",
        r#"printf '{"event":"state","generation":1,"database_epoch":1,"mode":0,"active_connections":0,"active_fault_rules":0,"active_burst_id":0,"disconnects":0,"resyncs":0}\n'"#,
        "\n",
    );
    let child = Command::new("/bin/sh")
        .args(["-c", script])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .expect("spawn shell stub");
    let owner = NrfixOwner::from_child(child, Duration::from_secs(2)).expect("wrap child");
    let err = owner
        .finish()
        .expect_err("State event must not satisfy closing WireInspection");
    assert!(matches!(err, FixtureError::Protocol(_)), "{err:?}");
}
