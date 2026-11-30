//! The bridge from `bleng-supervisor`'s vocabulary to the client wire's.
//!
//! Two facts on the client wire are the supervisor's, not the BLE contract's: how a link ended
//! (`operator`, `unrequested`, `owner`) and why a notification lane ended (`disabled`,
//! `connection_closed`, `owner_closed`). Their **wire types** live in `bleng-protocol` so a front
//! end can switch on a closed set; the **conversion** cannot live there, because the schema crate
//! must not depend on the runtime crate — that would put `tokio` and the `ts-rs` proc macro under
//! every supervisor build, including a phone's.
//!
//! It lives here instead, beside the re-exports of those very types, so every Rust host that
//! answers with the fact uses one mapping. A new supervisor variant fails to compile in this file
//! rather than being invented as a string somewhere downstream.
//!
//! A host that only *reads* these facts (a client) needs nothing from this module: it receives the
//! protocol's own enums.

use bleng_protocol::{ConnectionEndByDto, NotificationEndReasonDto};
use bleng_supervisor::{ConnectionEndBy, NotificationEndReason};

/// How one link ended, in the wire's vocabulary.
pub fn connection_end_by(by: ConnectionEndBy) -> ConnectionEndByDto {
    match by {
        ConnectionEndBy::Operator => ConnectionEndByDto::Operator,
        ConnectionEndBy::Unrequested => ConnectionEndByDto::Unrequested,
        ConnectionEndBy::Owner => ConnectionEndByDto::Owner,
    }
}

/// Why one notification lane ended, in the wire's vocabulary.
pub fn notification_end_reason(reason: NotificationEndReason) -> NotificationEndReasonDto {
    match reason {
        NotificationEndReason::Disabled => NotificationEndReasonDto::Disabled,
        NotificationEndReason::ConnectionClosed => NotificationEndReasonDto::ConnectionClosed,
        NotificationEndReason::OwnerClosed => NotificationEndReasonDto::OwnerClosed,
    }
}
