use super::*;
use bleng_core::{
    BackendEventIngressHandle, BleBackend, BleCommand, BleEvent, CancelOperationRequest,
    CancelOutcome, CommandDispatchError, EventIngressStatus,
};
use std::sync::{OnceLock, Weak};

// Forward all commands to the existing fake. A weak tap allows an unsolicited callback
// through the real actor ingress without extending its lifetime past disposal.
struct EventFake {
    backend: Arc<dyn BleBackend>,
    ingress: OnceLock<Weak<BackendEventIngressHandle>>,
}

impl BleBackend for EventFake {
    fn capabilities(&self) -> Result<BackendCapabilities, BackendError> {
        self.backend.capabilities()
    }

    fn bind_event_ingress(
        &self,
        ingress: Arc<BackendEventIngressHandle>,
    ) -> Result<(), BackendError> {
        self.ingress.set(Arc::downgrade(&ingress)).unwrap();
        self.backend.bind_event_ingress(ingress)
    }

    fn dispatch(&self, command: BleCommand) -> Result<(), CommandDispatchError> {
        self.backend.dispatch(command)
    }

    fn cancel_operation(
        &self,
        request: CancelOperationRequest,
    ) -> Result<CancelOutcome, CommandDispatchError> {
        self.backend.cancel_operation(request)
    }

    fn dispose(&self) -> Result<(), BackendError> {
        self.backend.dispose()
    }

    fn active_resource_counts(&self) -> Vec<(String, u64)> {
        self.backend.active_resource_counts()
    }
}

impl EventFake {
    fn push(&self, event: BleEvent) {
        let ingress = self.ingress.get().unwrap().upgrade().unwrap();
        assert_eq!(ingress.push(event), EventIngressStatus::Delivered);
    }

    fn invalidate(&self, app: &TestApp, connection: &str, session: &str) {
        self.push(BleEvent::GattInvalidated {
            connection_id: connection.parse::<u64>().unwrap().into(),
            gatt_session_id: session.parse::<u64>().unwrap().into(),
        });
        barrier(app, connection);
    }
}

fn barrier(app: &TestApp, connection: &str) {
    terminal(
        app,
        block(commands::begin_read_rssi(state(app), connection.to_owned())).unwrap(),
    );
}

fn controlled() -> (TestApp, Arc<EventFake>) {
    let app = mock_builder().build(mock_context(noop_assets())).unwrap();
    let backend = Arc::new(EventFake {
        backend: bleng::provider::backend(BackendChoice::InMemory).unwrap(),
        ingress: OnceLock::new(),
    });
    let scope = bleng::ResourceScope::default();
    let (owner, _) = block(scope.open(backend.clone(), WAIT)).unwrap();
    install(
        app.handle(),
        owner,
        backend.capabilities().unwrap(),
        Arc::new(|| {}),
        BackendChoice::InMemory,
        scope,
    );
    (app, backend)
}

#[test]
fn gatt_invalidated_without_subscription_is_retryable_and_retained() {
    let (app, fake) = controlled();
    let connection = link(&app);
    let session = session_of(&app, &connection);
    let id = connection.parse().unwrap();
    let observe =
        |ms| commands::gatt_invalidated(state(&app), connection.clone(), session.clone(), Some(ms));
    let idle = block(observe(1)).unwrap_err();
    assert_eq!(idle.domain, bleng_core::FailureDomain::Observation);
    assert_eq!(idle.code, "bleng.timeout");
    assert_eq!(
        state(&app).links.current_session(id),
        Some(session.parse().unwrap())
    );

    fake.invalidate(&app, &connection, &session);
    assert_eq!(state(&app).links.current_session(id), None);
    block(observe(500)).unwrap();
    block(observe(500)).unwrap();
    assert_eq!(state(&app).links.live(), vec![id]);
    assert_resource_zero(&app);
}

#[test]
fn gatt_invalidated_before_discovery_receipt_stays_revoked() {
    let app = assembled();
    let connection = link(&app);
    let discovery = block(commands::begin_discover_gatt(
        state(&app),
        connection.clone(),
    ))
    .unwrap();
    barrier(&app, &connection);
    // Neither receipt has been claimed, so the host has no session id to mark on refresh.
    let refresh = block(commands::begin_gatt_cache_refresh(
        state(&app),
        connection.clone(),
    ))
    .unwrap();
    barrier(&app, &connection);
    let database = terminal(&app, discovery);
    let session = database["session"].as_str().unwrap().to_owned();
    assert_eq!(
        state(&app)
            .links
            .current_session(connection.parse().unwrap()),
        None
    );
    block(commands::gatt_invalidated(
        state(&app),
        connection,
        session,
        Some(500),
    ))
    .unwrap();
    terminal(&app, refresh);
    assert_resource_zero(&app);
}

#[test]
fn gatt_invalidated_wait_observes_owner_loss_and_reopen_clears_history() {
    let app = assembled();
    let connection = link(&app);
    let session = session_of(&app, &connection);
    let observe = || {
        commands::gatt_invalidated(
            state(&app),
            connection.clone(),
            session.clone(),
            Some(5_000),
        )
    };
    block(async {
        let mut waiting = std::pin::pin!(observe());
        assert!(
            waiting
                .as_mut()
                .poll(&mut std::task::Context::from_waker(std::task::Waker::noop()))
                .is_pending()
        );
        commands::shutdown(state(&app)).await.unwrap();
        waiting.await.unwrap();
        observe().await.unwrap();
        crate::reopen(&handle(&app)).await.unwrap();
        assert_eq!(observe().await.unwrap_err().code, "unknown_connection");
    });
    assert_resource_zero(&app);
}

#[test]
fn gatt_invalidated_retains_only_recent_replacements() {
    let app = assembled();
    let connection = link(&app);
    let evicted = session_of(&app, &connection);
    let retained = session_of(&app, &connection);
    for _ in 0..32 {
        session_of(&app, &connection);
    }
    let observe = |session| {
        block(commands::gatt_invalidated(
            state(&app),
            connection.clone(),
            session,
            Some(500),
        ))
    };
    assert_eq!(
        observe(evicted).unwrap_err().code,
        "bleng.not_ready.gatt_not_ready"
    );
    observe(retained).unwrap();
    assert_resource_zero(&app);
}

#[test]
fn gatt_invalidated_requires_the_exact_discovery_scope() {
    let app = assembled();
    let first = link(&app);
    let old = session_of(&app, &first);
    disconnect(&app, &first);
    block(commands::connection_end(state(&app), first.clone(), None)).unwrap();
    let second = link(&app);
    let current = session_of(&app, &second);
    let observe = |connection: &str, session: &str, ms| {
        block(commands::gatt_invalidated(
            state(&app),
            connection.to_owned(),
            session.to_owned(),
            Some(ms),
        ))
    };
    observe(&first, &old, 500).unwrap();
    for (connection, session) in [(&first, &current), (&second, &old)] {
        assert_eq!(
            observe(connection, session, 500).unwrap_err().code,
            "bleng.not_ready.gatt_not_ready"
        );
    }
    assert_eq!(
        observe("999999", &old, 500).unwrap_err().code,
        "unknown_connection"
    );
    assert_eq!(observe("bad", &old, 500).unwrap_err().code, "invalid_id");
    assert_eq!(observe(&first, "bad", 500).unwrap_err().code, "invalid_id");
    for ms in [0, bleng_core::MAX_OPERATION_TIMEOUT_MS + 1] {
        assert_eq!(
            observe(&first, &old, ms).unwrap_err().code,
            "invalid_timeout"
        );
    }
    assert_eq!(
        observe(&second, &current, 1).unwrap_err().code,
        "bleng.timeout"
    );
    assert_resource_zero(&app);
}

#[test]
fn unsolicited_invalidation_is_visible_without_consuming_the_backlog() {
    let (app, fake) = controlled();
    let connection = link(&app);
    let session = session_of(&app, &connection);
    let old = subscribe_on(&app, &connection, &session);
    fake.invalidate(&app, &connection, &session);
    for _ in 0..2 {
        let status = block(commands::status(state(&app))).unwrap();
        assert_eq!(status.connections.len(), 1);
        assert!(status.subscriptions.is_empty());
    }
    block(commands::gatt_invalidated(
        state(&app),
        connection.clone(),
        session,
        None,
    ))
    .unwrap();
    let current = subscribe_on(&app, &connection, &session_of(&app, &connection));
    let events = block(commands::subscription_next_batch(
        state(&app),
        old,
        Some(8),
        Some(500),
    ))
    .unwrap();
    assert_eq!(events.len(), 2);
    assert_eq!(
        json(&events[0])["value"],
        bleng_core::base64_encode(b"notify")
    );
    assert_eq!(json(&events[1])["reason"], "gattInvalidated");
    assert_eq!(state(&app).subscription_views()[0].subscription, current);
    assert_resource_zero(&app);
}

#[test]
fn unsolicited_invalidation_reclaims_detached_control() {
    let (app, fake) = controlled();
    let connection = link(&app);
    let session = session_of(&app, &connection);
    let old = subscribe_on(&app, &connection, &session);
    block(commands::detach_subscription(state(&app), old.clone())).unwrap();
    assert_eq!(state(&app).subscription_views().len(), 1);
    fake.invalidate(&app, &connection, &session);
    assert!(
        block(commands::initialize(state(&app)))
            .unwrap()
            .subscriptions
            .is_empty()
    );
    assert!(state(&app).subscription(old.parse().unwrap()).is_none());
    assert_resource_zero(&app);
}

#[test]
fn lifecycle_pruning_requires_native_subscription_end() {
    let (app, fake) = controlled();
    let host = state(&app);
    let connection = link(&app);
    let session = session_of(&app, &connection);
    let op = block(commands::begin_subscription(
        state(&app),
        connection.clone(),
        session.clone(),
        CHARACTERISTIC.to_owned(),
        bleng_core::NotificationModeRequest::PlatformDefault,
    ))
    .unwrap();
    barrier(&app, &connection);
    let delivery = host
        .submission_or_unknown(op.operation)
        .unwrap()
        .into_enable_subscription()
        .unwrap()
        .delivery;
    assert!(delivery.observed_subscription_id().is_some());
    delivery.detach();
    assert_eq!(host.prune_submissions_older_than(Duration::ZERO), 0);
    fake.invalidate(&app, &connection, &session);
    assert!(delivery.is_native_ended());
    assert_eq!(host.prune_submissions_older_than(WAIT), 0);
    assert_eq!(host.prune_submissions_older_than(Duration::ZERO), 1);
    assert!(host.submission_or_unknown(op.operation).is_err());
    assert_resource_zero(&app);
}

#[test]
fn unsolicited_invalidation_before_enable_receipt_installs_only_a_draining_row() {
    let (app, fake) = controlled();
    let connection = link(&app);
    let session = session_of(&app, &connection);
    let op = block(commands::begin_subscription(
        state(&app),
        connection.clone(),
        session.clone(),
        CHARACTERISTIC.to_owned(),
        bleng_core::NotificationModeRequest::PlatformDefault,
    ))
    .unwrap();
    barrier(&app, &connection);
    fake.invalidate(&app, &connection, &session);
    let confirmed = block(commands::wait_subscription_enabled(
        state(&app),
        op.operation,
        None,
    ))
    .unwrap();
    let entry = state(&app)
        .subscription(confirmed.subscription.parse().unwrap())
        .unwrap();
    assert!(entry.draining_since.is_some());
    assert_resource_zero(&app);
}

#[test]
fn overflow_keeps_disable_authority_until_native_invalidation() {
    let (app, fake) = controlled();
    let connection = link(&app);
    let session = session_of(&app, &connection);
    let subscription = subscribe_on(&app, &connection, &session);
    let id = subscription.parse::<u64>().unwrap();
    let delivery = state(&app).subscription(id).unwrap().delivery;
    // The fake already buffered one value. Pace ingress so it is the delivery queue
    // itself that overflows, not an unrelated upstream mailbox.
    for i in 0..bleng::lanes::MAX_NOTIFICATION_VALUES {
        fake.push(BleEvent::NotificationReceived {
            connection_id: connection.parse::<u64>().unwrap().into(),
            gatt_session_id: session.parse::<u64>().unwrap().into(),
            characteristic_id: CHARACTERISTIC.parse::<u64>().unwrap().into(),
            subscription_id: id.into(),
            value: vec![1],
        });
        if i % 16 == 15 {
            barrier(&app, &connection);
        }
    }
    barrier(&app, &connection);
    let failure = block(commands::subscription_next(
        state(&app),
        subscription.clone(),
        Some(500),
    ))
    .unwrap_err();
    assert_eq!(failure.code, "delivery.value_overflow");
    assert!(!delivery.is_native_ended());
    assert_eq!(
        state(&app).subscription_views()[0].subscription,
        subscription
    );
    fake.invalidate(&app, &connection, &session);
    assert!(
        block(commands::status(state(&app)))
            .unwrap()
            .subscriptions
            .is_empty()
    );
    assert!(state(&app).subscription(id).is_none());
    assert_eq!(
        delivery.native_end_reason(),
        Some(bleng_core::NotificationEndReason::GattInvalidated)
    );
    assert_eq!(
        block(delivery.next_event()),
        Err(bleng::lanes::NotificationDeliveryError::ValueOverflow)
    );
    assert_resource_zero(&app);
}

#[test]
fn late_gatt_receipts_do_not_reactivate_stale_reads() {
    let app = assembled();
    let connection = link(&app);
    let first = session_of(&app, &connection);
    let read = |session: &str| {
        block(commands::begin_read_characteristic(
            state(&app),
            connection.clone(),
            session.to_owned(),
            CHARACTERISTIC.to_owned(),
        ))
        .unwrap()
    };
    let old_read = read(&first);
    barrier(&app, &connection);
    let refresh = block(commands::begin_gatt_cache_refresh(
        state(&app),
        connection.clone(),
    ))
    .unwrap();
    barrier(&app, &connection);
    let discovery = block(commands::begin_discover_gatt(
        state(&app),
        connection.clone(),
    ))
    .unwrap();
    barrier(&app, &connection);
    let latest = session_of(&app, &connection);
    let current = subscribe_on(&app, &connection, &latest);
    let middle = terminal(&app, discovery)["session"]
        .as_str()
        .unwrap()
        .parse::<u64>()
        .unwrap();
    assert!(first.parse::<u64>().unwrap() < middle && middle < latest.parse().unwrap());
    terminal(&app, refresh);
    let value = terminal(&app, old_read);
    assert_eq!(value["value"], bleng_core::base64_encode(b"hello"));
    for stale in [first, middle.to_string()] {
        block(commands::gatt_invalidated(
            state(&app),
            connection.clone(),
            stale.clone(),
            Some(500),
        ))
        .unwrap();
        let failure = block(commands::wait_operation(
            state(&app),
            read(&stale).operation,
            None,
        ))
        .unwrap_err();
        assert_eq!(failure.code, "bleng.not_ready.gatt_not_ready");
    }
    let busy = block(commands::wait_operation(
        state(&app),
        read(&latest).operation,
        None,
    ))
    .unwrap_err();
    assert_eq!(busy.code, "bleng.busy.operation");
    assert_eq!(
        state(&app)
            .links
            .current_session(connection.parse().unwrap()),
        Some(latest.parse().unwrap())
    );
    assert_eq!(state(&app).subscription_views()[0].subscription, current);
    terminal(
        &app,
        block(commands::begin_disable_subscription(state(&app), current)).unwrap(),
    );
    assert_eq!(terminal(&app, read(&latest)), value);
    assert_resource_zero(&app);
}
