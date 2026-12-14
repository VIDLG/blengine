//! What Android's scanner does not report: its start throttle, and the window between registering
//! a scan here and the framework accepting it.
//!
//! Android lets one app start at most five scans in any 30 s window (AOSP `AppScanStats`:
//! `NUM_SCAN_DURATIONS_KEPT = 5`, `EXCESSIVE_SCANNING_PERIOD_MS = 30_000`). The sixth start is not
//! refused: the platform downgrades it to an opportunistic scan and logs "App is scanning too
//! frequently", so the caller sees a started scan that never delivers a result. This backend counts
//! the starts it made itself and refuses the sixth with an error naming the throttle. Starts made
//! by other code in the same app are invisible here, so the count is a floor, not the platform's
//! own number.
//!
//! A start is registered in state *before* the framework call (so a result that races the call is
//! not dropped) and settled *after* it. `ScanCallback.onScanFailed` may land inside that window; it
//! is then the start command's own terminal, not a `ScanStopped` for a scan that never started.

use std::collections::VecDeque;
use std::time::{Duration, Instant};

use bleng_backend_kit::{command_completed, event_error, invalid_state};
use bleng_core::{
    BleErrorCategory, BleEvent, BleEventError, CommandDispatchError, CommandId, ScanSessionId,
    StartScanCommand,
};

use crate::link::ClientId;
use crate::model::State;

/// How many starts Android admits inside one [`SCAN_START_WINDOW`] before it silently degrades.
pub(crate) const SCAN_STARTS_PER_WINDOW: usize = 5;
/// The sliding window Android counts scan starts over.
pub(crate) const SCAN_START_WINDOW: Duration = Duration::from_secs(30);

/// A sliding window of this backend's own successful scan starts.
#[derive(Debug, Default)]
pub(crate) struct ScanThrottle {
    starts: VecDeque<Instant>,
}

impl ScanThrottle {
    /// `Err(wait)` when one more start at `now` would exceed Android's budget; `wait` is how long
    /// until the oldest counted start leaves the window.
    pub(crate) fn admit(&mut self, now: Instant) -> Result<(), Duration> {
        while let Some(&oldest) = self.starts.front() {
            if now.saturating_duration_since(oldest) >= SCAN_START_WINDOW {
                self.starts.pop_front();
            } else {
                break;
            }
        }
        match self.starts.front() {
            Some(&oldest) if self.starts.len() >= SCAN_STARTS_PER_WINDOW => {
                Err(SCAN_START_WINDOW.saturating_sub(now.saturating_duration_since(oldest)))
            }
            _ => Ok(()),
        }
    }

    /// Counts one start the framework accepted.
    pub(crate) fn record(&mut self, now: Instant) {
        self.starts.push_back(now);
        while self.starts.len() > SCAN_STARTS_PER_WINDOW {
            self.starts.pop_front();
        }
    }
}

/// Why a scan start whose framework call has not returned yet was aborted in flight.
#[derive(Debug)]
pub(crate) enum PendingScanFailure {
    /// The Java callback already claimed cleanup before forwarding the failure.
    ScanFailed(i32),
    /// Radio or scan access was lost before `startScan()` returned; if it still reports
    /// `Ok(())`, stop the orphaned platform scan.
    AdapterUnavailable(BleEventError),
}

/// A start registered in state whose framework call has not returned yet.
#[derive(Debug)]
pub(crate) struct PendingScanStart {
    pub(crate) session: ScanSessionId,
    /// A failure that landed before the framework call returned.
    pub(crate) failure: Option<PendingScanFailure>,
}

/// Registers `command`'s scan before the framework call, refusing a start the throttle would
/// silently swallow.
pub(crate) fn begin_start(
    state: &mut State,
    command: &StartScanCommand,
    now: Instant,
) -> Result<ClientId, CommandDispatchError> {
    if state.scans.is_active() {
        return Err(invalid_state("an Android scan is already active"));
    }
    if state.adapter.as_ref().is_some_and(|snapshot| {
        snapshot.state != bleng_core::AdapterState::PoweredOn
            || snapshot.scan_authorization != bleng_core::AuthorizationState::Authorized
    }) {
        return Err(invalid_state(
            "Android scan availability changed during start",
        ));
    }
    if let Err(wait) = state.scan_throttle.admit(now) {
        return Err(CommandDispatchError::ResourceExhausted {
            detail: format!(
                "Android scan start throttle: an app may start {SCAN_STARTS_PER_WINDOW} scans per \
                 {} s and the platform silently returns no results past that; retry in {} ms",
                SCAN_START_WINDOW.as_secs(),
                wait.as_millis().max(1),
            ),
        });
    }
    let client = ClientId::allocate().ok_or_else(|| CommandDispatchError::ResourceExhausted {
        detail: "Android scan client ids exhausted".to_owned(),
    })?;
    state.scan_client = Some(client);
    state
        .scans
        .start(command.scan_session_id, command.options.clone());
    state.scan_start = Some(PendingScanStart {
        session: command.scan_session_id,
        failure: None,
    });
    Ok(client)
}

/// Settles a start after its framework call returned.
///
/// Returns `true` when the platform scan is running without a session to own it and must be
/// stopped (outside the state lock).
pub(crate) fn finish_start(
    state: &mut State,
    command: CommandId,
    scan_id: ScanSessionId,
    started: Result<(), BleEventError>,
    now: Instant,
    events: &mut Vec<BleEvent>,
) -> bool {
    let failure = state
        .scan_start
        .take()
        .filter(|pending| pending.session == scan_id)
        .and_then(|pending| pending.failure);
    if state.disposed {
        return started.is_ok() && failure.is_none();
    }
    let ours = state
        .scans
        .active()
        .is_some_and(|active| active.session_id == scan_id);
    if started.is_err() || failure.is_some() || !ours {
        state.scan_client = None;
    }
    match (started, failure) {
        (Err(error), _) => {
            if ours {
                let _ = state.scans.take_active();
            }
            events.push(command_completed(command, Some(error)));
            false
        }
        (Ok(()), Some(PendingScanFailure::ScanFailed(code))) => {
            if ours {
                let _ = state.scans.take_active();
            }
            events.push(command_completed(
                command,
                Some(crate::mapper::scan_failed_error(code)),
            ));
            false
        }
        (Ok(()), Some(PendingScanFailure::AdapterUnavailable(error))) => {
            if ours {
                let _ = state.scans.take_active();
            }
            events.push(command_completed(command, Some(error)));
            true
        }
        (Ok(()), None) if ours => {
            state.scan_throttle.record(now);
            events.push(BleEvent::ScanStarted {
                command_id: command,
                scan_id,
            });
            events.push(command_completed(command, None));
            false
        }
        (Ok(()), None) => {
            events.push(command_completed(
                command,
                Some(event_error(
                    BleErrorCategory::OperationAborted,
                    "the Android scan session ended before the platform confirmed it started",
                )),
            ));
            true
        }
    }
}

/// Handles `ScanCallback.onScanFailed(errorCode)`.
///
/// Inside a start's window the failure becomes that start's terminal; otherwise it retires the
/// active scan with a typed `ScanStopped` error. The seam has already dropped its scanner.
pub(crate) fn on_scan_failed(
    state: &mut State,
    client: ClientId,
    error_code: i32,
    events: &mut Vec<BleEvent>,
) {
    if state.scan_client != Some(client) {
        return;
    }
    state.scan_client = None;
    let active = state.scans.active().map(|active| active.session_id);
    if let Some(pending) = state.scan_start.as_mut()
        && active == Some(pending.session)
    {
        pending.failure = Some(PendingScanFailure::ScanFailed(error_code));
        return;
    }
    let Some(active) = state.scans.take_active() else {
        return;
    };
    state.scans.finish_stop(active.session_id);
    events.push(BleEvent::ScanStopped {
        scan_id: active.session_id,
        result: bleng_core::ScanStopResult::Err {
            error: crate::mapper::scan_failed_error(error_code),
        },
    });
}
