//! Exhaustive routing for one carrier session.

use super::*;

pub(super) struct SessionContext<'a> {
    pub(super) daemon: &'a Arc<Daemon>,
    pub(super) slot: &'a OperationSlot,
    pub(super) current: &'a mut String,
    pub(super) lease_id: &'a mut u64,
    pub(super) session_token: u64,
    pub(super) close: &'a Arc<CloseFlag>,
    pub(super) tx: &'a mpsc::Sender<ServerFrame>,
    pub(super) hello: &'a mut bool,
}

pub(super) enum RequestError {
    Input(String),
    Host(Box<OperationFailure>),
}

impl From<String> for RequestError {
    fn from(message: String) -> Self {
        Self::Input(message)
    }
}

impl From<BlengError> for RequestError {
    fn from(error: BlengError) -> Self {
        Self::Host(Box::new(error.into()))
    }
}

impl From<LaneSubmissionError> for RequestError {
    fn from(error: LaneSubmissionError) -> Self {
        Self::Host(Box::new(error.into()))
    }
}

impl SessionContext<'_> {
    pub(super) async fn wait<T: Send + 'static>(
        &self,
        op: Result<Arc<bleng::Operation<T>>, BlengError>,
    ) -> Result<T, BlengError> {
        self.slot.wait(self.daemon, op, OPERATION_TIMEOUT_MS).await
    }

    pub(super) fn connection(&self, raw: &str) -> Result<ConnectionId, String> {
        let value = parse_id("connection", raw)?;
        if !self
            .daemon
            .owns_connection(self.current, *self.lease_id, value)
        {
            return Err(format!("connection {value} is not owned by this lease"));
        }
        Ok(ConnectionId { value })
    }

    pub(super) async fn dispatch(&mut self, request: ClientRequest) -> Control {
        if !*self.hello && !matches!(request, ClientRequest::Hello { .. }) {
            send_frame(
                self.tx,
                &ServerFrame::protocol_error("send hello before other requests"),
            )
            .await;
            return Control::Close;
        }
        let request_id = match &request {
            ClientRequest::Connect { request_id, .. } => request_id.clone(),
            _ => None,
        };
        match self.route(request).await {
            Ok(control) => control,
            Err(error) => {
                let frame = match error {
                    RequestError::Input(detail) => ServerFrame::request_error(detail),
                    RequestError::Host(failure) => {
                        ServerFrame::error(ErrorCategory::Host, *failure)
                    }
                };
                send_frame(self.tx, &frame.with_connect_id(request_id)).await;
                Control::Continue
            }
        }
    }

    async fn route(&mut self, request: ClientRequest) -> Result<Control, RequestError> {
        use ClientRequest::*;
        let daemon = self.daemon;
        let owner = self.current.as_str();
        let lease = *self.lease_id;
        let tx = self.tx;
        let frame = match request {
            Hello {
                protocol_version,
                client_id,
            } => return Ok(self.handshake(protocol_version, client_id).await),
            Status => {
                daemon.send_hello(tx, owner, lease, false).await;
                return Ok(Control::Continue);
            }
            Cancel {
                operation,
                request_id,
            } => {
                daemon
                    .cancel_operation(self.slot, owner, lease, tx, operation, request_id)
                    .await;
                return Ok(Control::Continue);
            }
            Quit => return Ok(Control::Quit),
            ScanStart { millis, filters } => {
                let options = filters.scan_options().map_err(|e| e.to_string())?;
                return Ok(daemon
                    .scan_start(
                        scan::ScanClient {
                            slot: self.slot,
                            current: owner,
                            lease_id: lease,
                            session_token: self.session_token,
                            tx,
                        },
                        millis,
                        options,
                    )
                    .await);
            }
            ScanWatch => {
                return Ok(daemon
                    .scan_watch(owner, lease, self.session_token, tx)
                    .await);
            }
            ScanStop => return Ok(daemon.scan_stop(self.slot, owner, lease, tx).await),
            Connect {
                peripheral,
                auto_connect,
                timeout_ms,
                request_id,
            } => {
                return self
                    .connect(&peripheral, auto_connect, timeout_ms, request_id)
                    .await;
            }
            Disconnect { connection } => {
                let id = parse_id("connection", &connection)?;
                return self
                    .disconnect(ConnectionId { value: id }, OPERATION_TIMEOUT_MS)
                    .await;
            }
            DiscoverGatt { connection } => {
                return self.discover(self.connection(&connection)?).await;
            }
            ReadCharacteristic {
                connection,
                session,
                characteristic,
            } => {
                self.read_attribute(
                    self.attribute(&connection, &session, &characteristic)?,
                    None,
                )
                .await?
            }
            WriteCharacteristic {
                connection,
                session,
                characteristic,
                value,
                write_type,
            } => {
                self.write_characteristic(
                    self.attribute(&connection, &session, &characteristic)?,
                    &value,
                    write_type,
                )
                .await?
            }
            ReadDescriptor {
                connection,
                session,
                characteristic,
                descriptor,
            } => {
                self.read_attribute(
                    self.attribute(&connection, &session, &characteristic)?,
                    Some(&descriptor),
                )
                .await?
            }
            WriteDescriptor {
                connection,
                session,
                characteristic,
                descriptor,
                value,
            } => {
                self.write_descriptor(
                    self.attribute(&connection, &session, &characteristic)?,
                    &descriptor,
                    &value,
                )
                .await?
            }
            Subscribe {
                connection,
                session,
                characteristic,
                mode,
            } => {
                return self
                    .subscribe(
                        self.attribute(&connection, &session, &characteristic)?,
                        mode,
                    )
                    .await;
            }
            Unsubscribe {
                connection,
                session,
                subscription,
            } => {
                self.unsubscribe(&connection, &session, &subscription)
                    .await?
            }
            ReadRssi { connection } => self.read_rssi(self.connection(&connection)?).await?,
            QueryMtu { connection } => self.mtu(self.connection(&connection)?, None).await?,
            RequestMtu { connection, mtu } => {
                self.mtu(self.connection(&connection)?, Some(mtu)).await?
            }
            QueryPhy { connection } => self.phy(self.connection(&connection)?, None).await?,
            RequestPhy {
                connection,
                preference,
            } => {
                self.phy(self.connection(&connection)?, Some(preference))
                    .await?
            }
            SetConnectionPriority {
                connection,
                priority,
            } => {
                self.set_priority(self.connection(&connection)?, priority)
                    .await?
            }
            RefreshGattCache { connection } => {
                return self.refresh_gatt(self.connection(&connection)?).await;
            }
            CreateBond {
                connection,
                pin,
                timeout_ms,
            } => {
                self.create_bond(self.connection(&connection)?, pin, timeout_ms)
                    .await?
            }
            RemoveBond { connection } => self.remove_bond(self.connection(&connection)?).await?,
            QueryDevices { kind, services } => self.devices(kind, &services).await?,
            AdoptPeripheral { key } => Self::adopt_key(key)?,
            AdoptPlatform { platform_id } => self.adopt_platform(platform_id).await?,
        };
        send_frame(tx, &frame).await;
        Ok(Control::Continue)
    }
}

pub(super) fn resolve_timeout(requested: Option<u32>, default_ms: u64) -> Result<u64, String> {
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
