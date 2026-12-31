//! Admission and retirement of the single foreground lease. Dropping an MCP
//! request drops only its waiter, never the owner in the middle of an exchange.

use std::{sync::Arc, time::Duration};

use bleng_client::BackendChoice;
use futures_util::future::BoxFuture;
use rmcp::schemars;
use serde::Serialize;
use tokio::{
    sync::{Mutex, OwnedMutexGuard},
    time::timeout,
};

use super::{Config, Fault, McpError, lease::Lease, operations::Operations};

#[derive(Clone)]
pub enum Source {
    Local(BackendChoice),
    #[cfg(unix)]
    Daemon(std::path::PathBuf),
}

#[derive(Serialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub(super) struct Info {
    pub source: &'static str,
    pub interactive: bool,
    pub scan_enabled: bool,
    pub subscribe_enabled: bool,
    pub service_uuid: Option<String>,
    pub write_enabled: bool,
    rf_evidence: bool,
    operation_limit: usize,
    binary_encoding: &'static str,
}

#[derive(Serialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub(super) struct Closed {
    lease_closed: bool,
    local_owner_shutdown: bool,
}

#[derive(Default)]
pub(super) struct Slot {
    lease: Option<Lease>,
    sealed: bool,
}

pub(super) struct Ble {
    pub info: Info,
    pub source: Source,
    slot: Arc<Mutex<Slot>>,
    pub operations: Operations,
}

impl Ble {
    pub fn new(args: &Config, service_uuid: Option<String>) -> Result<Self, McpError> {
        let source = args.source.clone();
        let label = match &source {
            Source::Local(BackendChoice::Android) => {
                return Err(McpError::Usage("Android is not a desktop backend".into()));
            }
            Source::Local(backend) => backend.label(),
            #[cfg(unix)]
            Source::Daemon(_) => "daemon",
        };
        let simulated = matches!(source, Source::Local(BackendChoice::InMemory));
        let interactive = simulated || service_uuid.is_some();
        if (args.allow_write || args.allow_subscribe) && !interactive {
            return Err(McpError::Usage(
                "--allow-write and --allow-subscribe require --allow-service outside local fake"
                    .into(),
            ));
        }
        Ok(Self {
            info: Info {
                source: label,
                interactive,
                scan_enabled: interactive || args.allow_scan,
                subscribe_enabled: simulated || args.allow_subscribe,
                service_uuid,
                write_enabled: args.allow_write,
                rf_evidence: false,
                operation_limit: super::operations::LIMIT,
                binary_encoding: "base64",
            },
            source,
            slot: Arc::default(),
            operations: Operations::default(),
        })
    }

    pub fn claim(&self) -> Result<OwnedMutexGuard<Slot>, Fault> {
        self.slot.clone().try_lock_owned().map_err(|_| {
            Fault::new(
                "busy",
                "One foreground operation at a time; wait for completion",
            )
        })
    }

    pub async fn call<T: Send + 'static>(
        self: &Arc<Self>,
        open: bool,
        action: impl for<'a> FnOnce(&'a mut Lease) -> BoxFuture<'a, Result<T, Fault>> + Send + 'static,
    ) -> Result<T, Fault> {
        let slot = self.claim()?;
        let ble = self.clone();
        tokio::spawn(async move { ble.execute(slot, open, action).await })
            .await
            .map_err(|_| Fault::transport())?
    }

    pub async fn execute<T>(
        &self,
        mut slot: OwnedMutexGuard<Slot>,
        open: bool,
        action: impl for<'a> FnOnce(&'a mut Lease) -> BoxFuture<'a, Result<T, Fault>>,
    ) -> Result<T, Fault> {
        if slot.sealed {
            return Err(cleanup_fault());
        }
        // A panic must not leave a potentially misaligned carrier reusable.
        slot.sealed = true;
        // A cold scan may need 10 s each for open, start, observation and stop.
        let reply = timeout(Duration::from_secs(45), async {
            if slot.lease.is_none() && open {
                slot.lease = Some(Lease::open(self).await?);
            }
            let lease = slot.lease.as_mut().ok_or_else(Fault::stale)?;
            let reply = action(lease).await;
            lease.reconcile();
            reply
        })
        .await
        .unwrap_or_else(|_| Err(Fault::transport()));
        if reply.as_ref().is_err_and(|error| error.retire)
            && let Some(lease) = slot.lease.take()
        {
            lease.finish().await?;
        }
        slot.sealed = reply
            .as_ref()
            .is_err_and(|error| error.code == "cleanup_unconfirmed");
        reply
    }

    async fn retire(&self, mut slot: OwnedMutexGuard<Slot>) -> Result<Closed, Fault> {
        if slot.sealed {
            return Err(cleanup_fault());
        }
        slot.sealed = true;
        let mut local_owner_shutdown = false;
        if let Some(lease) = slot.lease.take() {
            lease.finish().await?;
            local_owner_shutdown = matches!(self.source, Source::Local(_));
        }
        self.operations.clear();
        slot.sealed = false;
        Ok(Closed {
            lease_closed: true,
            local_owner_shutdown,
        })
    }

    pub async fn close(self: &Arc<Self>) -> Result<Closed, Fault> {
        let slot = self.claim()?;
        let ble = self.clone();
        tokio::spawn(async move { ble.retire(slot).await })
            .await
            .map_err(|_| cleanup_fault())?
    }

    pub async fn shutdown(&self) -> Result<Closed, Fault> {
        let slot = timeout(Duration::from_secs(65), self.slot.clone().lock_owned())
            .await
            .map_err(|_| cleanup_fault())?;
        self.retire(slot).await
    }
}

pub(super) fn cleanup_fault() -> Fault {
    Fault {
        outcome_unknown: true,
        ..Fault::new(
            "cleanup_unconfirmed",
            "BLE cleanup unconfirmed; restart the MCP process",
        )
    }
}
