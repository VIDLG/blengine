//! Recoverable connect/write submissions. Never evict a request key while a
//! capability used by that request could still dispatch another write.

use std::{
    sync::{Arc, Mutex},
    time::Duration,
};

use bleng_client::{CancelOutcome, base64_decode};
use rmcp::schemars;
use serde::Serialize;
use tokio::{sync::watch, time::timeout};
use tokio_util::sync::CancellationToken;

use super::{Fault, ble::Ble, lease::reference, validate_request_id};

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
                                let connection_ref = lease
                                    .connect(device, id, cancel, move |answer| {
                                        response.send_replace(Some(
                                            answer
                                                .map(|outcome| Cancellation { outcome })
                                                .map_err(Fault::from),
                                        ));
                                    })
                                    .await?;
                                Ok(Completion::Connected { connection_ref })
                            }
                            Command::Write(key, value) => {
                                // No identity-fenced cancellation for writes in the daemon protocol.
                                response.send_replace(Some(Ok(Cancellation {
                                    outcome: CancelOutcome::NotCancellable,
                                })));
                                lease.write(key, value).await?;
                                Ok(Completion::Written)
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
