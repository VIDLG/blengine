//! Bounded scan observation delivery, independent of Bleng operation results and native scan control.

use std::{
    collections::VecDeque,
    mem::size_of,
    sync::{
        Arc, Mutex, MutexGuard,
        atomic::{AtomicBool, Ordering},
    },
};

use bleng_core::{
    AdvertisementObservation, BleEvent, BluetoothUuid, CommandId, ManufacturerData, ScanSessionId,
    ScanStopResult, ServiceData,
};
use tokio::sync::Notify;

use super::pull_guard::PullGuard;
use crate::StartScanOperation;

/// The scan-only subset of the owner's canonical event stream.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ScanEvent {
    Started {
        command_id: CommandId,
        scan_id: ScanSessionId,
    },
    Advertisement {
        advertisement: AdvertisementObservation,
    },
    Stopped {
        scan_id: ScanSessionId,
        result: ScanStopResult,
    },
}

/// Project scan controls. Advertisements move directly into the scan queue.
pub(crate) fn scan_event(event: &BleEvent) -> Option<ScanEvent> {
    match event {
        BleEvent::ScanStarted {
            command_id,
            scan_id,
        } => Some(ScanEvent::Started {
            command_id: *command_id,
            scan_id: *scan_id,
        }),
        BleEvent::ScanStopped { scan_id, result } => Some(ScanEvent::Stopped {
            scan_id: *scan_id,
            result: result.clone(),
        }),
        _ => None,
    }
}

pub const MAX_SCAN_ADVERTISEMENTS: usize = 64;
pub const MAX_SCAN_DATA_BYTES: usize = 256 * 1024;
const MAX_SCAN_STOP_DATA_BYTES: usize = 256 * 1024;
const MAX_PENDING_STOP_EVENTS: usize = 64;

/// Native Rust handoff; the operation retains its original single-consumer result and cancel.
pub struct ScanHandoff {
    pub operation: Arc<StartScanOperation>,
    pub delivery: Arc<ScanDelivery>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub enum ScanDeliveryError {
    #[error("another scan pull is pending")]
    PullBusy,
    #[error("scan start result failed; observation detached without native rollback")]
    StartFailed,
    #[error("scan advertisement count budget exhausted")]
    AdvertisementOverflow,
    #[error("scan advertisement data budget exhausted")]
    ByteOverflow,
    #[error("scan stop error data budget exhausted")]
    StopDataOverflow,
    #[error("scan end-before-start staging budget exhausted")]
    PendingEventOverflow,
    #[error("scan source owner retired")]
    OwnerRetired,
    #[error("scan observation endpoint detached")]
    Detached,
    #[error("scan delivery synchronization failed")]
    Unavailable,
    #[error("scan start identity conflicts with its earlier binding")]
    ConflictingStart,
}

/// A point-in-time delivery snapshot, not native activity or completion.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ScanDeliverySnapshot {
    pub queued_advertisements: usize,
    pub queued_bytes: usize,
    pub queued_stop_bytes: usize,
    pub pull_pending: bool,
}

#[derive(Debug, Default)]
struct PendingScan {
    events: VecDeque<ScanEvent>,
    stops: usize,
}

#[derive(Debug)]
enum Route {
    Pending(PendingScan),
    Bound(ScanSessionId),
}

#[derive(Debug)]
struct DeliveryState {
    route: Route,
    ended_before_bind: Vec<ScanSessionId>,
    advertisements: VecDeque<(AdvertisementObservation, usize)>,
    bytes: usize,
    stop_bytes: usize,
    detached: bool,
    native_ended: bool,
    terminal: Option<Result<(ScanSessionId, ScanStopResult), ScanDeliveryError>>,
}

impl DeliveryState {
    fn record_pending_stop(&mut self, scan_id: ScanSessionId) {
        if !self.ended_before_bind.contains(&scan_id)
            && self.ended_before_bind.len() < MAX_PENDING_STOP_EVENTS
        {
            self.ended_before_bind.push(scan_id);
        }
    }

    fn clear_buffer(&mut self) {
        if let Route::Pending(pending) = &mut self.route {
            *pending = PendingScan::default();
        }
        self.advertisements.clear();
        self.bytes = 0;
        self.stop_bytes = 0;
    }

    fn fail(&mut self, error: ScanDeliveryError) {
        self.clear_buffer();
        if !matches!(self.terminal, Some(Err(_))) {
            self.terminal = Some(Err(error));
        }
    }

    fn advertisement_count(&self) -> usize {
        match &self.route {
            Route::Pending(pending) => pending.events.len() - pending.stops,
            Route::Bound(_) => self.advertisements.len(),
        }
    }

    fn admit_advertisement(&mut self, advertisement: &AdvertisementObservation) -> Option<usize> {
        if self.advertisement_count() == MAX_SCAN_ADVERTISEMENTS {
            self.fail(ScanDeliveryError::AdvertisementOverflow);
            return None;
        }
        let item_bytes = advertisement_bytes(advertisement);
        let bytes = self.bytes.saturating_add(item_bytes);
        if bytes > MAX_SCAN_DATA_BYTES {
            self.fail(ScanDeliveryError::ByteOverflow);
            return None;
        }
        self.bytes = bytes;
        Some(item_bytes)
    }

    fn offer_bound(&mut self, event: ScanEvent) {
        if self.terminal.is_some() {
            return;
        }
        let Route::Bound(scan_id) = self.route else {
            unreachable!("bound replay requires a bound route")
        };
        match event {
            ScanEvent::Advertisement { advertisement }
                if advertisement.scan_session_id == scan_id =>
            {
                let Some(item_bytes) = self.admit_advertisement(&advertisement) else {
                    return;
                };
                self.advertisements.push_back((advertisement, item_bytes));
            }
            ScanEvent::Stopped {
                scan_id: source,
                result,
            } if source == scan_id => {
                self.native_ended = true;
                let bytes = stop_data_bytes(&result);
                if bytes > MAX_SCAN_STOP_DATA_BYTES {
                    self.fail(ScanDeliveryError::StopDataOverflow);
                    return;
                }
                self.stop_bytes = bytes;
                self.terminal = Some(Ok((scan_id, result)));
            }
            _ => {}
        }
    }
}

/// One owner/command-bound, single-pending-pull scan observation endpoint.
pub struct ScanDelivery {
    pub(super) start_command_id: CommandId,
    state: Mutex<DeliveryState>,
    changed: Notify,
    start_failed_notify: Notify,
    native_ended_tx: tokio::sync::watch::Sender<bool>,
    pulling: AtomicBool,
    start_failed: AtomicBool,
}

impl std::fmt::Debug for ScanDelivery {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ScanDelivery")
            .field("start_command_id", &self.start_command_id)
            .field("state", &self.state)
            .field("pulling", &self.pulling)
            .field("start_failed", &self.start_failed)
            .finish()
    }
}

impl crate::runtime::StartFailureTarget for ScanDelivery {
    fn mark_start_failed(&self) {
        self.mark_start_failed();
    }
}

impl ScanDelivery {
    pub(crate) fn new(start_command_id: CommandId) -> Self {
        Self {
            start_command_id,
            state: Mutex::new(DeliveryState {
                route: Route::Pending(PendingScan::default()),
                ended_before_bind: Vec::new(),
                advertisements: VecDeque::new(),
                bytes: 0,
                stop_bytes: 0,
                detached: false,
                native_ended: false,
                terminal: None,
            }),
            changed: Notify::new(),
            start_failed_notify: Notify::new(),
            native_ended_tx: tokio::sync::watch::channel(false).0,
            pulling: AtomicBool::new(false),
            start_failed: AtomicBool::new(false),
        }
    }

    fn signal_native_ended(&self) {
        let _ = self.native_ended_tx.send_if_modified(|ended| {
            if *ended {
                false
            } else {
                *ended = true;
                true
            }
        });
    }

    /// Lock-free signal from runtime failure paths that the start command failed.
    /// Never takes `ObservationRouter::scan` or `ScanDelivery::state`.
    pub(crate) fn mark_start_failed(&self) {
        self.start_failed.store(true, Ordering::Release);
        self.changed.notify_one();
        self.start_failed_notify.notify_waiters();
    }

    fn lock(&self) -> MutexGuard<'_, DeliveryState> {
        let mut state = self.state.lock().unwrap_or_else(|poisoned| {
            let mut state = poisoned.into_inner();
            state.fail(ScanDeliveryError::Unavailable);
            self.changed.notify_one();
            state
        });
        if self.start_failed.load(Ordering::Acquire) {
            if matches!(state.route, Route::Pending(_)) {
                state.native_ended = true;
                self.signal_native_ended();
            }
            if state.terminal.is_none() {
                state.detached = true;
                state.fail(ScanDeliveryError::StartFailed);
            }
        }
        state
    }

    pub(crate) fn offer(&self, event: ScanEvent) {
        let mut state = self.lock();
        if state.terminal.is_some() {
            match &event {
                ScanEvent::Started {
                    command_id,
                    scan_id,
                } if *command_id == self.start_command_id
                    && matches!(state.route, Route::Pending(_)) =>
                {
                    if state.ended_before_bind.contains(scan_id) {
                        state.native_ended = true;
                    }
                    state.ended_before_bind.clear();
                    state.route = Route::Bound(*scan_id);
                }
                ScanEvent::Stopped { scan_id, .. } => match state.route {
                    Route::Bound(bound) if bound == *scan_id => {
                        state.native_ended = true;
                    }
                    Route::Pending(_) => {
                        state.record_pending_stop(*scan_id);
                    }
                    Route::Bound(_) => {}
                },
                _ => {}
            }
            if state.native_ended {
                self.signal_native_ended();
            }
            return;
        }
        match &event {
            ScanEvent::Started {
                command_id,
                scan_id,
            } => {
                if *command_id != self.start_command_id {
                    return;
                }
                match &state.route {
                    Route::Bound(bound) if bound != scan_id => {
                        state.fail(ScanDeliveryError::ConflictingStart);
                    }
                    Route::Bound(_) => return,
                    Route::Pending(_) => {
                        if state.ended_before_bind.contains(scan_id) {
                            state.native_ended = true;
                        }
                        state.ended_before_bind.clear();
                        let Route::Pending(pending) =
                            std::mem::replace(&mut state.route, Route::Bound(*scan_id))
                        else {
                            unreachable!("pending route was checked")
                        };
                        state.bytes = 0;
                        state.stop_bytes = 0;
                        for event in pending.events {
                            state.offer_bound(event);
                        }
                    }
                }
            }
            _ if matches!(state.route, Route::Bound(_)) => state.offer_bound(event),
            ScanEvent::Advertisement { advertisement } => {
                if state.admit_advertisement(advertisement).is_none() {
                    drop(state);
                    self.changed.notify_one();
                    return;
                }
                if let Route::Pending(pending) = &mut state.route {
                    pending.events.push_back(event);
                }
            }
            ScanEvent::Stopped {
                scan_id, result, ..
            } => {
                state.record_pending_stop(*scan_id);
                let bytes = state.stop_bytes.saturating_add(stop_data_bytes(result));
                let Route::Pending(pending) = &mut state.route else {
                    unreachable!("bound route was handled")
                };
                if pending.stops == MAX_PENDING_STOP_EVENTS {
                    state.fail(ScanDeliveryError::PendingEventOverflow);
                } else if bytes > MAX_SCAN_STOP_DATA_BYTES {
                    state.fail(ScanDeliveryError::StopDataOverflow);
                } else {
                    pending.events.push_back(event);
                    pending.stops += 1;
                    state.stop_bytes = bytes;
                }
            }
        }
        if state.native_ended {
            self.signal_native_ended();
        }
        drop(state);
        self.changed.notify_one();
    }

    pub(crate) fn fail_unavailable(&self) {
        let mut state = self.lock();
        state.native_ended = true;
        state.fail(ScanDeliveryError::Unavailable);
        self.signal_native_ended();
        drop(state);
        self.changed.notify_one();
    }

    pub(crate) fn close(&self) {
        let mut state = self.lock();
        state.native_ended = true;
        state.fail(ScanDeliveryError::OwnerRetired);
        self.signal_native_ended();
        drop(state);
        self.changed.notify_one();
    }

    /// Ends observation only. Native stop/cancel and the original result remain independent.
    pub fn detach(&self) {
        let mut state = self.lock();
        state.detached = true;
        state.fail(ScanDeliveryError::Detached);
        drop(state);
        self.changed.notify_one();
    }

    pub fn observed_scan_id(&self) -> Option<ScanSessionId> {
        match self.lock().route {
            Route::Bound(scan_id) => Some(scan_id),
            Route::Pending(_) => None,
        }
    }

    /// Whether this lane has observed a confirmed start that has not ended.
    pub fn is_scanning(&self) -> bool {
        let state = self.lock();
        matches!(&state.route, Route::Bound(_)) && state.terminal.is_none()
    }

    /// Whether this lane has reached any terminal state (stopped, failed, start-failed, or detached).
    pub fn is_ended(&self) -> bool {
        let state = self.lock();
        state.detached || state.native_ended || state.terminal.is_some()
    }

    /// Whether the underlying native scan has ended (even if local observation was detached first).
    pub fn is_native_ended(&self) -> bool {
        self.lock().native_ended
    }

    /// Waits until the underlying native scan ends (even if local observation overflowed or was
    /// detached before the native `ScanStopped` terminal arrived).
    pub async fn wait_native_ended(&self) {
        let mut rx = self.native_ended_tx.subscribe();
        loop {
            // Use `start_failed_notify` rather than `self.changed` so we never steal a single-waiter
            // `notify_one()` permit meant for `next_event()` / `next_events()`.
            let failed = self.start_failed_notify.notified();
            tokio::pin!(failed);
            failed.as_mut().enable();
            if self.is_native_ended() {
                return;
            }
            tokio::select! {
                _ = rx.wait_for(|ended| *ended) => {}
                () = failed => {}
            }
        }
    }

    pub(crate) fn can_replace(&self) -> bool {
        let state = self.lock();
        state.detached || state.native_ended || matches!(state.terminal, Some(Ok(_)))
    }

    async fn pull<R>(
        &self,
        mut take: impl FnMut(&mut DeliveryState) -> Option<Result<R, ScanDeliveryError>>,
    ) -> Result<R, ScanDeliveryError> {
        let Some(_pull) = PullGuard::acquire(&self.pulling) else {
            return Err(ScanDeliveryError::PullBusy);
        };
        loop {
            let changed = self.changed.notified();
            {
                let mut state = self.lock();
                if let Some(ready) = take(&mut state) {
                    return ready;
                }
            }
            changed.await;
        }
    }

    /// Cancel-safe pending pull. Dropping this future never stops scanning.
    pub async fn next_event(&self) -> Result<ScanEvent, ScanDeliveryError> {
        self.pull(|state| {
            if let Some((advertisement, item_bytes)) = state.advertisements.pop_front() {
                state.bytes -= item_bytes;
                return Some(Ok(ScanEvent::Advertisement { advertisement }));
            }
            state.terminal.as_ref().map(|terminal| {
                terminal
                    .clone()
                    .map(|(scan_id, result)| ScanEvent::Stopped { scan_id, result })
            })
        })
        .await
    }

    /// Cancel-safe batched pull: waits for at least one event, then drains up to `max` (≥ 1)
    /// already-buffered advertisements in order without waiting again. A normal `Stopped`
    /// terminal is appended after the last buffered advertisement when it fits.
    pub async fn next_events(&self, max: usize) -> Result<Vec<ScanEvent>, ScanDeliveryError> {
        let max = max.max(1);
        self.pull(|state| {
            if !state.advertisements.is_empty() {
                let mut batch = Vec::with_capacity(max.min(state.advertisements.len() + 1));
                while batch.len() < max {
                    let Some((advertisement, item_bytes)) = state.advertisements.pop_front() else {
                        break;
                    };
                    state.bytes -= item_bytes;
                    batch.push(ScanEvent::Advertisement { advertisement });
                }
                if batch.len() < max
                    && state.advertisements.is_empty()
                    && let Some(Ok((scan_id, result))) = &state.terminal
                {
                    batch.push(ScanEvent::Stopped {
                        scan_id: *scan_id,
                        result: result.clone(),
                    });
                }
                return Some(Ok(batch));
            }
            state.terminal.as_ref().map(|terminal| {
                terminal
                    .clone()
                    .map(|(scan_id, result)| vec![ScanEvent::Stopped { scan_id, result }])
            })
        })
        .await
    }

    pub fn snapshot(&self) -> ScanDeliverySnapshot {
        let state = self.lock();
        ScanDeliverySnapshot {
            queued_advertisements: state.advertisement_count(),
            queued_bytes: state.bytes,
            queued_stop_bytes: state.stop_bytes,
            pull_pending: self.pulling.load(Ordering::Acquire),
        }
    }
}

fn stop_data_bytes(result: &ScanStopResult) -> usize {
    let ScanStopResult::Err { error } = result else {
        return 0;
    };
    let mut bytes = error.message.len();
    if let Some(details) = &error.platform_details {
        for value in [&details.code, &details.name, &details.message]
            .into_iter()
            .flatten()
        {
            bytes = bytes.saturating_add(value.len());
        }
    }
    bytes
}

fn advertisement_bytes(advertisement: &AdvertisementObservation) -> usize {
    let mut bytes = advertisement
        .local_name
        .as_ref()
        .map_or(0, String::len)
        .saturating_add(
            advertisement
                .advertised_services
                .len()
                .saturating_mul(size_of::<BluetoothUuid>()),
        )
        .saturating_add(
            advertisement
                .manufacturer_data
                .len()
                .saturating_mul(size_of::<ManufacturerData>()),
        )
        .saturating_add(
            advertisement
                .service_data
                .len()
                .saturating_mul(size_of::<ServiceData>()),
        );
    for uuid in &advertisement.advertised_services {
        bytes = bytes.saturating_add(uuid.value.len());
    }
    for manufacturer in &advertisement.manufacturer_data {
        bytes = bytes.saturating_add(manufacturer.payload.len());
    }
    for service in &advertisement.service_data {
        bytes = bytes
            .saturating_add(service.service_uuid.value.len())
            .saturating_add(service.payload.len());
    }
    bytes
}

#[cfg(test)]
#[path = "scan_tests.rs"]
mod tests;
