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
    ) -> Result<(), ServeError>
    where
        S: Stream<Item = Result<ClientRequest, String>> + Unpin,
    {
        let (mut current, close) = self.open_lease(&tx);
        let mut hello = false;
        let mut pending: VecDeque<ClientRequest> = VecDeque::new();
        let mut ended = false;
        let mut closed = false;

        let exit = 'session: loop {
            let request = match pending.pop_front() {
                Some(request) => request,
                None => {
                    if ended || closed {
                        break 'session Exit::Abrupt;
                    }
                    tokio::select! {
                        incoming = requests.next() => match incoming {
                            Some(Ok(request)) => request,
                            Some(Err(message)) => {
                                send_frame(&tx, &ServerFrame::Error {
                                    category: ErrorCategoryDto::Protocol,
                                    code: None,
                                    message,
                                })
                                .await;
                                break 'session Exit::Protocol;
                            }
                            None => {
                                ended = true;
                                continue;
                            }
                        },
                        _ = close.notified() => {
                            closed = true;
                            continue;
                        }
                    }
                }
            };

            // An operation-bearing request owns the slot exclusively; a `cancel` that
            // arrives while it waits is answered by the race loop below.
            let may_cancel = awaits_operation(&request);
            let _dispatch = if may_cancel {
                Some(self.dispatch_guard.lock().await)
            } else {
                None
            };
            let control = {
                let dispatch = self.dispatch(&mut current, &tx, &mut hello, request);
                tokio::pin!(dispatch);
                loop {
                    tokio::select! {
                        control = &mut dispatch => break control,
                        incoming = requests.next(), if !ended => match incoming {
                            // Cancel is answered here, never queued: it addresses the
                            // operation this session is waiting on.
                            Some(Ok(ClientRequest::Cancel { operation })) => {
                                if may_cancel {
                                    self.cancel_operation(&tx, operation).await;
                                } else {
                                    send_frame(
                                        &tx,
                                        &ServerFrame::CancelResult {
                                            operation: None,
                                            cancelled: false,
                                        },
                                    )
                                    .await;
                                }
                            }
                            Some(Ok(ClientRequest::Quit)) => break 'session Exit::Quit,
                            Some(Ok(request)) => {
                                if pending.len() >= MAX_PENDING_REQUESTS {
                                    send_frame(&tx, &ServerFrame::Error {
                                        category: ErrorCategoryDto::Request,
                                        code: None,
                                        message: format!(
                                            "one operation is in flight; at most \
                                             {MAX_PENDING_REQUESTS} further requests may wait"
                                        ),
                                    })
                                    .await;
                                } else {
                                    pending.push_back(request);
                                }
                            }
                            Some(Err(message)) => {
                                send_frame(&tx, &ServerFrame::Error {
                                    category: ErrorCategoryDto::Protocol,
                                    code: None,
                                    message,
                                })
                                .await;
                                break 'session Exit::Protocol;
                            }
                            None => ended = true,
                        },
                        _ = close.notified(), if !closed => closed = true,
                    }
                }
            };
            drop(_dispatch);

            match control {
                Control::Continue => {
                    if ended || closed {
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
                self.finish_connection(&current, tx, writer).await;
            }
            Exit::Protocol => {
                self.finish_connection(&current, tx, writer).await;
            }
            Exit::Abrupt => {
                drop(tx);
                writer.abort();
                self.begin_grace(&current);
            }
        }
        Ok(())
    }

    /// Answers `cancel{operation}` for the session that owns the in-flight operation.
    ///
    /// Three honest answers, all of which are `cancel_result`: nothing of this client's is in
    /// flight (`cancelled: false`, no operation), a *different* operation is (`cancelled:
    /// false`, that operation's kind), or the platform accepted the cancellation
    /// (`cancelled: true`). The operation's own terminal follows either way — cancelling is a
    /// request, never a fabricated result.
    pub(super) async fn cancel_operation(
        self: &Arc<Self>,
        tx: &mpsc::Sender<ServerFrame>,
        requested: Option<OperationKindDto>,
    ) {
        let Some(operation) = self.slot.current() else {
            send_frame(
                tx,
                &ServerFrame::CancelResult {
                    operation: None,
                    cancelled: false,
                },
            )
            .await;
            return;
        };
        let kind = operation.kind();
        if let Some(requested) = requested
            && requested != kind
        {
            send_frame(
                tx,
                &ServerFrame::CancelResult {
                    operation: Some(kind),
                    cancelled: false,
                },
            )
            .await;
            return;
        }
        let accepted = operation.cancel().await;
        match &accepted {
            Ok(outcome) if outcome.was_requested() => {
                self.log("cancel", &format!("operation={kind}"))
            }
            // A normal negative: the lease asked late, or the slot no longer holds a
            // cancellable operation. It is not a fault, so it must not read as one.
            Ok(outcome) => self.log(
                "cancel.not-requested",
                &format!("operation={kind} outcome={}", outcome.label()),
            ),
            Err(detail) => self.log("cancel.failed", &format!("operation={kind} error={detail}")),
        }
        send_frame(
            tx,
            &ServerFrame::CancelResult {
                operation: Some(kind),
                cancelled: accepted
                    .as_ref()
                    .is_ok_and(|outcome| outcome.was_requested()),
            },
        )
        .await;
    }

    /// Allocates a fresh client identity and registers its lease. Both carriers
    /// enter the same protocol/lease state through this.
    pub(super) fn open_lease(&self, tx: &mpsc::Sender<ServerFrame>) -> (String, Arc<Notify>) {
        let close = Arc::new(Notify::new());
        let mut state = self.state.lock().unwrap();
        state.next_client += 1;
        let id = format!("c{}", state.next_client);
        state.leases.insert(
            id.clone(),
            Lease {
                sender: tx.clone(),
                close: Arc::clone(&close),
                observing: false,
                owner: false,
                connected: true,
                generation: 0,
                connections: HashSet::new(),
                subscriptions: HashMap::new(),
            },
        );
        (id, close)
    }

    /// Releases the lease immediately and flushes already-queued frames (a `Bye`
    /// or a protocol `Error`), stopping its scan if it owned one.
    pub(super) async fn finish_connection(
        self: &Arc<Self>,
        current: &str,
        tx: mpsc::Sender<ServerFrame>,
        writer: tokio::task::JoinHandle<()>,
    ) {
        let session = self.release_now(current);
        drop(tx);
        let _ = tokio::time::timeout(FLUSH_TIMEOUT, writer).await;
        if let Some(session) = session {
            self.stop_scan_best_effort(session).await;
            let overflowed = self.finish_scan(session);
            self.evict(overflowed);
        }
    }

    /// Shuts the owned host down and reports the native resource snapshot.
    pub(crate) async fn shutdown_host(&self) -> Result<bleng_host::ResourceSnapshot, HostError> {
        self.host.lock().await.shutdown().await
    }

    pub(super) async fn send_hello(self: &Arc<Self>, tx: &mpsc::Sender<ServerFrame>, client: &str) {
        let host = self.host.lock().await;
        let capabilities = host.capabilities();
        let platform = PlatformDto::from(capabilities.platform);
        let contract_version = capabilities.contract_version;
        // One state read: the scan, the live adapter snapshot, and what this lease
        // still owns after a reattach (connections and subscriptions survive grace).
        let (scan, snapshot, connections, subscriptions) = {
            let state = self.state.lock().unwrap();
            let scan = match &state.scan {
                Some(active) => ScanState::Active {
                    session: active.session.value.to_string(),
                },
                None => ScanState::Idle,
            };
            let lease = state.leases.get(client);
            let mut connections: Vec<String> = lease
                .map(|lease| lease.connections.iter().map(u64::to_string).collect())
                .unwrap_or_default();
            connections.sort();
            let mut subscriptions: Vec<SubscriptionDto> = lease
                .map(|lease| {
                    lease
                        .subscriptions
                        .iter()
                        .map(|(subscription_id, record)| SubscriptionDto {
                            connection: record.connection.to_string(),
                            session: record.session.to_string(),
                            characteristic: record.characteristic.to_string(),
                            subscription: subscription_id.to_string(),
                        })
                        .collect()
                })
                .unwrap_or_default();
            subscriptions.sort_by(|left, right| left.subscription.cmp(&right.subscription));
            (scan, state.adapter.clone(), connections, subscriptions)
        };
        // The tracked snapshot is the live one; the host's field is the assembly-time
        // observation and would go stale after a radio change.
        let adapter = snapshot
            .as_ref()
            .map_or_else(AdapterDto::default, AdapterDto::from);
        drop(host);
        send_frame(
            tx,
            &ServerFrame::Hello {
                protocol_version: PROTOCOL_VERSION,
                contract_version,
                platform,
                adapter,
                client_id: client.to_owned(),
                scan,
                connections,
                subscriptions,
            },
        )
        .await;
    }

    pub(super) fn reattach(
        self: &Arc<Self>,
        current: &mut String,
        tx: &mpsc::Sender<ServerFrame>,
        requested: &str,
    ) -> Result<(), String> {
        if requested == current.as_str() {
            return Ok(());
        }
        if requested.is_empty() || requested.contains(char::is_whitespace) {
            return Err("invalid client id".to_owned());
        }
        let mut state = self.state.lock().unwrap();
        if state.leases.contains_key(requested) {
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
            if let Some(lease) = state.leases.get_mut(requested) {
                lease.sender = tx.clone();
                lease.connected = true;
                lease.generation += 1;
            }
        } else {
            let temporary = current.clone();
            let Some(lease) = state.leases.remove(temporary.as_str()) else {
                return Err("connection state is missing".to_owned());
            };
            state.leases.insert(requested.to_owned(), lease);
        }
        *current = requested.to_owned();
        Ok(())
    }
}
