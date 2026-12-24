use super::*;

#[tokio::test]
async fn orphan_survives_rejected_cancel_and_repeated_wait_timeouts() {
    let backend = ControllableFakeBackend::new();
    let daemon = Daemon::new(
        OwnerSource::backend(backend.clone(), "fake"),
        ServeOptions::default(),
    )
    .await
    .unwrap();
    backend.arm_hold_connect(false);
    let operation = daemon.bleng.begin_connect(1.into()).unwrap();
    tokio::time::timeout(Duration::from_secs(2), backend.wait_for_connect())
        .await
        .unwrap();
    assert!(matches!(operation.wait(10).await, Err(BlengError::Timeout)));
    let rejected = backend.reject_next_cancel();
    let mut recovery = Box::pin(daemon.settle_orphan(&operation, 10));
    // Let multiple short waits expire while retaining the one recovery future.
    assert!(
        tokio::time::timeout(Duration::from_millis(100), &mut recovery)
            .await
            .is_err()
    );
    assert_eq!(
        tokio::time::timeout(Duration::from_secs(2), rejected)
            .await
            .unwrap()
            .unwrap(),
        operation.command_id()
    );
    backend.release_connect();
    let link = tokio::time::timeout(Duration::from_secs(2), recovery)
        .await
        .unwrap()
        .expect("late resource");
    daemon
        .bleng
        .begin_disconnect(link)
        .unwrap()
        .wait(2000)
        .await
        .unwrap();
    daemon.shutdown_host().await.unwrap();
}

#[tokio::test]
async fn orphan_wait_exits_at_owner_retirement_without_a_command_terminal() {
    let backend = ControllableFakeBackend::new();
    let daemon = Daemon::new(
        OwnerSource::backend(backend.clone(), "fake"),
        ServeOptions::default(),
    )
    .await
    .unwrap();
    backend.arm_hold_connect(true);
    let operation = daemon.bleng.begin_connect(1.into()).unwrap();
    tokio::time::timeout(Duration::from_secs(2), backend.wait_for_connect())
        .await
        .unwrap();
    let mut recovery = Box::pin(daemon.settle_orphan(&operation, OPERATION_TIMEOUT_MS));
    assert!(futures_util::poll!(&mut recovery).is_pending());
    daemon.begin_shutdown();
    assert!(
        tokio::time::timeout(Duration::from_secs(2), recovery)
            .await
            .unwrap()
            .is_none()
    );
    tokio::time::timeout(Duration::from_secs(2), daemon.shutdown_host())
        .await
        .unwrap()
        .unwrap();
}

#[tokio::test]
async fn timed_out_auto_connect_reaps_late_success_after_rejected_cancel() {
    let backend = ControllableFakeBackend::new();
    let daemon = Daemon::new(
        OwnerSource::backend(backend.clone(), "fake"),
        ServeOptions::default(),
    )
    .await
    .unwrap();
    let (stream, server) = UnixStream::pair().unwrap();
    let task = tokio::spawn(Arc::clone(&daemon).serve_stream(server));
    let mut client = Conn::from_stream(stream);
    let owner = hello_client_id(&client.hello(None).await);
    let rejected = backend.reject_next_cancel();
    client
        .send(&ClientRequest::Connect {
            request_id: Some("late".into()),
            peripheral: "1".into(),
            auto_connect: true,
            timeout_ms: Some(100),
        })
        .await;
    tokio::time::timeout(Duration::from_secs(2), backend.wait_for_auto_connect())
        .await
        .unwrap();
    let cmd = backend.parked_auto_connects.lock().unwrap()[0];
    assert!(
        matches!(client.recv().await, ServerFrame::Error { request_id: Some(id), failure, .. } if id == "late" && failure.code == "bleng.timeout")
    );
    assert_eq!(
        tokio::time::timeout(Duration::from_secs(2), rejected)
            .await
            .unwrap()
            .unwrap(),
        cmd.command_id
    );
    let teardown = backend.hold_next_disconnect();
    backend.release_next_auto_connect();
    let disconnect = tokio::time::timeout(Duration::from_secs(2), teardown)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(disconnect.connection_id, cmd.connection_id);
    backend
        .inner
        .dispatch(bleng_core::BleCommand::Disconnect(disconnect))
        .unwrap();
    client.send(&ClientRequest::Status).await;
    assert!(
        matches!(client.recv().await, ServerFrame::Hello { connections, client_id, .. } if connections.is_empty() && client_id == owner)
    );
    client.send(&ClientRequest::Quit).await;
    assert_eq!(client.recv().await, ServerFrame::Bye);
    task.await.unwrap().unwrap();
    daemon.shutdown_host().await.unwrap();
}

#[tokio::test]
async fn carrier_shutdown_rejects_nonzero_native_counts() {
    let backend = ControllableFakeBackend::new();
    backend
        .residual_resources
        .lock()
        .unwrap()
        .push(("native_links".into(), 2));
    let socket = socket_path("residual");
    let error = serve_config_with_ready_and_shutdown(
        OwnerSource::backend(backend, "fake"),
        Some(&socket),
        None,
        ServeOptions::default(),
        None,
        |_| {},
        std::future::ready(()),
    )
    .await
    .expect_err("residual resources cannot be a successful shutdown");
    assert!(
        matches!(error, ServeError::Bleng(BlengError::Cleanup { .. })),
        "{error:?}"
    );
    assert!(error.to_string().contains("native_links"));
    assert!(!socket.exists());
}

#[tokio::test]
async fn serve_once_bind_failure_retires_owner_and_reports_both_failures() {
    let backend = ControllableFakeBackend::new();
    *backend.disposal_error.lock().unwrap() = Some(BackendError::BackendCleanup {
        detail: "fixture disposal failed".into(),
        platform_details: None,
    });
    let socket = socket_path("once-bind-failure");
    std::fs::write(&socket, b"existing").unwrap();
    let error = serve_once(OwnerSource::backend(backend.clone(), "fake"), &socket)
        .await
        .unwrap_err();
    let preserved = std::fs::read(&socket).unwrap();
    std::fs::remove_file(&socket).unwrap();
    assert_eq!(preserved, b"existing");
    assert!(
        backend.ingress.lock().unwrap().is_none(),
        "the backend was not disposed"
    );
    assert!(error.to_string().contains("already in use"), "{error:?}");
    assert!(
        error.to_string().contains("fixture disposal failed"),
        "{error:?}"
    );
}

#[tokio::test]
async fn lost_connection_observation_evicts_only_the_owning_lease_and_tears_down() {
    let backend = ControllableFakeBackend::new();
    let daemon = Daemon::new(
        OwnerSource::backend(backend.clone(), "fake"),
        ServeOptions::default(),
    )
    .await
    .unwrap();
    let (tx, _rx) = mpsc::channel(8);
    let (owner, lease_id, _, close) = daemon.open_lease(&tx).unwrap();
    let (other_tx, _other_rx) = mpsc::channel(8);
    let (other, _, _, other_close) = daemon.open_lease(&other_tx).unwrap();
    let handoff = daemon.bleng.begin_connect_lane(1.into(), false).unwrap();
    let link = handoff.operation.wait(2000).await.unwrap();
    daemon.finish_connect(
        &owner,
        lease_id,
        None,
        Some(link.value),
        ServerFrame::Connected {
            connection: link.value.to_string(),
            request_id: None,
        },
    );
    daemon.send_hello(&tx, &owner, lease_id, true).await;
    // Occupy the lane's only pull. The watcher will receive RetainedLaneError::Pending.
    let mut first_pull = Box::pin(handoff.lane.next_end());
    assert!(futures_util::poll!(&mut first_pull).is_pending());
    let teardown = backend.hold_next_disconnect();
    daemon.spawn_connection_watcher(
        owner.clone(),
        lease_id,
        link.value,
        Arc::clone(&handoff.lane),
    );
    tokio::time::timeout(Duration::from_secs(2), close.wait())
        .await
        .expect("unobservable lease should close");
    assert!(!daemon.lock_state().leases.contains_key(&owner));
    assert!(daemon.lock_state().leases.contains_key(&other));
    assert!(!other_close.is_closed());
    let cmd = tokio::time::timeout(Duration::from_secs(2), teardown)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(cmd.connection_id, link);
    backend
        .inner
        .dispatch(bleng_core::BleCommand::Disconnect(cmd))
        .unwrap();
    tokio::time::timeout(Duration::from_secs(2), first_pull)
        .await
        .unwrap()
        .unwrap();
    daemon.shutdown_host().await.unwrap();
}
