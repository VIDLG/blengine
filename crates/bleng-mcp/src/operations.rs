//! Recoverable connect/write submissions. Never evict a request key while a
//! capability used by that request could still dispatch another write.

use std::{
    sync::{Arc, Mutex},
    time::Duration,
};

use bleng_wire::{
    CancelOutcome, ClientRequest as Request, OperationKind, ServerFrame as Frame, WriteType,
    base64_decode,
};
use rmcp::schemars;
use serde::Serialize;
use tokio::{sync::watch, time::timeout};
use tokio_util::sync::CancellationToken;

use super::{
    Fault,
    ble::Ble,
    lease::{Lease, reference},
    validate_request_id,
};

pub(super) const LIMIT: usize = 64;

#[derive(Clone, PartialEq)]
pub(super) enum Command {
    Connect(String),
    Write(String, String),
}

#[derive(Clone, Serialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub(super) struct Ticket {
    operation_ref: String,
    request_id: String,
    kind: &'static str,
}

#[derive(Clone, Serialize, schemars::JsonSchema)]
#[serde(
    rename_all = "camelCase",
    rename_all_fields = "camelCase",
    tag = "state"
)]
pub(super) enum Completion {
    Pending,
    Connected { connection_ref: String },
    Written,
}

#[derive(Clone, Serialize, schemars::JsonSchema)]
pub(super) struct Cancellation {
    #[schemars(with = "String")]
    outcome: CancelOutcome,
}

type Receipt<T> = watch::Receiver<Option<Result<T, Fault>>>;

struct Entry {
    ticket: Ticket,
    command: Command,
    cancel: CancellationToken,
    receipt: Receipt<Cancellation>,
    terminal: Receipt<Completion>,
}

#[derive(Default)]
pub(super) struct Operations(Mutex<Vec<Entry>>);

impl Operations {
    pub fn clear(&self) {
        self.0.lock().unwrap_or_else(|e| e.into_inner()).clear();
    }

    fn get<T>(&self, key: &str, action: impl FnOnce(&Entry) -> T) -> Result<T, Fault> {
        let entries = self.0.lock().map_err(|_| Fault::transport())?;
        entries
            .iter()
            .find(|entry| entry.ticket.operation_ref == key)
            .map(action)
            .ok_or_else(Fault::stale)
    }

    pub async fn wait(&self, key: &str, millis: u64) -> Result<Completion, Fault> {
        let mut terminal = self.get(key, |entry| entry.terminal.clone())?;
        match timeout(
            Duration::from_millis(millis),
            terminal.wait_for(Option::is_some),
        )
        .await
        {
            Ok(Ok(value)) => value.clone().ok_or_else(Fault::transport)?,
            Ok(Err(_)) => Err(Fault::transport()),
            Err(_) => Ok(Completion::Pending),
        }
    }

    pub async fn cancel(&self, key: &str) -> Result<Cancellation, Fault> {
        let mut receipt = self.get(key, |entry| {
            entry.cancel.cancel();
            entry.receipt.clone()
        })?;
        let reply = receipt
            .wait_for(Option::is_some)
            .await
            .map_err(|_| Fault::transport())?;
        reply.clone().ok_or_else(Fault::transport)?
    }
}

impl Ble {
    pub fn start(self: &Arc<Self>, request_id: String, command: Command) -> Result<Ticket, Fault> {
        validate_request_id(&request_id)?;
        let mut entries = self.operations.0.lock().map_err(|_| Fault::transport())?;
        if let Some(entry) = entries.iter().find(|e| e.ticket.request_id == request_id) {
            return if command == entry.command {
                Ok(entry.ticket.clone())
            } else {
                Err(Fault::new(
                    "request_id_conflict",
                    "requestId already used with different arguments",
                ))
            };
        }
        if entries.len() == LIMIT {
            return Err(Fault::new(
                "operation_limit",
                "Close this lease before starting further operations",
            ));
        }
        let kind = match &command {
            Command::Connect(_) => "connect",
            Command::Write(_, value) => {
                if !self.info.write_enabled {
                    return Err(Fault::new("forbidden", "Writes disabled"));
                }
                if value.len() > 684 || base64_decode(value).is_none_or(|bytes| bytes.len() > 512) {
                    return Err(Fault::new(
                        "invalid_value",
                        "Expected canonical base64, at most 512 bytes",
                    ));
                }
                "write"
            }
        };
        let slot = self.claim()?;
        let id = reference()?;
        let ticket = Ticket {
            operation_ref: id.clone(),
            request_id,
            kind,
        };
        let cancel = CancellationToken::new();
        let (tx, terminal) = watch::channel(None);
        let (ack, receipt) = watch::channel(None);
        entries.push(Entry {
            ticket: ticket.clone(),
            command: command.clone(),
            cancel: cancel.clone(),
            receipt,
            terminal,
        });
        let ble = self.clone();
        tokio::spawn(async move {
            let response = ack.clone();
            let result = ble
                .execute(slot, false, move |lease| {
                    Box::pin(async move {
                        match command {
                            Command::Connect(device) => {
                                lease.connect(device, id, cancel, response).await
                            }
                            Command::Write(key, value) => {
                                // No identity-fenced cancellation for writes in wire v12.
                                response.send_replace(Some(Ok(Cancellation {
                                    outcome: CancelOutcome::NotCancellable,
                                })));
                                lease.write(key, value).await
                            }
                        }
                    })
                })
                .await;
            if ack.borrow().is_none() {
                let reply = if let Err(error) = &result
                    && error.outcome_unknown
                {
                    Err(error.clone())
                } else {
                    Ok(Cancellation {
                        outcome: CancelOutcome::AlreadyTerminal,
                    })
                };
                ack.send_replace(Some(reply));
            }
            tx.send_replace(Some(result));
        });
        Ok(ticket)
    }
}

impl Lease {
    async fn connect(
        &mut self,
        device: String,
        id: String,
        cancel: CancellationToken,
        ack: watch::Sender<Option<Result<Cancellation, Fault>>>,
    ) -> Result<Completion, Fault> {
        if self.links.len() >= 8 {
            return Err(Fault::new("connection_limit", "Disconnect a peer first"));
        }
        let peripheral = self.devices.get(&device).ok_or_else(Fault::stale)?.clone();
        let connection_ref = reference()?;
        self.send(Request::Connect {
            request_id: Some(id.clone()),
            peripheral,
            auto_connect: false,
            timeout_ms: None,
        })
        .await?;
        let mut sent = false;
        let mut terminal = None;
        loop {
            // If completion overtook cancellation, drain BOTH replies before the
            // next foreground call may reuse this stream.
            let frame = tokio::select! {
                () = cancel.cancelled(), if !sent => {
                    sent = true;
                    self.send(Request::Cancel {request_id: Some(id.clone()), operation: Some(OperationKind::Connect)}).await?;
                    continue;
                }
                frame = self.frame() => frame?,
            };
            match frame {
                None => continue,
                Some(Frame::CancelResult {
                    request_id: Some(key),
                    outcome,
                    ..
                }) if sent && key == id => {
                    ack.send_replace(Some(Ok(Cancellation { outcome })));
                }
                Some(
                    frame @ Frame::Error {
                        cancel_request_id: Some(_),
                        ..
                    },
                ) if sent => {
                    let error = Lease::checked(frame).unwrap_err();
                    ack.send_replace(Some(Err(error)));
                }
                Some(Frame::Connected {
                    request_id: Some(key),
                    connection,
                }) if key == id => {
                    self.links.insert(connection_ref.clone(), connection);
                    terminal = Some(Ok(Completion::Connected {
                        connection_ref: connection_ref.clone(),
                    }));
                }
                Some(frame @ Frame::Error { .. }) if matches!(&frame, Frame::Error {request_id: Some(key), ..} if key == &id) =>
                {
                    terminal = Some(Err(Lease::checked(frame).unwrap_err()));
                }
                _ => return Err(Fault::transport()),
            }
            if (!sent || ack.borrow().is_some())
                && let Some(outcome) = terminal.take()
            {
                return outcome;
            }
        }
    }

    async fn write(&mut self, key: String, value: String) -> Result<Completion, Fault> {
        let t = self.attributes.get(&key).ok_or_else(Fault::stale)?.clone();
        self.send(Request::WriteCharacteristic {
            connection: t.connection.clone(),
            session: t.session.clone(),
            characteristic: t.characteristic.clone(),
            value,
            write_type: WriteType::WithResponse,
        })
        .await?;
        match self.next().await.map_err(|mut error| {
            if !matches!(error.domain.as_str(), "input" | "submission") {
                error.outcome_unknown = true;
            }
            error
        })? {
            Frame::Written {
                connection,
                session,
                characteristic,
            } if connection == t.connection
                && session == t.session
                && characteristic == t.characteristic =>
            {
                Ok(Completion::Written)
            }
            _ => Err(Fault::transport()),
        }
    }
}
