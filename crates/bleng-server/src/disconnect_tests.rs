use super::*;
use bleng_core::{
    BleCommand, BleErrorCategory, BleEvent, BleEventError, ConnectionEndReason,
    ConnectionStateResult, DisconnectCommand, EventIngressStatus,
};

struct Client {
    daemon: Arc<Daemon>,
    owner: String,
    lease_id: u64,
    session_token: u64,
    close: Arc<CloseFlag>,
    tx: mpsc::Sender<ServerFrame>,
    slot: OperationSlot,
    hello: bool,
}

impl Client {
    async fn connected(
        backend: &Arc<ControllableFakeBackend>,
    ) -> (Self, mpsc::Receiver<ServerFrame>, String) {
        let daemon = Daemon::new(
            OwnerSource::backend(backend.clone(), "fake"),
            ServeOptions::default(),
        )
        .await
        .unwrap();
        let (tx, mut rx) = mpsc::channel(8);
        let (owner, lease_id, session_token, close) = daemon.open_lease(&tx).unwrap();
        let mut client = Self {
            daemon,
            owner,
            lease_id,
            session_token,
            close,
            tx,
            slot: OperationSlot::new(),
            hello: false,
        };
        let mut session = client.session();
        session
            .dispatch(ClientRequest::Hello {
                protocol_version: PROTOCOL_VERSION,
                client_id: Some("disconnect-owner".into()),
            })
            .await;
        assert!(matches!(rx.try_recv(), Ok(ServerFrame::Hello { .. })));
        session
            .dispatch(ClientRequest::Connect {
                peripheral: "1".into(),
                request_id: None,
                auto_connect: false,
                timeout_ms: None,
            })
            .await;
        let ServerFrame::Connected { connection, .. } = rx.try_recv().unwrap() else {
            panic!("expected connected")
        };
        (client, rx, connection)
    }

    fn session(&mut self) -> SessionContext<'_> {
        SessionContext {
            daemon: &self.daemon,
            slot: &self.slot,
            current: &mut self.owner,
            lease_id: &mut self.lease_id,
            session_token: self.session_token,
            close: &self.close,
            tx: &self.tx,
            hello: &mut self.hello,
        }
    }
}

impl ControllableFakeBackend {
    fn emit_disconnect_event(&self, event: BleEvent) {
        let ingress = self.ingress.lock().unwrap().clone().unwrap();
        assert_eq!(ingress.push(event), EventIngressStatus::Delivered);
    }
}

async fn hold_disconnect(
    backend: &ControllableFakeBackend,
    dispatch: impl Future + Unpin,
) -> DisconnectCommand {
    let command = backend.hold_next_disconnect();
    assert!(futures_util::poll!(dispatch).is_pending());
    tokio::time::timeout(Duration::from_secs(2), command)
        .await
        .unwrap()
        .unwrap()
}

#[tokio::test]
async fn watchdog_end_before_disconnect_failure_reports_both_facts_once() {
    let backend = ControllableFakeBackend::new();
    let (mut client, mut rx, connection) = Client::connected(&backend).await;
    let mut session = client.session();
    let mut disconnect = Box::pin(session.dispatch(ClientRequest::Disconnect {
        connection: connection.clone(),
    }));
    let cmd = hold_disconnect(&backend, &mut disconnect).await;
    let error = BleEventError {
        category: BleErrorCategory::Timeout,
        message: "CoreBluetooth never reported disconnect before the watchdog expired".into(),
        platform_details: None,
    };
    backend.emit_disconnect_event(BleEvent::ConnectionStateChanged {
        command_id: None,
        connection_id: cmd.connection_id,
        result: ConnectionStateResult::Err {
            error: error.clone(),
        },
    });
    backend.emit_disconnect_event(BleEvent::CommandCompleted {
        command_id: cmd.command_id,
        error: Some(error.clone()),
    });
    disconnect.await;
    let mut frames = Vec::new();
    for _ in 0..2 {
        let frame = tokio::time::timeout(Duration::from_secs(2), rx.recv())
            .await
            .unwrap_or_else(|_| panic!("expected host error and connection end, got {frames:?}"));
        frames.push(frame.unwrap());
    }
    assert!(frames.contains(&ServerFrame::ConnectionEnded {
        connection,
        reason: ConnectionEndReason::Requested,
        message: Some(error.to_string()),
    }));
    assert!(frames.contains(&ServerFrame::error(
        ErrorCategory::Host,
        BlengError::Operation { error }.into()
    )));
    session.dispatch(ClientRequest::Status).await;
    assert!(
        matches!(rx.try_recv(), Ok(ServerFrame::Hello { connections, .. }) if connections.is_empty())
    );
    assert!(rx.try_recv().is_err());
    client.daemon.shutdown_host().await.unwrap();
}

#[tokio::test]
async fn successful_disconnect_waits_for_reply_capacity_and_sends_only_disconnected() {
    let backend = ControllableFakeBackend::new();
    let (mut client, mut rx, connection) = Client::connected(&backend).await;
    let daemon = Arc::clone(&client.daemon);
    let owner = client.owner.clone();
    let lease_id = client.lease_id;
    let mut session = client.session();
    for _ in 0..rx.max_capacity() {
        session.dispatch(ClientRequest::Status).await;
    }
    let mut disconnect = Box::pin(session.dispatch(ClientRequest::Disconnect {
        connection: connection.clone(),
    }));
    let cmd = hold_disconnect(&backend, &mut disconnect).await;
    backend.inner.dispatch(BleCommand::Disconnect(cmd)).unwrap();
    // Keep the writer stalled until the link is retired. A watcher attempting a
    // second terminal here would overflow the queue and evict the lease.
    tokio::time::timeout(Duration::from_secs(2), async {
        while daemon.owns_connection(&owner, lease_id, cmd.connection_id.value) {
            assert!(futures_util::poll!(&mut disconnect).is_pending());
            tokio::task::yield_now().await;
        }
    })
    .await
    .expect("connection retired while the writer is stalled");
    for _ in 0..rx.max_capacity() {
        assert!(matches!(rx.try_recv(), Ok(ServerFrame::Hello { .. })));
    }
    assert!(matches!(disconnect.await, Control::Continue));
    assert_eq!(
        rx.try_recv().unwrap(),
        ServerFrame::Disconnected { connection }
    );
    session.dispatch(ClientRequest::Status).await;
    assert!(
        matches!(rx.try_recv(), Ok(ServerFrame::Hello { connections, .. }) if connections.is_empty())
    );
    assert!(rx.try_recv().is_err());
    daemon.shutdown_host().await.unwrap();
}

#[tokio::test]
async fn disconnect_wait_timeout_then_late_success_pushes_the_retained_end() {
    let backend = ControllableFakeBackend::new();
    let (mut client, mut rx, connection) = Client::connected(&backend).await;
    let session = client.session();
    let link = session.connection(&connection).unwrap();
    let mut disconnect = Box::pin(session.disconnect(link, 50));
    let cmd = hold_disconnect(&backend, &mut disconnect).await;
    assert!(
        matches!(disconnect.await, Err(RequestError::Host(failure)) if failure.code == "bleng.timeout")
    );
    assert!(session.connection(&connection).is_ok());
    assert!(rx.try_recv().is_err());

    // A disconnect cannot be cancelled. The real link end can arrive well after our wait.
    backend.inner.dispatch(BleCommand::Disconnect(cmd)).unwrap();
    assert_eq!(
        tokio::time::timeout(Duration::from_secs(2), rx.recv())
            .await
            .unwrap(),
        Some(ServerFrame::ConnectionEnded {
            connection: connection.clone(),
            reason: ConnectionEndReason::Requested,
            message: None,
        })
    );
    assert!(session.connection(&connection).is_err());
    assert!(rx.try_recv().is_err());
    client.daemon.shutdown_host().await.unwrap();
}

#[tokio::test]
async fn eof_during_disconnect_enters_grace_and_delivers_late_end_to_reattached_carrier() {
    let backend = ControllableFakeBackend::new();
    let daemon = Daemon::new(
        OwnerSource::backend(backend.clone(), "fake"),
        ServeOptions::default(),
    )
    .await
    .unwrap();
    let open = || {
        let (client, server) = UnixStream::pair().unwrap();
        (
            Conn::from_stream(client),
            tokio::spawn(Arc::clone(&daemon).serve_stream(server)),
        )
    };
    let (mut client, first) = open();
    let owner = hello_client_id(&client.hello(None).await);
    client
        .send(&ClientRequest::Connect {
            peripheral: "1".into(),
            request_id: None,
            auto_connect: false,
            timeout_ms: None,
        })
        .await;
    let ServerFrame::Connected { connection, .. } = client.recv().await else {
        panic!("expected connected");
    };
    let command = backend.hold_next_disconnect();
    client
        .send(&ClientRequest::Disconnect {
            connection: connection.clone(),
        })
        .await;
    let command = tokio::time::timeout(Duration::from_secs(2), command)
        .await
        .unwrap()
        .unwrap();
    drop(client);
    tokio::time::timeout(Duration::from_secs(2), first)
        .await
        .expect("EOF must not wait for disconnect")
        .unwrap()
        .unwrap();
    assert!(!daemon.lock_state().leases[&owner].connected());

    let (mut resumed, second) = open();
    assert!(
        matches!(resumed.hello(Some(&owner)).await, ServerFrame::Hello { connections, .. } if connections == [connection.clone()])
    );
    backend
        .inner
        .dispatch(BleCommand::Disconnect(command))
        .unwrap();
    assert_eq!(
        resumed.recv().await,
        ServerFrame::ConnectionEnded {
            connection,
            reason: ConnectionEndReason::Requested,
            message: None,
        }
    );
    resumed.send(&ClientRequest::Status).await;
    assert!(
        matches!(resumed.recv().await, ServerFrame::Hello { connections, .. } if connections.is_empty())
    );
    resumed.send(&ClientRequest::Quit).await;
    assert_eq!(resumed.recv().await, ServerFrame::Bye);
    second.await.unwrap().unwrap();
    daemon.shutdown_host().await.unwrap();
}

#[tokio::test]
async fn status_blocked_on_capacity_cannot_restore_an_already_published_end() {
    let backend = ControllableFakeBackend::new();
    let (mut client, mut rx, connection) = Client::connected(&backend).await;
    let daemon = Arc::clone(&client.daemon);
    let mut session = client.session();
    let link = session.connection(&connection).unwrap();
    for _ in 0..rx.max_capacity() {
        session.dispatch(ClientRequest::Status).await;
    }
    let mut status = Box::pin(session.dispatch(ClientRequest::Status));
    assert!(futures_util::poll!(&mut status).is_pending());
    for _ in 0..rx.max_capacity() {
        assert!(matches!(rx.try_recv(), Ok(ServerFrame::Hello { .. })));
    }
    // Deliver the retained end before the blocked status gets another poll.
    daemon
        .bleng
        .begin_disconnect(link)
        .unwrap()
        .wait(2000)
        .await
        .unwrap();
    assert!(matches!(
        tokio::time::timeout(Duration::from_secs(2), rx.recv())
            .await
            .unwrap(),
        Some(ServerFrame::ConnectionEnded { .. })
    ));
    status.await;
    assert!(
        matches!(rx.try_recv(), Ok(ServerFrame::Hello { connections, .. }) if connections.is_empty())
    );
    daemon.shutdown_host().await.unwrap();
}

#[tokio::test]
async fn dropped_disconnect_wait_allows_the_same_lease_to_receive_the_end_after_reattach() {
    let backend = ControllableFakeBackend::new();
    let (mut client, mut rx, connection) = Client::connected(&backend).await;
    let cmd = {
        let mut session = client.session();
        let mut disconnect = Box::pin(session.dispatch(ClientRequest::Disconnect {
            connection: connection.clone(),
        }));
        hold_disconnect(&backend, &mut disconnect).await
    };
    let daemon = &client.daemon;
    daemon.begin_grace(&client.owner, client.lease_id, client.session_token);
    let (tx, mut resumed) = mpsc::channel(8);
    let (mut owner, temporary, token, close) = daemon.open_lease(&tx).unwrap();
    let lease_id = daemon
        .reattach(&mut owner, temporary, token, &close, &tx, &client.owner)
        .unwrap();
    assert_eq!(lease_id, client.lease_id);
    daemon.send_hello(&tx, &owner, lease_id, true).await;
    assert!(
        matches!(resumed.try_recv(), Ok(ServerFrame::Hello { connections, .. }) if connections == [connection.clone()])
    );
    backend.inner.dispatch(BleCommand::Disconnect(cmd)).unwrap();
    assert_eq!(
        tokio::time::timeout(Duration::from_secs(2), resumed.recv())
            .await
            .unwrap(),
        Some(ServerFrame::ConnectionEnded {
            connection,
            reason: ConnectionEndReason::Requested,
            message: None,
        })
    );
    assert!(rx.try_recv().is_err());
    assert!(resumed.try_recv().is_err());
    assert!(!daemon.owns_connection(&owner, lease_id, cmd.connection_id.value));
    daemon.shutdown_host().await.unwrap();
}

#[tokio::test]
async fn disconnect_completion_after_eviction_cannot_reach_a_reused_client_id() {
    let backend = ControllableFakeBackend::new();
    let (mut client, mut rx, connection) = Client::connected(&backend).await;
    let daemon = Arc::clone(&client.daemon);
    let owner = client.owner.clone();
    let old_lease = client.lease_id;
    let mut session = client.session();
    let mut disconnect = Box::pin(session.dispatch(ClientRequest::Disconnect { connection }));
    let cmd = hold_disconnect(&backend, &mut disconnect).await;

    daemon.evict(vec![(owner.clone(), old_lease)]);
    let (tx, mut replacement) = mpsc::channel(8);
    let (mut current, temporary, token, close) = daemon.open_lease(&tx).unwrap();
    let new_lease = daemon
        .reattach(&mut current, temporary, token, &close, &tx, &owner)
        .unwrap();
    assert_ne!(new_lease, old_lease);
    daemon.send_hello(&tx, &owner, new_lease, true).await;
    assert!(
        matches!(replacement.try_recv(), Ok(ServerFrame::Hello { connections, .. }) if connections.is_empty())
    );

    // Model the completion winning the session loop's race with the close signal.
    backend.inner.dispatch(BleCommand::Disconnect(cmd)).unwrap();
    assert!(matches!(disconnect.await, Control::Close));
    assert!(rx.try_recv().is_err());
    assert!(replacement.try_recv().is_err());
    daemon.shutdown_host().await.unwrap();
}

#[tokio::test]
async fn failed_disconnect_without_a_link_end_preserves_ownership_for_retry() {
    let backend = ControllableFakeBackend::new();
    let (mut client, mut rx, connection) = Client::connected(&backend).await;
    let mut session = client.session();
    let request = ClientRequest::Disconnect {
        connection: connection.clone(),
    };
    let mut disconnect = Box::pin(session.dispatch(request.clone()));
    let cmd = hold_disconnect(&backend, &mut disconnect).await;
    backend.emit_disconnect_event(BleEvent::CommandCompleted {
        command_id: cmd.command_id,
        error: Some(BleEventError {
            category: BleErrorCategory::Connection,
            message: "disconnect failed".into(),
            platform_details: None,
        }),
    });
    disconnect.await;
    assert!(matches!(
        rx.try_recv(),
        Ok(ServerFrame::Error {
            category: ErrorCategory::Host,
            ..
        })
    ));
    session.dispatch(ClientRequest::Status).await;
    assert!(
        matches!(rx.try_recv(), Ok(ServerFrame::Hello { connections, .. }) if connections == [connection.clone()])
    );
    session.dispatch(request).await;
    assert_eq!(
        rx.try_recv().unwrap(),
        ServerFrame::Disconnected { connection }
    );
    session.dispatch(ClientRequest::Status).await;
    assert!(
        matches!(rx.try_recv(), Ok(ServerFrame::Hello { connections, .. }) if connections.is_empty())
    );
    assert!(rx.try_recv().is_err());
    client.daemon.shutdown_host().await.unwrap();
}
