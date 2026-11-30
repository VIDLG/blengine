//! The daemon's one request loop.
//!
//! Every carrier (a Unix socket, stdio, a WebSocket, the in-process pipe) reaches this same
//! `match`: the frame vocabulary, the request/lease rules and the "kill the session on overflow"
//! decisions live here exactly once. The module exists so `serve/mod.rs` stays a readable map of
//! the session (`Daemon`, its lease state, hello/reattach) instead of a 2 500-line file.

use super::*;

impl Daemon {
    pub(super) async fn dispatch(
        self: &Arc<Self>,
        current: &mut String,
        tx: &mpsc::Sender<ServerFrame>,
        hello: &mut bool,
        request: ClientRequest,
    ) -> Control {
        match request {
            ClientRequest::Hello {
                protocol_version,
                client_id,
            } => {
                if protocol_version != PROTOCOL_VERSION {
                    send_frame(
                        tx,
                        &ServerFrame::Error {
                            category: ErrorCategoryDto::Protocol,
                            code: None,
                            message: format!(
                                "unsupported protocol version {protocol_version}; server speaks {PROTOCOL_VERSION}"
                            ),
                        },
                    )
                    .await;
                    return Control::Close;
                }
                let reattach = client_id.is_some();
                if let Some(requested) = client_id
                    && let Err(detail) = self.reattach(current, tx, &requested)
                {
                    send_frame(
                        tx,
                        &ServerFrame::Error {
                            category: ErrorCategoryDto::Identity,
                            code: None,
                            message: detail,
                        },
                    )
                    .await;
                    return Control::Close;
                }
                *hello = true;
                self.log(
                    "client.hello",
                    &format!("id={current} version={protocol_version} reattach={reattach}"),
                );
                self.send_hello(tx, current.as_str()).await;
                Control::Continue
            }
            rest => {
                if !*hello {
                    send_frame(
                        tx,
                        &ServerFrame::Error {
                            category: ErrorCategoryDto::Protocol,
                            code: None,
                            message: "send hello before other requests".to_owned(),
                        },
                    )
                    .await;
                    return Control::Close;
                }
                match rest {
                    ClientRequest::Status => {
                        self.send_hello(tx, current.as_str()).await;
                        Control::Continue
                    }
                    ClientRequest::Cancel { .. } => {
                        // Reaching dispatch means nothing was in flight: the session loop
                        // answers a cancel that arrives while an operation is still waiting.
                        send_frame(
                            tx,
                            &ServerFrame::CancelResult {
                                operation: None,
                                cancelled: false,
                            },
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
                        self.scan_start(current.as_str(), tx, millis, options).await
                    }
                    ClientRequest::ScanWatch => self.scan_watch(current.as_str(), tx).await,
                    ClientRequest::ScanStop => self.scan_stop(current.as_str(), tx).await,
                    ClientRequest::Connect {
                        peripheral,
                        auto_connect,
                    } => {
                        let peripheral = match parse_id("peripheral", &peripheral) {
                            Ok(value) => value,
                            Err(detail) => {
                                send_request_error(tx, detail).await;
                                return Control::Continue;
                            }
                        };
                        let handoff = {
                            let host = self.host.lock().await;
                            if auto_connect {
                                host.begin_auto_connect(peripheral)
                            } else {
                                host.begin_connect(peripheral)
                            }
                        };
                        let handoff = match handoff {
                            Ok(handoff) => handoff,
                            Err(error) => {
                                send_host_error(tx, &error).await;
                                return Control::Continue;
                            }
                        };
                        let operation = handoff.operation;
                        let lane = handoff.lane;
                        let recorded = self
                            .slot
                            .record(OperationKindDto::Connect, Arc::clone(&operation));
                        let waited = operation.wait(OPERATION_TIMEOUT_MS).await;
                        drop(recorded);
                        match waited {
                            Ok(connection) => {
                                // `auto_connect` is in the line on purpose: it is the one part of the
                                // request a caller cannot observe afterwards (the link looks the same),
                                // so a radio run needs it to prove the standing flag was carried.
                                self.log(
                                    "connect",
                                    &format!(
                                        "id={current} connection={} auto_connect={auto_connect}",
                                        connection.value
                                    ),
                                );
                                self.record_connection(current.as_str(), connection.value);
                                send_frame(
                                    tx,
                                    &ServerFrame::Connected {
                                        connection: connection.value.to_string(),
                                    },
                                )
                                .await;
                                self.spawn_connection_watcher(
                                    current.to_owned(),
                                    connection.value,
                                    lane,
                                );
                            }
                            Err(error) => {
                                self.log("connect.failed", &format!("id={current} error={error}"));
                                send_frame(
                                    tx,
                                    &ServerFrame::Error {
                                        category: ErrorCategoryDto::Connect,
                                        code: None,
                                        message: error.to_string(),
                                    },
                                )
                                .await;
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
                        // Remove it from bookkeeping before submitting, so the end
                        // watcher does not report our own disconnect as passive.
                        self.drop_connection(current.as_str(), connection_id);
                        let result = {
                            let host = self.host.lock().await;
                            host.disconnect(connection_id, OPERATION_TIMEOUT_MS).await
                        };
                        match result {
                            Ok(()) => {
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
                                send_host_error(tx, &error).await;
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
                        let result = {
                            let host = self.host.lock().await;
                            host.discover_gatt(connection_id, OPERATION_TIMEOUT_MS)
                                .await
                        };
                        match result {
                            Ok(database) => {
                                send_frame(
                                    tx,
                                    &ServerFrame::Gatt {
                                        connection: connection_id.to_string(),
                                        session: database.gatt_session_id.value.to_string(),
                                        services: project_gatt(&database),
                                    },
                                )
                                .await;
                            }
                            Err(error) => send_host_error(tx, &error).await,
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
                        let result = {
                            let host = self.host.lock().await;
                            host.read_characteristic(
                                connection_id,
                                session_id,
                                characteristic_id,
                                OPERATION_TIMEOUT_MS,
                            )
                            .await
                        };
                        match result {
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
                            Err(error) => send_host_error(tx, &error).await,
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
                        let result = {
                            let host = self.host.lock().await;
                            host.write_characteristic(
                                connection_id,
                                session_id,
                                characteristic_id,
                                bytes,
                                write_type.into(),
                                OPERATION_TIMEOUT_MS,
                            )
                            .await
                        };
                        match result {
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
                            Err(error) => send_host_error(tx, &error).await,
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
                        let result = {
                            let host = self.host.lock().await;
                            host.read_descriptor(
                                connection_id,
                                session_id,
                                characteristic_id,
                                descriptor_id,
                                OPERATION_TIMEOUT_MS,
                            )
                            .await
                        };
                        match result {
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
                            Err(error) => send_host_error(tx, &error).await,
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
                        let result = {
                            let host = self.host.lock().await;
                            host.write_descriptor(
                                connection_id,
                                session_id,
                                characteristic_id,
                                descriptor_id,
                                bytes,
                                OPERATION_TIMEOUT_MS,
                            )
                            .await
                        };
                        match result {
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
                            Err(error) => send_host_error(tx, &error).await,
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
                        let result = {
                            let host = self.host.lock().await;
                            host.read_rssi(connection_id, OPERATION_TIMEOUT_MS).await
                        };
                        match result {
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
                            Err(error) => send_host_error(tx, &error).await,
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
                        let result = {
                            let host = self.host.lock().await;
                            host.query_mtu(connection_id, OPERATION_TIMEOUT_MS).await
                        };
                        match result {
                            Ok(info) => {
                                send_frame(tx, &mtu_frame(connection_id, info)).await;
                            }
                            Err(error) => send_host_error(tx, &error).await,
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
                        let result = {
                            let host = self.host.lock().await;
                            host.request_mtu(connection_id, mtu, OPERATION_TIMEOUT_MS)
                                .await
                        };
                        match result {
                            Ok(info) => {
                                send_frame(tx, &mtu_frame(connection_id, info)).await;
                            }
                            Err(error) => send_host_error(tx, &error).await,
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
                        let priority = priority.into();
                        let result = {
                            let host = self.host.lock().await;
                            host.set_connection_priority(
                                connection_id,
                                priority,
                                OPERATION_TIMEOUT_MS,
                            )
                            .await
                        };
                        match result {
                            Ok(()) => {
                                send_frame(
                                    tx,
                                    &ServerFrame::PrioritySet {
                                        connection: connection_id.to_string(),
                                        priority: priority.into(),
                                    },
                                )
                                .await;
                            }
                            Err(error) => send_host_error(tx, &error).await,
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
                        let result = {
                            let host = self.host.lock().await;
                            host.refresh_gatt_cache(connection_id, OPERATION_TIMEOUT_MS)
                                .await
                        };
                        match result {
                            Ok(()) => {
                                send_frame(
                                    tx,
                                    &ServerFrame::GattCacheRefreshed {
                                        connection: connection_id.to_string(),
                                    },
                                )
                                .await;
                            }
                            Err(error) => send_host_error(tx, &error).await,
                        }
                        Control::Continue
                    }
                    ClientRequest::CreateBond { connection, pin } => {
                        let connection_id = match parse_id("connection", &connection) {
                            Ok(value) => value,
                            Err(detail) => {
                                send_request_error(tx, detail).await;
                                return Control::Continue;
                            }
                        };
                        let result = {
                            let host = self.host.lock().await;
                            host.create_bond(connection_id, pin, OPERATION_TIMEOUT_MS)
                                .await
                        };
                        match result {
                            Ok(state) => {
                                send_frame(
                                    tx,
                                    &ServerFrame::BondState {
                                        connection: connection_id.to_string(),
                                        state: state.into(),
                                    },
                                )
                                .await;
                            }
                            Err(error) => send_host_error(tx, &error).await,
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
                        let result = {
                            let host = self.host.lock().await;
                            host.remove_bond(connection_id, OPERATION_TIMEOUT_MS).await
                        };
                        match result {
                            Ok(state) => {
                                send_frame(
                                    tx,
                                    &ServerFrame::BondState {
                                        connection: connection_id.to_string(),
                                        state: state.into(),
                                    },
                                )
                                .await;
                            }
                            Err(error) => send_host_error(tx, &error).await,
                        }
                        Control::Continue
                    }
                    ClientRequest::AssociateCompanion {
                        service_uuids,
                        display_name,
                    } => {
                        let uuids = match canonical_uuids(&service_uuids) {
                            Ok(uuids) => uuids,
                            Err(detail) => {
                                send_request_error(tx, detail).await;
                                return Control::Continue;
                            }
                        };
                        let result = {
                            let host = self.host.lock().await;
                            host.associate_companion(uuids, display_name, OPERATION_TIMEOUT_MS)
                                .await
                        };
                        match result {
                            Ok(()) => {
                                send_frame(tx, &ServerFrame::CompanionAssociated).await;
                            }
                            Err(error) => send_host_error(tx, &error).await,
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
                        let kind: DeviceQueryKind = kind.into();
                        let result = {
                            let host = self.host.lock().await;
                            host.query_devices(kind, uuids, OPERATION_TIMEOUT_MS).await
                        };
                        match result {
                            Ok(devices) => {
                                send_frame(
                                    tx,
                                    &ServerFrame::Devices {
                                        kind: kind.into(),
                                        devices: devices.iter().map(DeviceDto::from).collect(),
                                    },
                                )
                                .await;
                            }
                            Err(error) => send_host_error(tx, &error).await,
                        }
                        Control::Continue
                    }
                    ClientRequest::AdoptPeripheral { key } => {
                        // The receipt is the platform's answer at the *request* boundary: a key is
                        // an owner-scoped decimal id, and a malformed one is refused before any
                        // command reaches the engine. Nothing is connected here.
                        match parse_id("key", &key) {
                            Ok(_) => {
                                send_frame(
                                    tx,
                                    &ServerFrame::PeripheralAdopted {
                                        peripheral: key,
                                        source: AdoptSourceDto::Key,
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
                        let result = {
                            let host = self.host.lock().await;
                            host.adopt_platform(platform_id, OPERATION_TIMEOUT_MS).await
                        };
                        match result {
                            Ok(id) => {
                                send_frame(
                                    tx,
                                    &ServerFrame::PeripheralAdopted {
                                        peripheral: id.value.to_string(),
                                        source: AdoptSourceDto::Platform,
                                    },
                                )
                                .await;
                            }
                            Err(error) => send_host_error(tx, &error).await,
                        }
                        Control::Continue
                    }
                    ClientRequest::SetAdapterEnabled { enabled } => {
                        let result = {
                            let host = self.host.lock().await;
                            host.set_adapter_enabled(enabled, OPERATION_TIMEOUT_MS)
                                .await
                        };
                        match result {
                            Ok(()) => {
                                send_frame(tx, &ServerFrame::AdapterSet { enabled }).await;
                            }
                            Err(error) => send_host_error(tx, &error).await,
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
                        let handoff = {
                            let host = self.host.lock().await;
                            host.begin_notifications(
                                connection_id,
                                session_id,
                                characteristic_id,
                                mode.into(),
                            )
                        };
                        let handoff = match handoff {
                            Ok(handoff) => handoff,
                            Err(error) => {
                                send_host_error(tx, &error).await;
                                return Control::Continue;
                            }
                        };
                        let operation = handoff.operation;
                        let delivery = handoff.delivery;
                        let recorded = self
                            .slot
                            .record(OperationKindDto::Subscribe, Arc::clone(&operation));
                        let waiting = operation.wait(OPERATION_TIMEOUT_MS).await;
                        drop(recorded);
                        match waiting {
                            Ok(subscription) => {
                                send_frame(
                                    tx,
                                    &ServerFrame::Subscribed {
                                        connection: connection_id.to_string(),
                                        session: session_id.to_string(),
                                        characteristic: characteristic_id.to_string(),
                                        subscription: subscription.subscription.value.to_string(),
                                        actual_mode: subscription.actual_mode.map(Into::into),
                                    },
                                )
                                .await;
                                self.record_subscription(
                                    current.as_str(),
                                    subscription.subscription.value,
                                    connection_id,
                                    session_id,
                                    characteristic_id,
                                );
                                self.spawn_notification_pump(
                                    current.to_owned(),
                                    connection_id,
                                    session_id,
                                    characteristic_id,
                                    subscription.subscription.value,
                                    delivery,
                                );
                            }
                            Err(error) => {
                                send_frame(
                                    tx,
                                    &ServerFrame::Error {
                                        category: ErrorCategoryDto::Notify,
                                        code: None,
                                        message: error.to_string(),
                                    },
                                )
                                .await;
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
                        let result = {
                            let host = self.host.lock().await;
                            host.disable_notifications(
                                connection_id,
                                session_id,
                                subscription_id,
                                OPERATION_TIMEOUT_MS,
                            )
                            .await
                        };
                        match result {
                            Ok(()) => {
                                self.drop_subscription(current.as_str(), subscription_id);
                                send_frame(
                                    tx,
                                    &ServerFrame::Unsubscribed {
                                        subscription: subscription_id.to_string(),
                                    },
                                )
                                .await;
                            }
                            Err(error) => send_host_error(tx, &error).await,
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
