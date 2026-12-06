//! The daemon's one request loop.

use super::*;

pub(super) struct SessionContext<'a> {
    pub(super) slot: &'a OperationSlot,
    pub(super) current: &'a mut String,
    pub(super) lease_id: &'a mut u64,
    pub(super) session_token: u64,
    pub(super) close: &'a Arc<CloseFlag>,
    pub(super) tx: &'a mpsc::Sender<ServerFrame>,
    pub(super) hello: &'a mut bool,
}

impl Daemon {
    fn require_lease_ownership(
        self: &Arc<Self>,
        owner: &str,
        lease_id: u64,
        request: &ClientRequest,
    ) -> Result<(), String> {
        let connection_str = match request {
            ClientRequest::Disconnect { connection }
            | ClientRequest::DiscoverGatt { connection }
            | ClientRequest::ReadCharacteristic { connection, .. }
            | ClientRequest::WriteCharacteristic { connection, .. }
            | ClientRequest::ReadDescriptor { connection, .. }
            | ClientRequest::WriteDescriptor { connection, .. }
            | ClientRequest::ReadRssi { connection }
            | ClientRequest::QueryMtu { connection }
            | ClientRequest::RequestMtu { connection, .. }
            | ClientRequest::SetConnectionPriority { connection, .. }
            | ClientRequest::RefreshGattCache { connection }
            | ClientRequest::CreateBond { connection, .. }
            | ClientRequest::RemoveBond { connection }
            | ClientRequest::Subscribe { connection, .. } => Some(connection.as_str()),
            ClientRequest::Unsubscribe {
                connection,
                subscription,
                ..
            } => {
                if let Ok(sub_id) = parse_id("subscription", subscription)
                    && !self.owns_subscription(owner, lease_id, sub_id)
                {
                    return Err(format!("subscription {sub_id} is not owned by this lease"));
                }
                Some(connection.as_str())
            }
            _ => None,
        };
        if let Some(connection) = connection_str
            && let Ok(conn_id) = parse_id("connection", connection)
            && !self.owns_connection(owner, lease_id, conn_id)
        {
            return Err(format!("connection {conn_id} is not owned by this lease"));
        }
        Ok(())
    }

    pub(super) async fn dispatch(
        self: &Arc<Self>,
        session: &mut SessionContext<'_>,
        request: ClientRequest,
    ) -> Control {
        let slot = session.slot;
        let current = &mut *session.current;
        let lease_id = &mut *session.lease_id;
        let session_token = session.session_token;
        let close = session.close;
        let tx = session.tx;
        let hello = &mut *session.hello;
        let bleng = &self.bleng;
        match request {
            ClientRequest::Hello {
                protocol_version,
                client_id,
            } => {
                if *hello {
                    send_frame(
                        tx,
                        &ServerFrame::protocol_error("hello handshake already completed"),
                    )
                    .await;
                    return Control::Close;
                }
                if protocol_version != PROTOCOL_VERSION {
                    send_frame(
                        tx,
                        &ServerFrame::protocol_error(format!(
                            "unsupported protocol version {protocol_version}; server speaks {PROTOCOL_VERSION}"
                        )),
                    )
                    .await;
                    return Control::Close;
                }
                let reattach = client_id.is_some();
                if let Some(requested) = client_id {
                    match self.reattach(current, *lease_id, session_token, close, tx, &requested) {
                        Ok(active_lease_id) => *lease_id = active_lease_id,
                        Err(detail) => {
                            send_frame(tx, &ServerFrame::identity_error(detail)).await;
                            return Control::Close;
                        }
                    }
                }
                *hello = true;
                self.log(
                    "client.hello",
                    &format!("id={current} version={protocol_version} reattach={reattach}"),
                );
                self.send_hello(tx, current.as_str(), *lease_id, true).await;
                Control::Continue
            }
            rest => {
                if !*hello {
                    send_frame(
                        tx,
                        &ServerFrame::protocol_error("send hello before other requests"),
                    )
                    .await;
                    return Control::Close;
                }
                let active_lease_id = *lease_id;
                if let Err(detail) =
                    self.require_lease_ownership(current.as_str(), active_lease_id, &rest)
                {
                    send_request_error(tx, detail).await;
                    return Control::Continue;
                }
                match rest {
                    ClientRequest::Status => {
                        self.send_hello(tx, current.as_str(), active_lease_id, false)
                            .await;
                        Control::Continue
                    }
                    ClientRequest::Cancel { operation } => {
                        self.cancel_operation(
                            slot,
                            current.as_str(),
                            active_lease_id,
                            tx,
                            operation,
                        )
                        .await;
                        Control::Continue
                    }
                    ClientRequest::ScanStart { millis, filters } => {
                        let options = match filters.scan_options() {
                            Ok(options) => options,
                            Err(detail) => {
                                send_request_error(tx, detail.to_string()).await;
                                return Control::Continue;
                            }
                        };
                        self.scan_start(
                            slot,
                            current.as_str(),
                            active_lease_id,
                            session_token,
                            tx,
                            millis,
                            options,
                        )
                        .await
                    }
                    ClientRequest::ScanWatch => {
                        self.scan_watch(current.as_str(), active_lease_id, tx).await
                    }
                    ClientRequest::ScanStop => {
                        self.scan_stop(slot, current.as_str(), active_lease_id, tx)
                            .await
                    }
                    ClientRequest::Connect {
                        peripheral,
                        auto_connect,
                        timeout_ms,
                    } => {
                        let peripheral = match parse_id("peripheral", &peripheral) {
                            Ok(value) => value,
                            Err(detail) => {
                                send_request_error(tx, detail).await;
                                return Control::Continue;
                            }
                        };
                        let default_timeout = if auto_connect {
                            AUTO_CONNECT_TIMEOUT_MS
                        } else {
                            OPERATION_TIMEOUT_MS
                        };
                        let timeout_ms = match resolve_timeout(timeout_ms, default_timeout) {
                            Ok(ms) => ms,
                            Err(detail) => {
                                send_request_error(tx, detail).await;
                                return Control::Continue;
                            }
                        };
                        let handoff = match bleng
                            .begin_connect_lane(PeripheralId { value: peripheral }, auto_connect)
                        {
                            Ok(handoff) => handoff,
                            Err(error) => {
                                send_host_error(tx, error).await;
                                return Control::Continue;
                            }
                        };
                        let operation = handoff.operation;
                        let lane = handoff.lane;
                        if auto_connect {
                            let auto_id = match self.register_auto_connect(
                                current.as_str(),
                                active_lease_id,
                                operation.cancel_handle(),
                            ) {
                                Ok(auto_id) => auto_id,
                                Err(leases::AutoConnectRegisterError::LeaseGone) => {
                                    let daemon = Arc::clone(self);
                                    let cancel = operation.cancel_handle();
                                    self.spawn_tracked(async move {
                                        let _ = cancel.cancel().await;
                                        if let Ok(connection) =
                                            operation.wait(OPERATION_TIMEOUT_MS).await
                                        {
                                            daemon.spawn_teardown(Teardown {
                                                connections: vec![connection.value],
                                                subscriptions: Vec::new(),
                                                auto_connects: Vec::new(),
                                            });
                                        }
                                    });
                                    return Control::Close;
                                }
                                Err(leases::AutoConnectRegisterError::LimitReached) => {
                                    let daemon = Arc::clone(self);
                                    let cancel = operation.cancel_handle();
                                    self.spawn_tracked(async move {
                                        let _ = cancel.cancel().await;
                                        if let Ok(connection) =
                                            operation.wait(OPERATION_TIMEOUT_MS).await
                                        {
                                            daemon.spawn_teardown(Teardown {
                                                connections: vec![connection.value],
                                                subscriptions: Vec::new(),
                                                auto_connects: Vec::new(),
                                            });
                                        }
                                    });
                                    send_request_error(
                                        tx,
                                        format!(
                                            "at most {MAX_AUTO_CONNECTS_PER_LEASE} concurrent auto-connects per lease"
                                        ),
                                    )
                                    .await;
                                    return Control::Continue;
                                }
                            };
                            let daemon = Arc::clone(self);
                            let owner = current.clone();
                            self.spawn_tracked(async move {
                                let waited = operation.wait(timeout_ms).await;
                                daemon.remove_auto_connect(&owner, active_lease_id, auto_id);
                                match waited {
                                    Ok(connection) => {
                                        let frame = ServerFrame::Connected {
                                            connection: connection.value.to_string(),
                                        };
                                        match daemon.record_connection_and_send(
                                            &owner,
                                            active_lease_id,
                                            connection.value,
                                            frame,
                                        ) {
                                            LeaseSend::Sent | LeaseSend::Unavailable => {
                                                daemon.log(
                                                    "connect",
                                                    &format!(
                                                        "id={owner} connection={} auto_connect=true",
                                                        connection.value
                                                    ),
                                                );
                                                daemon.spawn_connection_watcher(
                                                    owner,
                                                    active_lease_id,
                                                    connection.value,
                                                    lane,
                                                );
                                            }
                                            LeaseSend::Overflowed => {
                                                daemon
                                                    .handle_overflow(vec![(
                                                        owner,
                                                        active_lease_id,
                                                    )])
                                                    .await;
                                            }
                                            LeaseSend::Gone => {
                                                daemon.spawn_teardown(Teardown {
                                                    connections: vec![connection.value],
                                                    subscriptions: Vec::new(),
                                                    auto_connects: Vec::new(),
                                                });
                                            }
                                        }
                                    }
                                    Err(error) => {
                                        if matches!(error, BlengError::Timeout) {
                                            let cleanup_daemon = Arc::clone(&daemon);
                                            let cancel = operation.cancel_handle();
                                            daemon.spawn_tracked(async move {
                                                let _ = cancel.cancel().await;
                                                if let Ok(connection) =
                                                    operation.wait(OPERATION_TIMEOUT_MS).await
                                                {
                                                    cleanup_daemon.spawn_teardown(Teardown {
                                                        connections: vec![connection.value],
                                                        subscriptions: Vec::new(),
                                                        auto_connects: Vec::new(),
                                                    });
                                                }
                                            });
                                        }
                                        daemon.log(
                                            "connect.failed",
                                            &format!("id={owner} auto_connect=true error={error}"),
                                        );
                                        let frame =
                                            ServerFrame::error(ErrorCategory::Host, error.into());
                                        if matches!(
                                            daemon.send_to_lease(&owner, active_lease_id, frame),
                                            LeaseSend::Overflowed
                                        ) {
                                            daemon
                                                .handle_overflow(vec![(owner, active_lease_id)])
                                                .await;
                                        }
                                    }
                                }
                            });
                            return Control::Continue;
                        }
                        let waited = self
                            .wait_operation_with_reaper(
                                slot,
                                Arc::clone(&operation),
                                timeout_ms,
                                |daemon, connection| async move {
                                    daemon.spawn_teardown(Teardown {
                                        connections: vec![connection.value],
                                        subscriptions: Vec::new(),
                                        auto_connects: Vec::new(),
                                    });
                                },
                            )
                            .await;
                        match waited {
                            Ok(connection) => {
                                let frame = ServerFrame::Connected {
                                    connection: connection.value.to_string(),
                                };
                                match self.record_connection_and_send(
                                    current.as_str(),
                                    active_lease_id,
                                    connection.value,
                                    frame,
                                ) {
                                    LeaseSend::Sent | LeaseSend::Unavailable => {
                                        self.log(
                                            "connect",
                                            &format!(
                                                "id={current} connection={} auto_connect=false",
                                                connection.value
                                            ),
                                        );
                                        self.spawn_connection_watcher(
                                            current.to_owned(),
                                            active_lease_id,
                                            connection.value,
                                            lane,
                                        );
                                    }
                                    LeaseSend::Overflowed => {
                                        let daemon = Arc::clone(self);
                                        let owner = current.clone();
                                        self.spawn_tracked(async move {
                                            daemon
                                                .handle_overflow(vec![(owner, active_lease_id)])
                                                .await;
                                        });
                                        return Control::Close;
                                    }
                                    LeaseSend::Gone => {
                                        self.spawn_teardown(Teardown {
                                            connections: vec![connection.value],
                                            subscriptions: Vec::new(),
                                            auto_connects: Vec::new(),
                                        });
                                        return Control::Close;
                                    }
                                }
                            }
                            Err(error) => {
                                self.log("connect.failed", &format!("id={current} error={error}"));
                                send_host_error(tx, error).await;
                            }
                        }
                        Control::Continue
                    }
                    ClientRequest::Disconnect { connection } => {
                        let connection_id = match parse_id("connection", &connection) {
                            Ok(value) => value,
                            Err(detail) => {
                                send_request_error(tx, detail).await;
                                return Control::Continue;
                            }
                        };
                        match slot
                            .wait(
                                bleng.begin_disconnect(ConnectionId {
                                    value: connection_id,
                                }),
                                OPERATION_TIMEOUT_MS,
                            )
                            .await
                        {
                            Ok(()) => {
                                self.drop_connection(
                                    current.as_str(),
                                    active_lease_id,
                                    connection_id,
                                );
                                self.log(
                                    "disconnect",
                                    &format!("id={current} connection={connection_id}"),
                                );
                                send_frame(
                                    tx,
                                    &ServerFrame::Disconnected {
                                        connection: connection_id.to_string(),
                                    },
                                )
                                .await;
                            }
                            Err(error) => {
                                self.log(
                                    "disconnect.failed",
                                    &format!(
                                        "id={current} connection={connection_id} error={error}"
                                    ),
                                );
                                send_host_error(tx, error).await;
                            }
                        }
                        Control::Continue
                    }
                    ClientRequest::DiscoverGatt { connection } => {
                        let connection_id = match parse_id("connection", &connection) {
                            Ok(value) => value,
                            Err(detail) => {
                                send_request_error(tx, detail).await;
                                return Control::Continue;
                            }
                        };
                        match slot
                            .wait(
                                bleng.begin_discover_gatt(ConnectionId {
                                    value: connection_id,
                                }),
                                OPERATION_TIMEOUT_MS,
                            )
                            .await
                        {
                            Ok(database) => {
                                send_frame(
                                    tx,
                                    &ServerFrame::Gatt {
                                        connection: connection_id.to_string(),
                                        session: database.gatt_session_id.value.to_string(),
                                        services: database.services,
                                    },
                                )
                                .await;
                            }
                            Err(error) => send_host_error(tx, error).await,
                        }
                        Control::Continue
                    }
                    ClientRequest::ReadCharacteristic {
                        connection,
                        session,
                        characteristic,
                    } => {
                        let [connection_id, session_id, characteristic_id] = match parse_ids([
                            ("connection", &connection),
                            ("session", &session),
                            ("characteristic", &characteristic),
                        ]) {
                            Ok(ids) => ids,
                            Err(detail) => {
                                send_request_error(tx, detail).await;
                                return Control::Continue;
                            }
                        };
                        match slot
                            .wait(
                                bleng.begin_read_characteristic(
                                    ConnectionId {
                                        value: connection_id,
                                    },
                                    GattSessionId { value: session_id },
                                    GattCharacteristicId {
                                        value: characteristic_id,
                                    },
                                ),
                                OPERATION_TIMEOUT_MS,
                            )
                            .await
                        {
                            Ok(value) => {
                                send_frame(
                                    tx,
                                    &ServerFrame::Read {
                                        connection: connection_id.to_string(),
                                        session: session_id.to_string(),
                                        characteristic: characteristic_id.to_string(),
                                        value: base64_encode(&value),
                                    },
                                )
                                .await;
                            }
                            Err(error) => send_host_error(tx, error).await,
                        }
                        Control::Continue
                    }
                    ClientRequest::WriteCharacteristic {
                        connection,
                        session,
                        characteristic,
                        value,
                        write_type,
                    } => {
                        let [connection_id, session_id, characteristic_id] = match parse_ids([
                            ("connection", &connection),
                            ("session", &session),
                            ("characteristic", &characteristic),
                        ]) {
                            Ok(ids) => ids,
                            Err(detail) => {
                                send_request_error(tx, detail).await;
                                return Control::Continue;
                            }
                        };
                        let Some(bytes) = base64_decode(&value) else {
                            send_request_error(tx, "value must be base64").await;
                            return Control::Continue;
                        };
                        match slot
                            .wait(
                                bleng.begin_write_characteristic(
                                    ConnectionId {
                                        value: connection_id,
                                    },
                                    GattSessionId { value: session_id },
                                    GattCharacteristicId {
                                        value: characteristic_id,
                                    },
                                    bytes,
                                    write_type,
                                ),
                                OPERATION_TIMEOUT_MS,
                            )
                            .await
                        {
                            Ok(()) => {
                                send_frame(
                                    tx,
                                    &ServerFrame::Written {
                                        connection: connection_id.to_string(),
                                        session: session_id.to_string(),
                                        characteristic: characteristic_id.to_string(),
                                    },
                                )
                                .await;
                            }
                            Err(error) => send_host_error(tx, error).await,
                        }
                        Control::Continue
                    }
                    ClientRequest::ReadDescriptor {
                        connection,
                        session,
                        characteristic,
                        descriptor,
                    } => {
                        let [connection_id, session_id, characteristic_id, descriptor_id] =
                            match parse_ids([
                                ("connection", &connection),
                                ("session", &session),
                                ("characteristic", &characteristic),
                                ("descriptor", &descriptor),
                            ]) {
                                Ok(ids) => ids,
                                Err(detail) => {
                                    send_request_error(tx, detail).await;
                                    return Control::Continue;
                                }
                            };
                        match slot
                            .wait(
                                bleng.begin_read_descriptor(
                                    ConnectionId {
                                        value: connection_id,
                                    },
                                    GattSessionId { value: session_id },
                                    GattCharacteristicId {
                                        value: characteristic_id,
                                    },
                                    GattDescriptorId {
                                        value: descriptor_id,
                                    },
                                ),
                                OPERATION_TIMEOUT_MS,
                            )
                            .await
                        {
                            Ok(value) => {
                                send_frame(
                                    tx,
                                    &ServerFrame::DescriptorRead {
                                        connection: connection_id.to_string(),
                                        session: session_id.to_string(),
                                        characteristic: characteristic_id.to_string(),
                                        descriptor: descriptor_id.to_string(),
                                        value: base64_encode(&value),
                                    },
                                )
                                .await;
                            }
                            Err(error) => send_host_error(tx, error).await,
                        }
                        Control::Continue
                    }
                    ClientRequest::WriteDescriptor {
                        connection,
                        session,
                        characteristic,
                        descriptor,
                        value,
                    } => {
                        let [connection_id, session_id, characteristic_id, descriptor_id] =
                            match parse_ids([
                                ("connection", &connection),
                                ("session", &session),
                                ("characteristic", &characteristic),
                                ("descriptor", &descriptor),
                            ]) {
                                Ok(ids) => ids,
                                Err(detail) => {
                                    send_request_error(tx, detail).await;
                                    return Control::Continue;
                                }
                            };
                        let Some(bytes) = base64_decode(&value) else {
                            send_request_error(tx, "value must be base64").await;
                            return Control::Continue;
                        };
                        match slot
                            .wait(
                                bleng.begin_write_descriptor(
                                    ConnectionId {
                                        value: connection_id,
                                    },
                                    GattSessionId { value: session_id },
                                    GattCharacteristicId {
                                        value: characteristic_id,
                                    },
                                    GattDescriptorId {
                                        value: descriptor_id,
                                    },
                                    bytes,
                                ),
                                OPERATION_TIMEOUT_MS,
                            )
                            .await
                        {
                            Ok(()) => {
                                send_frame(
                                    tx,
                                    &ServerFrame::DescriptorWritten {
                                        connection: connection_id.to_string(),
                                        session: session_id.to_string(),
                                        characteristic: characteristic_id.to_string(),
                                        descriptor: descriptor_id.to_string(),
                                    },
                                )
                                .await;
                            }
                            Err(error) => send_host_error(tx, error).await,
                        }
                        Control::Continue
                    }
                    ClientRequest::ReadRssi { connection } => {
                        let connection_id = match parse_id("connection", &connection) {
                            Ok(value) => value,
                            Err(detail) => {
                                send_request_error(tx, detail).await;
                                return Control::Continue;
                            }
                        };
                        match slot
                            .wait(
                                bleng.begin_read_rssi(ConnectionId {
                                    value: connection_id,
                                }),
                                OPERATION_TIMEOUT_MS,
                            )
                            .await
                        {
                            Ok(rssi) => {
                                send_frame(
                                    tx,
                                    &ServerFrame::Rssi {
                                        connection: connection_id.to_string(),
                                        rssi,
                                    },
                                )
                                .await;
                            }
                            Err(error) => send_host_error(tx, error).await,
                        }
                        Control::Continue
                    }
                    ClientRequest::QueryMtu { connection } => {
                        let connection_id = match parse_id("connection", &connection) {
                            Ok(value) => value,
                            Err(detail) => {
                                send_request_error(tx, detail).await;
                                return Control::Continue;
                            }
                        };
                        match slot
                            .wait(
                                bleng.begin_query_mtu(ConnectionId {
                                    value: connection_id,
                                }),
                                OPERATION_TIMEOUT_MS,
                            )
                            .await
                        {
                            Ok(info) => {
                                send_frame(tx, &mtu_frame(connection_id, info)).await;
                            }
                            Err(error) => send_host_error(tx, error).await,
                        }
                        Control::Continue
                    }
                    ClientRequest::RequestMtu { connection, mtu } => {
                        let connection_id = match parse_id("connection", &connection) {
                            Ok(value) => value,
                            Err(detail) => {
                                send_request_error(tx, detail).await;
                                return Control::Continue;
                            }
                        };
                        match slot
                            .wait(
                                bleng.begin_request_mtu(
                                    ConnectionId {
                                        value: connection_id,
                                    },
                                    mtu,
                                ),
                                OPERATION_TIMEOUT_MS,
                            )
                            .await
                        {
                            Ok(info) => {
                                send_frame(tx, &mtu_frame(connection_id, info)).await;
                            }
                            Err(error) => send_host_error(tx, error).await,
                        }
                        Control::Continue
                    }
                    ClientRequest::SetConnectionPriority {
                        connection,
                        priority,
                    } => {
                        let connection_id = match parse_id("connection", &connection) {
                            Ok(value) => value,
                            Err(detail) => {
                                send_request_error(tx, detail).await;
                                return Control::Continue;
                            }
                        };
                        match slot
                            .wait(
                                bleng.begin_set_connection_priority(
                                    ConnectionId {
                                        value: connection_id,
                                    },
                                    priority,
                                ),
                                OPERATION_TIMEOUT_MS,
                            )
                            .await
                        {
                            Ok(()) => {
                                send_frame(
                                    tx,
                                    &ServerFrame::PrioritySet {
                                        connection: connection_id.to_string(),
                                        priority,
                                    },
                                )
                                .await;
                            }
                            Err(error) => send_host_error(tx, error).await,
                        }
                        Control::Continue
                    }
                    ClientRequest::RefreshGattCache { connection } => {
                        let connection_id = match parse_id("connection", &connection) {
                            Ok(value) => value,
                            Err(detail) => {
                                send_request_error(tx, detail).await;
                                return Control::Continue;
                            }
                        };
                        match slot
                            .wait(
                                bleng.begin_refresh_gatt_cache(ConnectionId {
                                    value: connection_id,
                                }),
                                OPERATION_TIMEOUT_MS,
                            )
                            .await
                        {
                            Ok(()) => {
                                send_frame(
                                    tx,
                                    &ServerFrame::GattCacheRefreshed {
                                        connection: connection_id.to_string(),
                                    },
                                )
                                .await;
                            }
                            Err(error) => send_host_error(tx, error).await,
                        }
                        Control::Continue
                    }
                    ClientRequest::CreateBond {
                        connection,
                        pin,
                        timeout_ms,
                    } => {
                        let connection_id = match parse_id("connection", &connection) {
                            Ok(value) => value,
                            Err(detail) => {
                                send_request_error(tx, detail).await;
                                return Control::Continue;
                            }
                        };
                        let timeout_ms = match resolve_timeout(timeout_ms, BOND_TIMEOUT_MS) {
                            Ok(ms) => ms,
                            Err(detail) => {
                                send_request_error(tx, detail).await;
                                return Control::Continue;
                            }
                        };
                        match slot
                            .wait(
                                bleng.begin_create_bond(
                                    ConnectionId {
                                        value: connection_id,
                                    },
                                    pin,
                                ),
                                timeout_ms,
                            )
                            .await
                        {
                            Ok(state) => {
                                send_frame(
                                    tx,
                                    &ServerFrame::BondState {
                                        connection: connection_id.to_string(),
                                        state,
                                    },
                                )
                                .await;
                            }
                            Err(error) => send_host_error(tx, error).await,
                        }
                        Control::Continue
                    }
                    ClientRequest::RemoveBond { connection } => {
                        let connection_id = match parse_id("connection", &connection) {
                            Ok(value) => value,
                            Err(detail) => {
                                send_request_error(tx, detail).await;
                                return Control::Continue;
                            }
                        };
                        match slot
                            .wait(
                                bleng.begin_remove_bond(ConnectionId {
                                    value: connection_id,
                                }),
                                OPERATION_TIMEOUT_MS,
                            )
                            .await
                        {
                            Ok(state) => {
                                send_frame(
                                    tx,
                                    &ServerFrame::BondState {
                                        connection: connection_id.to_string(),
                                        state,
                                    },
                                )
                                .await;
                            }
                            Err(error) => send_host_error(tx, error).await,
                        }
                        Control::Continue
                    }
                    ClientRequest::QueryDevices { kind, services } => {
                        let uuids = match canonical_uuids(&services) {
                            Ok(uuids) => uuids,
                            Err(detail) => {
                                send_request_error(tx, detail).await;
                                return Control::Continue;
                            }
                        };
                        match slot
                            .wait(bleng.begin_query_devices(kind, uuids), OPERATION_TIMEOUT_MS)
                            .await
                        {
                            Ok(devices) => {
                                send_frame(
                                    tx,
                                    &ServerFrame::Devices {
                                        kind,
                                        devices: devices.clone(),
                                    },
                                )
                                .await;
                            }
                            Err(error) => send_host_error(tx, error).await,
                        }
                        Control::Continue
                    }
                    ClientRequest::AdoptPeripheral { key } => {
                        match parse_id("key", &key) {
                            Ok(_) => {
                                send_frame(
                                    tx,
                                    &ServerFrame::PeripheralAdopted {
                                        peripheral: key,
                                        source: AdoptSource::Key,
                                    },
                                )
                                .await;
                            }
                            Err(detail) => send_request_error(tx, detail).await,
                        }
                        Control::Continue
                    }
                    ClientRequest::AdoptPlatform { platform_id } => {
                        if platform_id.trim().is_empty() {
                            send_request_error(tx, "the platform identity is empty").await;
                            return Control::Continue;
                        }
                        match slot
                            .wait(
                                bleng.begin_adopt_platform(platform_id),
                                OPERATION_TIMEOUT_MS,
                            )
                            .await
                        {
                            Ok(id) => {
                                send_frame(
                                    tx,
                                    &ServerFrame::PeripheralAdopted {
                                        peripheral: id.value.to_string(),
                                        source: AdoptSource::Platform,
                                    },
                                )
                                .await;
                            }
                            Err(error) => send_host_error(tx, error).await,
                        }
                        Control::Continue
                    }
                    ClientRequest::Subscribe {
                        connection,
                        session,
                        characteristic,
                        mode,
                    } => {
                        let [connection_id, session_id, characteristic_id] = match parse_ids([
                            ("connection", &connection),
                            ("session", &session),
                            ("characteristic", &characteristic),
                        ]) {
                            Ok(ids) => ids,
                            Err(detail) => {
                                send_request_error(tx, detail).await;
                                return Control::Continue;
                            }
                        };
                        let handoff = match bleng.begin_enable_notifications_lane(
                            ConnectionId {
                                value: connection_id,
                            },
                            GattSessionId { value: session_id },
                            GattCharacteristicId {
                                value: characteristic_id,
                            },
                            mode,
                        ) {
                            Ok(handoff) => handoff,
                            Err(error) => {
                                send_host_error(tx, error).await;
                                return Control::Continue;
                            }
                        };
                        let operation = handoff.operation;
                        let delivery = handoff.delivery;
                        let waiting = self
                            .wait_operation_with_reaper(
                                slot,
                                Arc::clone(&operation),
                                OPERATION_TIMEOUT_MS,
                                move |daemon, subscription| async move {
                                    daemon.spawn_teardown(Teardown {
                                        connections: Vec::new(),
                                        subscriptions: vec![(
                                            subscription.subscription.value,
                                            connection_id,
                                            session_id,
                                        )],
                                        auto_connects: Vec::new(),
                                    });
                                },
                            )
                            .await;
                        match waiting {
                            Ok(subscription) => {
                                let frame = ServerFrame::Subscribed {
                                    connection: connection_id.to_string(),
                                    session: session_id.to_string(),
                                    characteristic: characteristic_id.to_string(),
                                    subscription: subscription.subscription.value.to_string(),
                                    actual_mode: subscription.actual_mode,
                                };
                                match self.record_subscription_and_send(
                                    current.as_str(),
                                    active_lease_id,
                                    subscription.subscription.value,
                                    connection_id,
                                    session_id,
                                    characteristic_id,
                                    frame,
                                ) {
                                    LeaseSend::Sent | LeaseSend::Unavailable => {
                                        self.spawn_notification_pump(
                                            current.to_owned(),
                                            active_lease_id,
                                            connection_id,
                                            session_id,
                                            characteristic_id,
                                            subscription.subscription.value,
                                            delivery,
                                        );
                                    }
                                    LeaseSend::Overflowed => {
                                        let daemon = Arc::clone(self);
                                        let owner = current.clone();
                                        self.spawn_tracked(async move {
                                            daemon
                                                .handle_overflow(vec![(owner, active_lease_id)])
                                                .await;
                                        });
                                        return Control::Close;
                                    }
                                    LeaseSend::Gone => {
                                        self.spawn_teardown(Teardown {
                                            connections: Vec::new(),
                                            subscriptions: vec![(
                                                subscription.subscription.value,
                                                connection_id,
                                                session_id,
                                            )],
                                            auto_connects: Vec::new(),
                                        });
                                        return Control::Close;
                                    }
                                }
                            }
                            Err(error) => {
                                send_host_error(tx, error).await;
                            }
                        }
                        Control::Continue
                    }
                    ClientRequest::Unsubscribe {
                        connection,
                        session,
                        subscription,
                    } => {
                        let [connection_id, session_id, subscription_id] = match parse_ids([
                            ("connection", &connection),
                            ("session", &session),
                            ("subscription", &subscription),
                        ]) {
                            Ok(ids) => ids,
                            Err(detail) => {
                                send_request_error(tx, detail).await;
                                return Control::Continue;
                            }
                        };
                        match slot
                            .wait(
                                bleng.begin_disable_notifications(
                                    ConnectionId {
                                        value: connection_id,
                                    },
                                    GattSessionId { value: session_id },
                                    SubscriptionId {
                                        value: subscription_id,
                                    },
                                ),
                                OPERATION_TIMEOUT_MS,
                            )
                            .await
                        {
                            Ok(()) => {
                                self.drop_subscription(
                                    current.as_str(),
                                    active_lease_id,
                                    subscription_id,
                                );
                                send_frame(
                                    tx,
                                    &ServerFrame::Unsubscribed {
                                        subscription: subscription_id.to_string(),
                                    },
                                )
                                .await;
                            }
                            Err(error) => send_host_error(tx, error).await,
                        }
                        Control::Continue
                    }
                    ClientRequest::Quit => Control::Quit,
                    ClientRequest::Hello { .. } => unreachable!("hello is handled above"),
                }
            }
        }
    }
}

fn resolve_timeout(requested: Option<u32>, default_ms: u64) -> Result<u64, String> {
    let Some(ms) = requested else {
        return Ok(default_ms);
    };
    let ms = u64::from(ms);
    if !(1..=MAX_OPERATION_TIMEOUT_MS).contains(&ms) {
        return Err(format!(
            "timeoutMs must be between 1 and {MAX_OPERATION_TIMEOUT_MS}"
        ));
    }
    Ok(ms)
}
