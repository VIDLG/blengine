//! One carrier session: the loop, `cancel`, the lease handshake and reattach.
//!
//! `run_session` is the code every carrier runs. It keeps reading while a dispatch waits,
//! answers `cancel` out of band, queues other requests in arrival order and ends on `quit` —
//! so a client that wants to cancel is never the client that has to wait.

use super::*;

impl Daemon {
    /// One client session: the lease, the request loop, and the window in which one
    /// operation is in flight.
    ///
    /// While a dispatch is waiting on an operation, the carrier is still being read. That
    /// is what makes `cancel` answerable at all: `cancel` cancels the operation this client
    /// owns, every other request is queued (bounded) and runs afterwards in arrival order,
    /// and `quit` ends the session. A carrier that disappears meanwhile does not abandon the
    /// operation — it finishes exactly as it did when dispatch awaited it inline.
    pub(super) async fn run_session<S>(
        self: Arc<Self>,
        mut requests: S,
        tx: mpsc::Sender<ServerFrame>,
        writer: tokio::task::JoinHandle<()>,
        writer_closed: Arc<super::CloseFlag>,
    ) -> Result<(), ServeError>
    where
        S: Stream<Item = Result<ClientRequest, String>> + Unpin,
    {
        let (mut current, mut lease_id, session_token, close) = match self.open_lease(&tx) {
            Ok(lease) => lease,
            Err(error) => {
                drop(tx);
                writer.abort();
                return Err(error);
            }
        };
        let slot = OperationSlot::new();
        let mut hello = false;
        let hello_deadline = tokio::time::Instant::now() + HELLO_TIMEOUT;
        let mut pending: VecDeque<ClientRequest> = VecDeque::new();
        let mut ended = false;
        let mut closed = false;

        let exit = 'session: loop {
            if self.is_shutting_down() {
                break 'session Exit::Shutdown;
            }
            if ended || closed || close.is_closed() || writer_closed.is_closed() {
                break 'session Exit::Abrupt;
            }
            let request = match pending.pop_front() {
                Some(request) => request,
                None => {
                    tokio::select! {
                        incoming = requests.next() => match incoming {
                            Some(Ok(request)) => request,
                            Some(Err(message)) => {
                                send_frame(&tx, &ServerFrame::protocol_error(message)).await;
                                break 'session Exit::Protocol;
                            }
                            None => {
                                ended = true;
                                continue;
                            }
                        },
                        _ = tokio::time::sleep_until(hello_deadline), if !hello => {
                            send_frame(
                                &tx,
                                &ServerFrame::protocol_error("hello handshake timed out"),
                            )
                            .await;
                            break 'session Exit::Protocol;
                        }
                        _ = close.wait() => {
                            closed = true;
                            continue;
                        }
                        _ = writer_closed.wait() => {
                            ended = true;
                            continue;
                        }
                        () = self.wait_shutdown() => {
                            break 'session Exit::Shutdown;
                        }
                    }
                }
            };

            let control = {
                let owner_id = current.clone();
                let allow_oob = hello;
                let active_lease_id = lease_id;
                let mut session = dispatch::SessionContext {
                    slot: &slot,
                    current: &mut current,
                    lease_id: &mut lease_id,
                    session_token,
                    close: &close,
                    tx: &tx,
                    hello: &mut hello,
                };
                let dispatch = self.dispatch(&mut session, request);
                tokio::pin!(dispatch);
                loop {
                    tokio::select! {
                        control = &mut dispatch => break control,
                        incoming = requests.next(), if !ended && allow_oob => match incoming {
                            // Cancel is answered here, never queued: it addresses the
                            // operation this session is waiting on.
                            Some(Ok(ClientRequest::Cancel { operation })) => {
                                self.cancel_operation(
                                    &slot,
                                    owner_id.as_str(),
                                    active_lease_id,
                                    &tx,
                                    operation,
                                )
                                .await;
                            }
                            Some(Ok(ClientRequest::Quit)) => {
                                cancel_in_flight(&slot);
                                break 'session Exit::Quit;
                            }
                            Some(Ok(request)) => {
                                if pending.len() >= MAX_PENDING_REQUESTS {
                                    send_frame(
                                        &tx,
                                        &ServerFrame::request_error(format!(
                                            "one operation is in flight; at most \
                                             {MAX_PENDING_REQUESTS} further requests may wait"
                                        )),
                                    )
                                    .await;
                                } else {
                                    pending.push_back(request);
                                }
                            }
                            Some(Err(message)) => {
                                send_frame(&tx, &ServerFrame::protocol_error(message)).await;
                                cancel_in_flight(&slot);
                                break 'session Exit::Protocol;
                            }
                            None => ended = true,
                        },
                        _ = close.wait(), if !closed => {
                            // Lease was evicted fail-closed: abort waiting immediately so a long
                            // auto-connect cannot trap this session or leak a late connection.
                            cancel_in_flight(&slot);
                            break 'session Exit::Abrupt;
                        }
                        _ = writer_closed.wait() => {
                            cancel_in_flight(&slot);
                            break 'session Exit::Abrupt;
                        }
                        () = self.wait_shutdown() => {
                            cancel_in_flight(&slot);
                            break 'session Exit::Shutdown;
                        }
                    }
                }
            };

            match control {
                Control::Continue => {
                    if self.is_shutting_down() {
                        break 'session Exit::Shutdown;
                    }
                    if ended || closed || close.is_closed() || writer_closed.is_closed() {
                        break 'session Exit::Abrupt;
                    }
                }
                Control::Quit => break 'session Exit::Quit,
                Control::Close => break 'session Exit::Protocol,
            }
        };

        match exit {
            Exit::Quit => {
                send_frame(&tx, &ServerFrame::Bye).await;
                self.finish_connection(&current, session_token, tx, writer)
                    .await;
            }
            Exit::Protocol | Exit::Shutdown => {
                self.finish_connection(&current, session_token, tx, writer)
                    .await;
            }
            Exit::Abrupt => {
                drop(tx);
                writer.abort();
                if hello {
                    self.begin_grace(&current, lease_id, session_token);
                } else {
                    self.release_now(&current, session_token);
                }
            }
        }
        Ok(())
    }

    /// Answers `cancel{operation}` for the session that owns the in-flight operation.
    ///
    /// The answer is the platform's own typed outcome, never a boolean: nothing of this client's
    /// is in flight (`notInFlight`, no operation), a *different* operation is (`notInFlight`, that
    /// operation's kind), or the controller answered (`requested`, `alreadyTerminal`, …). The
    /// operation's own terminal follows either way — cancelling is a request, never a fabricated
    /// result. A real fault is an `error` frame, not an outcome: it is not one of the five answers a
    /// controller can give.
    pub(super) async fn cancel_operation(
        self: &Arc<Self>,
        slot: &OperationSlot,
        owner: &str,
        lease_id: u64,
        tx: &mpsc::Sender<ServerFrame>,
        requested: Option<OperationKind>,
    ) {
        let current_op = slot.current();
        // Explicit `cancel{operation: connect}` also reaches a pending background `auto_connect`
        // even when a different foreground operation is currently in `slot.current()`.
        if requested == Some(OperationKind::Connect) {
            if let Some(operation) = current_op.as_ref()
                && operation.kind() == OperationKind::Connect
            {
                let accepted = operation.cancel().await;
                self.send_cancel_outcome(tx, OperationKind::Connect, accepted)
                    .await;
                return;
            }
            if let Some(cancel) = self.latest_auto_connect(owner, lease_id) {
                let kind = cancel.kind();
                let accepted = cancel.cancel().await;
                self.send_cancel_outcome(tx, kind, accepted).await;
                return;
            }
            send_frame(
                tx,
                &ServerFrame::CancelResult {
                    operation: current_op.map(|operation| operation.kind()),
                    outcome: CancelOutcome::NotInFlight,
                },
            )
            .await;
            return;
        }
        if let Some(operation) = current_op {
            let kind = operation.kind();
            if let Some(requested) = requested
                && requested != kind
            {
                send_frame(
                    tx,
                    &ServerFrame::CancelResult {
                        operation: Some(kind),
                        outcome: CancelOutcome::NotInFlight,
                    },
                )
                .await;
                return;
            }
            let accepted = operation.cancel().await;
            self.send_cancel_outcome(tx, kind, accepted).await;
            return;
        }
        // No foreground operation is in flight: check for a pending background auto-connect.
        if let Some(cancel) = self.latest_auto_connect(owner, lease_id) {
            let kind = cancel.kind();
            if let Some(requested) = requested
                && requested != kind
            {
                send_frame(
                    tx,
                    &ServerFrame::CancelResult {
                        operation: Some(kind),
                        outcome: CancelOutcome::NotInFlight,
                    },
                )
                .await;
                return;
            }
            let accepted = cancel.cancel().await;
            self.send_cancel_outcome(tx, kind, accepted).await;
            return;
        }
        send_frame(
            tx,
            &ServerFrame::CancelResult {
                operation: None,
                outcome: CancelOutcome::NotInFlight,
            },
        )
        .await;
    }

    async fn send_cancel_outcome(
        &self,
        tx: &mpsc::Sender<ServerFrame>,
        kind: OperationKind,
        accepted: Result<CancelOutcome, BlengError>,
    ) {
        let outcome = match accepted {
            Ok(outcome) => {
                if outcome.was_requested() {
                    self.log("cancel", &format!("operation={kind}"));
                } else {
                    self.log(
                        "cancel.not-requested",
                        &format!("operation={kind} outcome={}", outcome.label()),
                    );
                }
                outcome
            }
            Err(detail) => {
                self.log("cancel.failed", &format!("operation={kind} error={detail}"));
                send_host_error(tx, detail).await;
                return;
            }
        };
        send_frame(
            tx,
            &ServerFrame::CancelResult {
                operation: Some(kind),
                outcome,
            },
        )
        .await;
    }

    /// Allocates a fresh unguessable client identity and registers its lease. Both carriers
    /// enter the same protocol/lease state through this.
    pub(super) fn open_lease(
        self: &Arc<Self>,
        tx: &mpsc::Sender<ServerFrame>,
    ) -> Result<(String, u64, u64, Arc<CloseFlag>), ServeError> {
        let close = Arc::new(CloseFlag::new());
        let (id, lease_id, session_token, evicted) = {
            let mut state = self.lock_state();
            let mut evicted = None;
            if state.leases.len() >= MAX_TOTAL_LEASES {
                let oldest_grace = state
                    .leases
                    .iter()
                    .filter(|(_, lease)| !lease.connected)
                    .min_by_key(|(_, lease)| (lease.grace_since, lease.lease_id))
                    .map(|(id, _)| id.clone());
                let Some(evict_id) = oldest_grace else {
                    return Err(ServeError::Socket(
                        "too many active daemon leases".to_owned(),
                    ));
                };
                if let Some(lease) = state.leases.remove(&evict_id) {
                    lease.close.signal();
                    let owned_session = state
                        .scan
                        .as_ref()
                        .filter(|active| active.owner_lease_id == lease.lease_id)
                        .map(|active| active.session);
                    let overflowed = owned_session
                        .map(|session| Self::complete_scan_locked(&mut state, session))
                        .unwrap_or_default();
                    let teardown = Teardown {
                        connections: lease.connections.into_iter().collect(),
                        subscriptions: lease
                            .subscriptions
                            .into_iter()
                            .map(|(subscription, record)| {
                                (subscription, record.connection, record.session)
                            })
                            .collect(),
                        auto_connects: lease.auto_connects.into_values().collect(),
                    };
                    evicted = Some((evict_id, owned_session, overflowed, teardown));
                }
            }
            state.next_lease_id += 1;
            let lease_id = state.next_lease_id;
            state.next_session_token += 1;
            let session_token = state.next_session_token;
            let id = loop {
                let candidate = generate_client_id()?;
                if !state.leases.contains_key(&candidate) {
                    break candidate;
                }
            };
            state.leases.insert(
                id.clone(),
                Lease {
                    sender: tx.clone(),
                    close: Arc::clone(&close),
                    lease_id,
                    session_token,
                    hello_completed: false,
                    observing: false,
                    owner: false,
                    connected: true,
                    grace_since: None,
                    generation: 0,
                    connections: HashSet::new(),
                    subscriptions: HashMap::new(),
                    auto_connects: HashMap::new(),
                },
            );
            (id, lease_id, session_token, evicted)
        };
        if let Some((evict_id, session, overflowed, teardown)) = evicted {
            self.log("client.evicted.capacity", &format!("id={evict_id}"));
            self.spawn_teardown(teardown);
            if session.is_some() || !overflowed.is_empty() {
                let daemon = Arc::clone(self);
                self.spawn_tracked(async move {
                    if let Some(session) = session {
                        daemon.stop_scan_best_effort(session).await;
                    }
                    daemon.handle_overflow(overflowed).await;
                });
            }
        }
        Ok((id, lease_id, session_token, close))
    }

    /// Releases the lease immediately and flushes already-queued frames (a `Bye`
    /// or a protocol `Error`), stopping its scan if it owned one.
    pub(super) async fn finish_connection(
        self: &Arc<Self>,
        current: &str,
        session_token: u64,
        tx: mpsc::Sender<ServerFrame>,
        writer: tokio::task::JoinHandle<()>,
    ) {
        let (session, overflowed) = self.release_now(current, session_token);
        drop(tx);
        let abort_handle = writer.abort_handle();
        if tokio::time::timeout(FLUSH_TIMEOUT, writer).await.is_err() {
            abort_handle.abort();
        }
        if let Some(session) = session {
            self.stop_scan_best_effort(session).await;
        }
        self.handle_overflow(overflowed).await;
    }

    /// Shuts the owned engine down and reports the native resource snapshot.
    pub(crate) async fn shutdown_host(&self) -> Result<ResourceSnapshot, BlengError> {
        self.begin_shutdown();
        self.abort_tracked_tasks();
        self.bleng.shutdown().await
    }

    pub(super) async fn send_hello(
        self: &Arc<Self>,
        tx: &mpsc::Sender<ServerFrame>,
        client: &str,
        lease_id: u64,
        mark_hello: bool,
    ) {
        let platform = self.capabilities.platform;
        let contract_version = self.capabilities.contract_version;
        let adapter = self.bleng.adapter_snapshot();
        let pending_send = {
            let mut state = self.lock_state();
            let scan = match &state.scan {
                Some(active) => ScanState::Active {
                    session: active.session.value.to_string(),
                },
                None => ScanState::Idle,
            };
            let lease = state
                .leases
                .get(client)
                .filter(|lease| lease.lease_id == lease_id);
            let mut connections: Vec<String> = lease
                .map(|lease| lease.connections.iter().map(u64::to_string).collect())
                .unwrap_or_default();
            connections.sort();
            let mut subscriptions: Vec<Subscription> = lease
                .map(|lease| {
                    lease
                        .subscriptions
                        .iter()
                        .map(|(subscription_id, record)| Subscription {
                            connection: record.connection.to_string(),
                            session: record.session.to_string(),
                            characteristic: record.characteristic.to_string(),
                            subscription: subscription_id.to_string(),
                        })
                        .collect()
                })
                .unwrap_or_default();
            subscriptions.sort_by(|left, right| left.subscription.cmp(&right.subscription));
            let adapter = state.adapter.clone().unwrap_or(adapter);
            let frame = ServerFrame::Hello {
                protocol_version: PROTOCOL_VERSION,
                contract_version,
                platform,
                adapter,
                client_id: client.to_owned(),
                scan,
                connections,
                subscriptions,
            };
            if mark_hello {
                // Enqueue `Hello` and flip `hello_completed = true` atomically under the state
                // lock so `spawn_adapter_pump` can never enqueue `Adapter` ahead of `Hello`.
                if let Some(lease) = state
                    .leases
                    .get_mut(client)
                    .filter(|lease| lease.lease_id == lease_id)
                {
                    match lease.sender.try_send(frame) {
                        Ok(()) => {
                            lease.hello_completed = true;
                            None
                        }
                        Err(mpsc::error::TrySendError::Full(frame)) => Some(frame),
                        Err(mpsc::error::TrySendError::Closed(_)) => None,
                    }
                } else {
                    Some(frame)
                }
            } else {
                Some(frame)
            }
        };
        if let Some(frame) = pending_send {
            send_frame(tx, &frame).await;
            if mark_hello {
                let mut state = self.lock_state();
                if let Some(lease) = state
                    .leases
                    .get_mut(client)
                    .filter(|lease| lease.lease_id == lease_id)
                {
                    lease.hello_completed = true;
                }
            }
        }
    }

    pub(super) fn reattach(
        self: &Arc<Self>,
        current: &mut String,
        lease_id: u64,
        session_token: u64,
        close: &Arc<CloseFlag>,
        tx: &mpsc::Sender<ServerFrame>,
        requested: &str,
    ) -> Result<u64, String> {
        if requested == current.as_str() {
            return Ok(lease_id);
        }
        if !is_valid_client_id(requested) {
            return Err("invalid client id".to_owned());
        }
        let mut state = self.lock_state();
        let active_lease_id = if state.leases.contains_key(requested) {
            if state
                .leases
                .get(requested)
                .map(|lease| lease.connected)
                .unwrap_or(false)
            {
                return Err(format!("client {requested} is already connected"));
            }
            let temporary = current.clone();
            state.leases.remove(temporary.as_str());
            let Some(lease) = state.leases.get_mut(requested) else {
                return Err("connection state is missing".to_owned());
            };
            lease.sender = tx.clone();
            lease.close = Arc::clone(close);
            lease.session_token = session_token;
            lease.hello_completed = false;
            lease.connected = true;
            lease.grace_since = None;
            lease.generation += 1;
            lease.lease_id
        } else {
            // Do not allow a client to invent an unallocated auto-assigned id (`c-...` or `c<digits>`).
            if requested.starts_with("c-")
                || requested.strip_prefix('c').is_some_and(|digits| {
                    !digits.is_empty() && digits.bytes().all(|b| b.is_ascii_digit())
                })
            {
                return Err(format!("client {requested} is not an active lease"));
            }
            let temporary = current.clone();
            let Some(lease) = state.leases.remove(temporary.as_str()) else {
                return Err("connection state is missing".to_owned());
            };
            let id = lease.lease_id;
            state.leases.insert(requested.to_owned(), lease);
            id
        };
        *current = requested.to_owned();
        Ok(active_lease_id)
    }
}

fn generate_client_id() -> Result<String, ServeError> {
    let mut bytes = [0u8; 16];
    getrandom::fill(&mut bytes).map_err(|error| {
        ServeError::Socket(format!("cannot read OS randomness for client id: {error}"))
    })?;
    let mut out = String::with_capacity(2 + 32);
    out.push_str("c-");
    for byte in bytes {
        use std::fmt::Write as _;
        let _ = write!(out, "{byte:02x}");
    }
    Ok(out)
}

fn is_valid_client_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= MAX_CLIENT_ID_LEN
        && id
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.' | b':'))
}

fn cancel_in_flight(slot: &OperationSlot) {
    if let Some(in_flight) = slot.current() {
        tokio::spawn(async move {
            let _ = in_flight.cancel().await;
        });
    }
}
