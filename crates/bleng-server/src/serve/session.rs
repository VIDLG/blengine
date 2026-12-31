//! One carrier session: the loop, `cancel`, the lease handshake and reattach.
//!
//! `run_session` is the code every carrier runs. It keeps reading while a dispatch waits,
//! answers `cancel` out of band, queues other requests in arrival order and ends on `quit` —
//! so a client that wants to cancel is never the client that has to wait.

use super::*;
use crate::protocol::{FailureDomain, MAX_REQUEST_ID_BYTES};

fn connect_id(request: &ClientRequest) -> Option<&str> {
    match request {
        ClientRequest::Connect { request_id, .. } => request_id.as_deref(),
        _ => None,
    }
}

impl SessionContext<'_> {
    pub(super) async fn handshake(&mut self, version: u32, client_id: Option<String>) -> Control {
        let daemon = self.daemon;
        let tx = self.tx;
        if *self.hello {
            send_frame(
                tx,
                &ServerFrame::protocol_error("hello handshake already completed"),
            )
            .await;
            return Control::Close;
        }
        if version != PROTOCOL_VERSION {
            send_frame(
                tx,
                &ServerFrame::protocol_error(format!(
                    "unsupported protocol version {version}; server speaks {PROTOCOL_VERSION}"
                )),
            )
            .await;
            return Control::Close;
        }
        let reattach = client_id.is_some();
        match daemon.attach_or_open_lease(self.session_token, self.close, tx, client_id.as_deref())
        {
            Ok((id, assigned_lease_id)) => {
                *self.current = id;
                *self.lease_id = assigned_lease_id;
            }
            Err(LeaseAttachError::Identity(detail)) => {
                send_frame(tx, &ServerFrame::identity_error(detail)).await;
                return Control::Close;
            }
            Err(LeaseAttachError::Capacity(detail)) => {
                send_frame(tx, &ServerFrame::protocol_error(detail)).await;
                return Control::Close;
            }
        }
        *self.hello = true;
        daemon.log(
            "client.hello",
            &format!("id={} version={version} reattach={reattach}", self.current),
        );
        daemon
            .send_hello(tx, self.current, *self.lease_id, true)
            .await;
        Control::Continue
    }
}

impl Daemon {
    // A lease has a single reader. Check at read time, before queuing, even if the
    // current dispatch has not yet been polled or installed its cancellation slot.
    fn request_id_error(
        &self,
        owner: &str,
        lease_id: u64,
        request: &ClientRequest,
        dispatching: Option<&str>,
        pending: &VecDeque<ClientRequest>,
    ) -> Option<ServerFrame> {
        let id = match request {
            ClientRequest::Connect { request_id, .. }
            | ClientRequest::Cancel { request_id, .. } => request_id.as_deref()?,
            _ => return None,
        };
        let failure = if !(1..=MAX_REQUEST_ID_BYTES).contains(&id.len()) {
            OperationFailure::new(
                FailureDomain::Input,
                "invalid_request_id",
                format!("requestId must be 1..={MAX_REQUEST_ID_BYTES} UTF-8 bytes"),
            )
        } else if matches!(request, ClientRequest::Connect { .. })
            && (dispatching == Some(id)
                || pending.iter().any(|queued| connect_id(queued) == Some(id))
                || self
                    .latest_auto_connect(owner, lease_id, Some(id))
                    .is_some())
        {
            OperationFailure::new(
                FailureDomain::Input,
                "duplicate_request_id",
                "requestId already in use on this lease",
            )
        } else {
            return None;
        };
        // Echoing the duplicate as error.requestId would terminate the original wait.
        Some(ServerFrame::error(ErrorCategory::Request, failure))
    }

    /// Each session runs one foreground dispatch. Standing connects belong to the lease
    /// and can survive a carrier loss; the bounded request queue cannot.
    pub(super) async fn run_session<S>(
        self: Arc<Self>,
        mut requests: S,
        tx: mpsc::Sender<ServerFrame>,
        mut writer: AbortTaskOnDrop<()>,
        writer_closed: Arc<super::CloseFlag>,
    ) -> Result<(), ServeError>
    where
        S: Stream<Item = Result<ClientRequest, String>> + Unpin,
    {
        let session_token = self.allocate_session_token();
        let close = Arc::new(CloseFlag::new());
        let mut current = String::new();
        let mut lease_id = 0u64;
        let slot = OperationSlot::new();
        let mut hello = false;
        let hello_deadline = tokio::time::Instant::now() + HELLO_TIMEOUT;
        let mut pending: VecDeque<ClientRequest> = VecDeque::new();

        let exit = 'session: loop {
            if self.is_shutting_down() {
                break 'session Exit::Shutdown;
            }
            if close.is_closed() || writer_closed.is_closed() {
                break 'session Exit::Abrupt;
            }
            let request = match pending.pop_front() {
                Some(request) => request,
                None => {
                    tokio::select! {
                        incoming = requests.next() => match incoming {
                            Some(Ok(request)) => {
                                if hello && let Some(error) = self.request_id_error(&current, lease_id, &request, None, &pending) {
                                    send_frame(&tx, &error).await;
                                    continue;
                                }
                                request
                            },
                            Some(Err(message)) => {
                                send_frame(&tx, &ServerFrame::protocol_error(message)).await;
                                break 'session Exit::Protocol;
                            }
                            None => break 'session Exit::Abrupt,
                        },
                        _ = tokio::time::sleep_until(hello_deadline), if !hello => {
                            send_frame(
                                &tx,
                                &ServerFrame::protocol_error("hello handshake timed out"),
                            )
                            .await;
                            break 'session Exit::Protocol;
                        }
                        _ = close.wait() => break 'session Exit::Abrupt,
                        _ = writer_closed.wait() => break 'session Exit::Abrupt,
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
                    daemon: &self,
                    slot: &slot,
                    current: &mut current,
                    lease_id: &mut lease_id,
                    session_token,
                    close: &close,
                    tx: &tx,
                    hello: &mut hello,
                };
                let dispatching = connect_id(&request).map(str::to_owned);
                let dispatch = session.dispatch(request);
                tokio::pin!(dispatch);
                loop {
                    tokio::select! {
                        // Install the foreground slot before a buffered cancel can overtake it.
                        biased;
                        _ = close.wait() => {
                            self.cancel_in_flight(&slot);
                            break 'session Exit::Abrupt;
                        }
                        _ = writer_closed.wait() => {
                            self.cancel_in_flight(&slot);
                            break 'session Exit::Abrupt;
                        }
                        () = self.wait_shutdown() => {
                            self.cancel_in_flight(&slot);
                            break 'session Exit::Shutdown;
                        }
                        control = &mut dispatch => break control,
                        incoming = requests.next(), if allow_oob => match incoming {
                            Some(Ok(ClientRequest::Quit)) => {
                                self.cancel_in_flight(&slot);
                                break 'session Exit::Quit;
                            }
                            Some(Ok(request)) => {
                                if let Some(error) = self.request_id_error(
                                    &owner_id, active_lease_id, &request, dispatching.as_deref(), &pending,
                                ) {
                                    if let Some(exit) = self.try_send_oob(&owner_id, active_lease_id, &tx, error) {
                                        self.cancel_in_flight(&slot);
                                        break 'session exit;
                                    }
                                } else if let ClientRequest::Cancel { operation, request_id } = request {
                                    if let Some(id) = request_id.as_deref()
                                        && operation.is_none_or(|kind| kind == OperationKind::Connect)
                                        && let Some(index) = pending.iter().position(|r| connect_id(r) == Some(id))
                                    {
                                        // No native operation exists yet. Removal settles this request
                                        // and frees its queue slot without cancelling the foreground.
                                        pending.remove(index);
                                        let outcome_frame = self.cancel_outcome_frame(
                                            OperationKind::Connect,
                                            request_id.clone(),
                                            Ok(CancelOutcome::Requested),
                                        );
                                        let cancelled_frame = ServerFrame::error(
                                            ErrorCategory::Host,
                                            BlengError::Cancelled.into(),
                                        )
                                        .with_connect_id(request_id);
                                        if let Some(exit) = self
                                            .try_send_oob(&owner_id, active_lease_id, &tx, outcome_frame)
                                            .or_else(|| self.try_send_oob(&owner_id, active_lease_id, &tx, cancelled_frame))
                                        {
                                            self.cancel_in_flight(&slot);
                                            break 'session exit;
                                        }
                                    } else {
                                        let cancel_fut = self.cancel_operation_frame(
                                            &slot, &owner_id, active_lease_id, operation, request_id,
                                        );
                                        let frame = tokio::select! {
                                            biased;
                                            _ = close.wait() => {
                                                self.cancel_in_flight(&slot);
                                                break 'session Exit::Abrupt;
                                            }
                                            _ = writer_closed.wait() => {
                                                self.cancel_in_flight(&slot);
                                                break 'session Exit::Abrupt;
                                            }
                                            () = self.wait_shutdown() => {
                                                self.cancel_in_flight(&slot);
                                                break 'session Exit::Shutdown;
                                            }
                                            frame = cancel_fut => frame,
                                        };
                                        if let Some(exit) = self.try_send_oob(&owner_id, active_lease_id, &tx, frame) {
                                            self.cancel_in_flight(&slot);
                                            break 'session exit;
                                        }
                                    }
                                } else if pending.len() >= MAX_PENDING_REQUESTS {
                                    let request_id = match request {
                                        ClientRequest::Connect { request_id, .. } => request_id,
                                        _ => None,
                                    };
                                    let frame = ServerFrame::request_error(format!(
                                        "one operation is in flight; at most \
                                         {MAX_PENDING_REQUESTS} further requests may wait"
                                    ))
                                    .with_connect_id(request_id);
                                    if let Some(exit) = self.try_send_oob(&owner_id, active_lease_id, &tx, frame) {
                                        self.cancel_in_flight(&slot);
                                        break 'session exit;
                                    }
                                } else {
                                    pending.push_back(request);
                                }
                            }
                            Some(Err(message)) => {
                                let _ = tx.try_send(ServerFrame::protocol_error(message));
                                self.cancel_in_flight(&slot);
                                break 'session Exit::Protocol;
                            }
                            None => {
                                self.cancel_in_flight(&slot);
                                break 'session Exit::Abrupt;
                            }
                        },

                    }
                }
            };

            match control {
                Control::Continue => {}
                Control::Quit => break 'session Exit::Quit,
                Control::Close => break 'session Exit::Protocol,
                Control::Abrupt => break 'session Exit::Abrupt,
            }
        };

        match exit {
            Exit::Quit => {
                send_frame(&tx, &ServerFrame::Bye).await;
                if hello {
                    self.finish_connection(&current, session_token, tx, writer)
                        .await;
                } else {
                    Self::flush_writer(tx, writer).await;
                }
            }
            Exit::Protocol | Exit::Shutdown => {
                if hello {
                    self.finish_connection(&current, session_token, tx, writer)
                        .await;
                } else {
                    Self::flush_writer(tx, writer).await;
                }
            }
            Exit::Abrupt => {
                drop(tx);
                writer.abort();
                if hello {
                    self.begin_grace(&current, lease_id, session_token);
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
    /// Non-blocking out-of-band send used while a foreground dispatch is pinned in `select!`.
    /// Never awaits channel space: a full queue triggers fail-closed overflow eviction immediately.
    fn try_send_oob(
        self: &Arc<Self>,
        owner: &str,
        lease_id: u64,
        tx: &mpsc::Sender<ServerFrame>,
        frame: ServerFrame,
    ) -> Option<Exit> {
        match tx.try_send(frame) {
            Ok(()) => None,
            Err(mpsc::error::TrySendError::Full(_)) => {
                let daemon = Arc::clone(self);
                let owner = owner.to_owned();
                self.spawn_tracked(async move {
                    daemon.handle_overflow(vec![(owner, lease_id)]).await;
                });
                Some(Exit::Protocol)
            }
            Err(mpsc::error::TrySendError::Closed(_)) => Some(Exit::Abrupt),
        }
    }

    pub(super) async fn cancel_operation(
        self: &Arc<Self>,
        slot: &OperationSlot,
        owner: &str,
        lease_id: u64,
        tx: &mpsc::Sender<ServerFrame>,
        requested: Option<OperationKind>,
        request_id: Option<String>,
    ) {
        let frame = self
            .cancel_operation_frame(slot, owner, lease_id, requested, request_id)
            .await;
        send_frame(tx, &frame).await;
    }

    async fn cancel_operation_frame(
        self: &Arc<Self>,
        slot: &OperationSlot,
        owner: &str,
        lease_id: u64,
        requested: Option<OperationKind>,
        request_id: Option<String>,
    ) -> ServerFrame {
        // An id always targets a connect. Without one, prefer the foreground operation,
        // except that an explicit connect can reach past a different foreground kind.
        let current = slot
            .current()
            .filter(|op| request_id.is_none() || op.request_id == request_id);
        let target = if current.is_none()
            || (requested == Some(OperationKind::Connect)
                && current
                    .as_ref()
                    .is_some_and(|op| op.kind() != OperationKind::Connect))
        {
            self.latest_auto_connect(owner, lease_id, request_id.as_deref())
                .or(current)
        } else {
            current
        };
        if let Some(op) = &target
            && requested.is_none_or(|kind| kind == op.kind())
        {
            let accepted = op.cancel().await;
            return self.cancel_outcome_frame(op.kind(), op.request_id.clone(), accepted);
        }
        ServerFrame::CancelResult {
            request_id,
            operation: target.map(|op| op.kind()),
            outcome: CancelOutcome::NotInFlight,
        }
    }

    fn cancel_outcome_frame(
        &self,
        kind: OperationKind,
        request_id: Option<String>,
        accepted: Result<CancelOutcome, BlengError>,
    ) -> ServerFrame {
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
                return ServerFrame::Error {
                    category: ErrorCategory::Host,
                    failure: detail.into(),
                    request_id: None,
                    cancel_request_id: request_id,
                };
            }
        };
        ServerFrame::CancelResult {
            request_id,
            operation: Some(kind),
            outcome,
        }
    }

    /// Allocates a monotonically increasing per-connection token used to fence stale grace/release
    /// actions after a client reattaches on a newer carrier session.
    pub(super) fn allocate_session_token(&self) -> u64 {
        let mut state = self.lock_state();
        state.next_session_token += 1;
        state.next_session_token
    }

    async fn flush_writer(tx: mpsc::Sender<ServerFrame>, writer: AbortTaskOnDrop<()>) {
        drop(tx);
        let Some(handle) = writer.into_inner() else {
            return;
        };
        let abort_handle = handle.abort_handle();
        if tokio::time::timeout(FLUSH_TIMEOUT, handle).await.is_err() {
            abort_handle.abort();
        }
    }

    /// Reattaches an existing grace lease in-place or allocates a new lease on `Hello`, so
    /// reconnecting clients under `MAX_TOTAL_LEASES` churn never evict their own grace lease.
    pub(super) fn attach_or_open_lease(
        self: &Arc<Self>,
        session_token: u64,
        close: &Arc<CloseFlag>,
        tx: &mpsc::Sender<ServerFrame>,
        requested: Option<&str>,
    ) -> Result<(String, u64), LeaseAttachError> {
        if let Some(id) = requested
            && !is_valid_client_id(id)
        {
            return Err(LeaseAttachError::Identity("invalid client id".to_owned()));
        }
        let (id, lease_id, evicted) = {
            let mut state = self.lock_state();
            if let Some(requested_id) = requested {
                if let Some(lease) = state.leases.get_mut(requested_id) {
                    if lease.connected() {
                        return Err(LeaseAttachError::Identity(format!(
                            "client {requested_id} is already connected"
                        )));
                    }
                    lease.sender = tx.clone();
                    lease.close = Arc::clone(close);
                    lease.session_token = session_token;
                    lease.hello_completed = false;
                    lease.grace_since = None;
                    return Ok((requested_id.to_owned(), lease.lease_id));
                }
                if requested_id.starts_with("c-")
                    || requested_id.strip_prefix('c').is_some_and(|digits| {
                        !digits.is_empty() && digits.bytes().all(|b| b.is_ascii_digit())
                    })
                {
                    return Err(LeaseAttachError::Identity(format!(
                        "client {requested_id} is not an active lease"
                    )));
                }
            }
            let mut evicted = None;
            if state.leases.len() >= MAX_TOTAL_LEASES {
                let oldest_grace = state
                    .leases
                    .iter()
                    .filter(|(_, lease)| !lease.connected())
                    .min_by_key(|(_, lease)| (lease.grace_since, lease.lease_id))
                    .map(|(id, _)| id.clone());
                let Some(evict_id) = oldest_grace else {
                    return Err(LeaseAttachError::Capacity(
                        "too many active daemon leases".to_owned(),
                    ));
                };
                if let Some((owned_session, teardown, _)) = state.remove_lease_locked(&evict_id) {
                    evicted = Some((evict_id, owned_session, teardown));
                }
            }
            state.next_lease_id += 1;
            let lease_id = state.next_lease_id;
            let id = match requested {
                Some(explicit) => explicit.to_owned(),
                None => loop {
                    let candidate = generate_client_id()
                        .map_err(|err| LeaseAttachError::Capacity(err.to_string()))?;
                    if !state.leases.contains_key(&candidate) {
                        break candidate;
                    }
                },
            };
            state.leases.insert(
                id.clone(),
                Lease {
                    sender: tx.clone(),
                    close: Arc::clone(close),
                    lease_id,
                    session_token,
                    hello_completed: false,
                    observing: false,
                    owner: false,
                    grace_since: None,
                    connections: HashMap::new(),
                    subscriptions: HashMap::new(),
                    auto_connects: HashMap::new(),
                },
            );
            (id, lease_id, evicted)
        };
        if let Some((evict_id, session, teardown)) = evicted {
            self.log("client.evicted.capacity", &format!("id={evict_id}"));
            if !self.is_shutting_down() {
                self.spawn_teardown(teardown);
                if let Some(session) = session {
                    let daemon = Arc::clone(self);
                    self.spawn_tracked(async move {
                        daemon.stop_scan_and_wait(session).await;
                    });
                }
            }
        }
        Ok((id, lease_id))
    }

    /// Releases the lease immediately and flushes already-queued frames (a `Bye`
    /// or a protocol `Error`), stopping its scan if it owned one.
    pub(super) async fn finish_connection(
        self: &Arc<Self>,
        current: &str,
        session_token: u64,
        tx: mpsc::Sender<ServerFrame>,
        writer: AbortTaskOnDrop<()>,
    ) {
        if self.is_shutting_down() {
            Self::flush_writer(tx, writer).await;
            return;
        }
        let session = self.release_now(current, session_token);
        Self::flush_writer(tx, writer).await;
        if self.is_shutting_down() {
            return;
        }
        if let Some(session) = session {
            self.stop_scan_and_wait(session).await;
        }
    }

    /// Shuts the owned engine down and reports the native resource snapshot.
    pub(crate) async fn shutdown_host(&self) -> Result<ResourceSnapshot, BlengError> {
        self.begin_shutdown();
        self.abort_tracked_tasks();
        self.bleng.shutdown_checked().await
    }

    pub(super) async fn send_hello(
        self: &Arc<Self>,
        tx: &mpsc::Sender<ServerFrame>,
        client: &str,
        lease_id: u64,
        mark_hello: bool,
    ) {
        // Reserve capacity before sampling. Enqueue under the same lock as link
        // ends so a delayed status cannot resurrect a removed link.
        let Ok(permit) = tx.reserve().await else {
            return;
        };
        let mut state = self.lock_state();
        let scan = match &state.scan {
            Some(active) => ScanState::Active {
                session: active.session.value.to_string(),
            },
            None => ScanState::Idle,
        };
        let adapter = state
            .adapter
            .clone()
            .unwrap_or_else(|| self.bleng.adapter_snapshot());
        let Some(lease) = state.leases.get_mut(client).filter(|lease| {
            lease.lease_id == lease_id && lease.connected() && lease.sender.same_channel(tx)
        }) else {
            return;
        };
        let mut connections: Vec<_> = lease.connections.keys().map(u64::to_string).collect();
        connections.sort();
        let mut subscriptions: Vec<_> = lease
            .subscriptions
            .iter()
            // The pump may still be draining values preceding a native end.
            .filter(|(_, entry)| !entry.delivery.is_native_ended())
            .map(|(subscription_id, entry)| Subscription {
                connection: entry.target.connection.to_string(),
                session: entry.target.session.to_string(),
                characteristic: entry.target.characteristic.to_string(),
                subscription: subscription_id.to_string(),
            })
            .collect();
        subscriptions.sort_by(|left, right| left.subscription.cmp(&right.subscription));
        permit.send(ServerFrame::Hello {
            protocol_version: PROTOCOL_VERSION,
            contract_version: self.capabilities.contract_version,
            backend: self.backend.to_owned(),
            platform: self.capabilities.platform,
            adapter,
            client_id: client.to_owned(),
            scan,
            connections,
            subscriptions,
        });
        if mark_hello {
            lease.hello_completed = true;
        }
    }
    fn cancel_in_flight(&self, slot: &OperationSlot) {
        if let Some(in_flight) = slot.current() {
            self.spawn_tracked(async move {
                let _ = in_flight.cancel().await;
            });
        }
    }
}

pub(super) enum LeaseAttachError {
    Identity(String),
    Capacity(String),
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
