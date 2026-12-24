use super::*;
use bleng_core::{BleCommand, BleEvent, EventIngressStatus};

async fn daemon(backend: &Arc<ControllableFakeBackend>) -> Arc<Daemon> {
    Daemon::new(
        OwnerSource::backend(backend.clone(), "fake"),
        ServeOptions::default(),
    )
    .await
    .unwrap()
}

async fn attach(daemon: &Arc<Daemon>, owner: &str) -> Conn {
    let (client, server) = UnixStream::pair().unwrap();
    let worker = Arc::clone(daemon);
    daemon.spawn_tracked(async move { worker.serve_stream(server).await.unwrap() });
    let mut client = Conn::from_stream(client);
    assert_eq!(hello_client_id(&client.hello(Some(owner)).await), owner);
    client
}

async fn connect(client: &mut Conn) -> String {
    client
        .send(&ClientRequest::Connect {
            peripheral: "1".into(),
            request_id: None,
            auto_connect: false,
            timeout_ms: None,
        })
        .await;
    match client.recv().await {
        ServerFrame::Connected { connection, .. } => connection,
        other => panic!("expected connection, got {other:?}"),
    }
}

async fn discover(client: &mut Conn, link: &str) -> String {
    client
        .send(&ClientRequest::DiscoverGatt {
            connection: link.into(),
        })
        .await;
    match client.recv().await {
        ServerFrame::Gatt {
            connection,
            session,
            ..
        } if connection == link => session,
        other => panic!("expected GATT database, got {other:?}"),
    }
}

fn invalidate(backend: &ControllableFakeBackend, connection: &str, session: &str) {
    let ingress = backend.ingress.lock().unwrap().clone().unwrap();
    assert_eq!(
        ingress.push(BleEvent::GattInvalidated {
            connection_id: ConnectionId {
                value: connection.parse().unwrap()
            },
            gatt_session_id: GattSessionId {
                value: session.parse().unwrap()
            },
        }),
        EventIngressStatus::Delivered
    );
}

#[tokio::test]
async fn revocation_before_discovery_returns_follows_the_published_database() {
    let backend = ControllableFakeBackend::new();
    let daemon = daemon(&backend).await;
    let mut client = attach(&daemon, "owner").await;
    let connection = connect(&mut client).await;
    backend
        .invalidate_discovery
        .store(true, std::sync::atomic::Ordering::Release);
    let session = discover(&mut client, &connection).await;
    assert_eq!(
        client.recv().await,
        ServerFrame::GattInvalidated {
            connection,
            session
        }
    );
    client.send(&ClientRequest::Quit).await;
    assert_eq!(client.recv().await, ServerFrame::Bye);
    daemon.shutdown_host().await.unwrap();
}

#[tokio::test]
async fn native_invalidation_without_subscription_reaches_only_the_current_owner_once() {
    let backend = ControllableFakeBackend::new();
    let daemon = daemon(&backend).await;
    let mut client = attach(&daemon, "owner").await;
    let mut other = attach(&daemon, "observer").await;
    let link = connect(&mut client).await;
    let old = discover(&mut client, &link).await;
    let current = discover(&mut client, &link).await;
    assert_ne!(old, current);
    invalidate(&backend, &link, &old);
    invalidate(&backend, &link, &current);
    invalidate(&backend, &link, &current);
    assert_eq!(
        client.recv().await,
        ServerFrame::GattInvalidated {
            connection: link.clone(),
            session: current,
        }
    );
    client.send(&ClientRequest::Status).await;
    assert!(
        matches!(client.recv().await, ServerFrame::Hello { connections, subscriptions, .. } if connections == [link.clone()] && subscriptions.is_empty())
    );
    other.send(&ClientRequest::Status).await;
    assert!(
        matches!(other.recv().await, ServerFrame::Hello { connections, .. } if connections.is_empty())
    );
    let _ = discover(&mut client, &link).await;
    daemon.shutdown_host().await.unwrap();
}

#[tokio::test]
async fn refresh_rediscovery_and_disconnect_retire_the_session_through_their_replies() {
    let backend = ControllableFakeBackend::new();
    let daemon = daemon(&backend).await;
    let mut client = attach(&daemon, "owner").await;
    let link = connect(&mut client).await;
    let old = discover(&mut client, &link).await;
    let replaced = discover(&mut client, &link).await;
    assert_ne!(old, replaced);
    // The fake reports GattInvalidated before the refresh command's success.
    client
        .send(&ClientRequest::RefreshGattCache {
            connection: link.clone(),
        })
        .await;
    assert_eq!(
        client.recv().await,
        ServerFrame::GattCacheRefreshed {
            connection: link.clone()
        }
    );
    let next = discover(&mut client, &link).await;
    assert_ne!(replaced, next);
    client
        .send(&ClientRequest::Disconnect {
            connection: link.clone(),
        })
        .await;
    assert_eq!(
        client.recv().await,
        ServerFrame::Disconnected { connection: link }
    );
    client.send(&ClientRequest::Quit).await;
    assert_eq!(client.recv().await, ServerFrame::Bye);
    daemon.shutdown_host().await.unwrap();
}

#[tokio::test]
async fn releasing_the_lease_stops_observation_before_native_teardown_finishes() {
    let backend = ControllableFakeBackend::new();
    let daemon = daemon(&backend).await;
    let mut client = attach(&daemon, "reused").await;
    let link = connect(&mut client).await;
    let session = discover(&mut client, &link).await;
    let link_state = {
        let state = daemon.lock_state();
        let entry = &state.leases["reused"].connections[&link.parse::<u64>().unwrap()];
        Arc::downgrade(&entry.change)
    };
    let teardown = backend.hold_next_disconnect();
    client.send(&ClientRequest::Quit).await;
    assert_eq!(client.recv().await, ServerFrame::Bye);
    let cmd = tokio::time::timeout(Duration::from_secs(2), teardown)
        .await
        .unwrap()
        .unwrap();
    tokio::time::timeout(Duration::from_secs(2), async {
        while link_state.upgrade().is_some() {
            tokio::task::yield_now().await;
        }
    })
    .await
    .expect("watcher kept the retired link alive");
    let mut replacement = attach(&daemon, "reused").await;
    invalidate(&backend, &link, &session);
    backend.inner.dispatch(BleCommand::Disconnect(cmd)).unwrap();
    replacement.send(&ClientRequest::Status).await;
    assert!(
        matches!(replacement.recv().await, ServerFrame::Hello { connections, .. } if connections.is_empty())
    );
    daemon.shutdown_host().await.unwrap();
}
