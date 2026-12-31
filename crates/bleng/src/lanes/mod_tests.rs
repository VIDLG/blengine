use std::{
    future::Future,
    pin::Pin,
    sync::atomic::{AtomicUsize, Ordering},
    task::{Context, Poll, Waker},
};

use bleng_core::{AdapterSnapshot, AdapterState, AuthorizationState, BleEvent};

use super::{
    AdapterDelivery, CompanionPresenceDelivery, LaneSet, LaneSubmissionError, ObservationRouter,
    OwnerLane, StreamDeliveryError,
};

fn poll_once<F: Future>(future: Pin<&mut F>) -> Poll<F::Output> {
    future.poll(&mut Context::from_waker(Waker::noop()))
}

#[derive(Debug)]
pub(super) struct EventTap {
    tx: tokio::sync::mpsc::Sender<BleEvent>,
    rx: tokio::sync::Mutex<Option<tokio::sync::mpsc::Receiver<BleEvent>>>,
    command_ids: crate::runtime::IdGenerator,
}

impl EventTap {
    pub(super) fn new() -> Self {
        let (tx, rx) = tokio::sync::mpsc::channel(512);
        Self {
            tx,
            rx: tokio::sync::Mutex::new(Some(rx)),
            command_ids: crate::runtime::IdGenerator::default(),
        }
    }

    pub(super) fn record(&self, event: &BleEvent) {
        let _ = self.tx.try_send(event.clone());
    }
}

impl ObservationRouter {
    pub(crate) fn publish(&self, event: BleEvent) -> Option<BleEvent> {
        self.publish_routed(event, None)
    }

    pub(crate) fn test_event_rx(
        &self,
    ) -> &tokio::sync::Mutex<Option<tokio::sync::mpsc::Receiver<BleEvent>>> {
        &self.tap.rx
    }

    pub(crate) fn take_test_event_rx(&self) -> tokio::sync::mpsc::Receiver<BleEvent> {
        self.tap
            .rx
            .try_lock()
            .expect("test event tap lock available")
            .take()
            .expect("test event tap receiver taken once")
    }

    pub(crate) fn allocate_test_command_id(
        &self,
    ) -> Result<bleng_core::CommandId, crate::waiter::WaiterError> {
        self.tap.command_ids.allocate().map(Into::into)
    }

    pub(crate) fn install_connection_for_test(
        &self,
        connect: bleng_core::CommandId,
    ) -> std::sync::Arc<super::ConnectionLane> {
        let lane = std::sync::Arc::new(super::ConnectionLane::new(connect));
        self.connections.lock().unwrap().install(&lane);
        lane
    }

    pub(crate) fn install_notification_for_test(
        &self,
        lane: &std::sync::Arc<super::NotificationDelivery>,
    ) {
        self.notifications.lock().unwrap().install(lane);
    }

    pub(crate) fn install_bond_for_test(
        &self,
        command_id: bleng_core::CommandId,
        connection: bleng_core::ConnectionId,
        success_state: bleng_core::BondState,
    ) -> std::sync::Arc<super::BondProgressDelivery> {
        let lane = std::sync::Arc::new(super::BondProgressDelivery::new(
            command_id,
            connection,
            success_state,
        ));
        self.bonds.lock().unwrap().install(&lane);
        lane
    }

    pub(crate) fn install_scan_for_test(
        &self,
        command_id: bleng_core::CommandId,
    ) -> std::sync::Arc<super::ScanDelivery> {
        let lane = std::sync::Arc::new(super::ScanDelivery::new(command_id));
        let mut slot = self.scan.lock().unwrap();
        slot.current = std::sync::Arc::downgrade(&lane);
        slot.live.push(std::sync::Arc::downgrade(&lane));
        lane
    }
}

#[derive(Default)]
struct CountingLane {
    offered: AtomicUsize,
    failed: AtomicUsize,
    closed: AtomicUsize,
}

impl OwnerLane for CountingLane {
    fn offer(&self, _event: &BleEvent) {
        self.offered.fetch_add(1, Ordering::SeqCst);
    }

    fn fail_unavailable(&self) {
        self.failed.fetch_add(1, Ordering::SeqCst);
    }

    fn close(&self) {
        self.closed.fetch_add(1, Ordering::SeqCst);
    }
}

fn event() -> BleEvent {
    BleEvent::CommandCompleted {
        command_id: 1.into(),
        error: None,
    }
}

#[test]
fn one_event_reaches_every_live_lane_and_never_only_the_newest() {
    let mut lanes = LaneSet::default();
    let first = std::sync::Arc::new(CountingLane::default());
    let second = std::sync::Arc::new(CountingLane::default());
    lanes.install(&first);
    lanes.install(&second);

    lanes.fan_out(&event(), false);

    assert_eq!(first.offered.load(Ordering::SeqCst), 1);
    assert_eq!(second.offered.load(Ordering::SeqCst), 1);
}

#[test]
fn idle_notification_routes_are_reclaimed_across_session_churn() {
    let router = ObservationRouter::new();
    for id in 1u64..=1024 {
        let lane = std::sync::Arc::new(super::NotificationDelivery::new(
            id.into(),
            super::NotificationSource {
                connection: 1.into(),
                session: id.into(),
                characteristic: 3.into(),
            },
        ));
        router.install_notification_for_test(&lane);
        assert_eq!(router.notifications.lock().unwrap().0.len(), 1);
    }
    router.revoke();
    assert!(router.notifications.lock().unwrap().0.is_empty());
}

#[test]
fn a_lane_nobody_holds_is_pruned_instead_of_becoming_a_tombstone() {
    let mut lanes = LaneSet::default();
    let kept = std::sync::Arc::new(CountingLane::default());
    {
        let dropped = std::sync::Arc::new(CountingLane::default());
        lanes.install(&dropped);
        lanes.install(&kept);
    }
    lanes.fan_out(&event(), false);

    assert_eq!(kept.offered.load(Ordering::SeqCst), 1);
    assert_eq!(lanes.live.len(), 1);
}

#[test]
fn a_poisoned_set_fails_every_lane_and_offers_nothing() {
    let mut lanes = LaneSet::default();
    let first = std::sync::Arc::new(CountingLane::default());
    let second = std::sync::Arc::new(CountingLane::default());
    lanes.install(&first);
    lanes.install(&second);

    lanes.fan_out(&event(), true);

    assert_eq!(first.offered.load(Ordering::SeqCst), 0);
    assert_eq!(second.offered.load(Ordering::SeqCst), 0);
    assert_eq!(first.failed.load(Ordering::SeqCst), 1);
    assert_eq!(second.failed.load(Ordering::SeqCst), 1);
    assert!(lanes.live.is_empty());
}

#[test]
fn adapter_watch_and_lanes_observe_snapshot_updates_and_revoke_closes() {
    let router = ObservationRouter::new();
    assert_eq!(router.adapter_snapshot().state, AdapterState::Unknown);
    let mut watch = router.watch_adapter();
    let adapter_lane: std::sync::Arc<AdapterDelivery> = router.observe_adapter().unwrap();
    let presence_lane: std::sync::Arc<CompanionPresenceDelivery> =
        router.observe_companion_presence().unwrap();

    let snap = AdapterSnapshot {
        state: AdapterState::PoweredOn,
        scan_authorization: AuthorizationState::Authorized,
        connection_authorization: AuthorizationState::Authorized,
        name: Some("central".to_owned()),
    };
    router.publish(BleEvent::AdapterSnapshotChanged {
        command_id: None,
        snapshot: snap.clone(),
    });
    router.publish(BleEvent::CompanionPresenceChanged {
        present: true,
        key: "7".to_owned(),
        local_name: Some("peer".to_owned()),
    });

    assert!(watch.has_changed().unwrap());
    assert_eq!(watch.borrow_and_update().clone(), snap);

    let mut next_adapter = std::pin::pin!(adapter_lane.next_event());
    assert_eq!(poll_once(next_adapter.as_mut()), Poll::Ready(Ok(snap)));
    let mut next_presence = std::pin::pin!(presence_lane.next_event());
    assert!(matches!(
        poll_once(next_presence.as_mut()),
        Poll::Ready(Ok(p)) if p.present && p.key == "7"
    ));

    router.revoke();
    let mut closed_adapter = std::pin::pin!(adapter_lane.next_event());
    assert_eq!(
        poll_once(closed_adapter.as_mut()),
        Poll::Ready(Err(StreamDeliveryError::OwnerRetired))
    );
    let mut closed_presence = std::pin::pin!(presence_lane.next_event());
    assert_eq!(
        poll_once(closed_presence.as_mut()),
        Poll::Ready(Err(StreamDeliveryError::OwnerRetired))
    );
    assert!(matches!(
        router.observe_adapter(),
        Err(LaneSubmissionError::OwnerRetired)
    ));
}

#[test]
fn detached_scan_lane_still_observes_stopped_while_ads_go_only_to_current() {
    let router = ObservationRouter::new();
    let first = std::sync::Arc::new(super::ScanDelivery::new(10.into()));
    let second = std::sync::Arc::new(super::ScanDelivery::new(11.into()));
    {
        let mut slot = router.scan.lock().unwrap();
        slot.current = std::sync::Arc::downgrade(&first);
        slot.live.push(std::sync::Arc::downgrade(&first));
    }
    router.publish_routed(
        BleEvent::ScanStarted {
            command_id: 10.into(),
            scan_id: 1.into(),
        },
        Some(10.into()),
    );
    first.detach();
    assert!(!first.is_native_ended());
    {
        let mut slot = router.scan.lock().unwrap();
        slot.current = std::sync::Arc::downgrade(&second);
        slot.live.push(std::sync::Arc::downgrade(&second));
    }
    router.publish_routed(
        BleEvent::ScanStarted {
            command_id: 11.into(),
            scan_id: 2.into(),
        },
        Some(11.into()),
    );

    router.publish_routed(
        BleEvent::ScanStopped {
            scan_id: 1.into(),
            result: bleng_core::ScanStopResult::Ok {
                reason: bleng_core::ScanStopReason::Requested {
                    command_id: 12.into(),
                },
            },
        },
        Some(10.into()),
    );

    assert!(first.is_native_ended());
    assert!(!second.is_native_ended());
}
