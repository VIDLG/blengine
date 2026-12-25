use super::*;
use crate::delegate::Delegate;
use bleng_core::{CommandId, ScanSessionId};

fn connected_state(id: ConnectionId) -> State {
    let mut state = State::new(DEFAULT_IO_TIMEOUT);
    let mut link = Connection::new(
        id,
        bleng_core::PeripheralId { value: id.value },
        "peer".to_owned(),
        CommandId { value: 1 },
    );
    link.phase = ConnectionPhase::Connected;
    link.connect_command = None;
    state.insert_connection(link);
    state
}

fn rssi(connection_id: ConnectionId, value: u64) -> IoOperation {
    IoOperation::Rssi {
        command: ReadRssiCommand {
            command_id: CommandId { value },
            connection_id,
        },
    }
}

fn discovering(id: ConnectionId) -> State {
    let mut state = connected_state(id);
    state
        .begin_discovery(DiscoverGattCommand {
            command_id: 2.into(),
            connection_id: id,
            gatt_session_id: 3.into(),
        })
        .unwrap();
    state
}

fn finish_step(
    draft: crate::model::Discovery,
    state: &mut State,
    events: &mut Vec<BleEvent>,
) -> Result<(), &'static str> {
    crate::discovery::finish_discovery(draft, state, events);
    Ok(())
}

#[test]
fn discovery_local_failure_resumes_queued_rssi_without_committing_the_draft() {
    use crate::discovery::{DiscoveryReply, handle_discovery_reply};
    let id = ConnectionId { value: 1 };
    let mut state = discovering(id);
    state.connection_mut(id).unwrap().gatt_session = Some(1.into());
    enqueue(&mut state, id, rssi(id, 4)).unwrap();
    let mut events = Vec::new();
    handle_discovery_reply(
        &mut state,
        id,
        DiscoveryReply::Services,
        None,
        &mut events,
        |_, _, _| Err("Apple attribute id space is exhausted"),
    );
    assert!(matches!(events.as_slice(), [
        BleEvent::CommandCompleted { command_id: first, error: Some(err) },
        BleEvent::CommandCompleted { command_id: second, error: Some(_) },
    ] if (first.value, second.value) == (2, 4) && err.category == bleng_core::BleErrorCategory::Internal));
    let link = state.connection(id).unwrap();
    assert_eq!(link.gatt_session, Some(1.into()));
    assert!(link.lane_is_free() && link.io.is_empty());
}

#[test]
fn discovery_keeps_only_queued_rssi_and_releases_it_on_success_or_error() {
    use crate::discovery::{DiscoveryReply, handle_discovery_reply};
    use crate::model::WatchdogKind;
    use bleng_core::BleErrorCategory;
    use objc2_foundation::NSError;

    let id = ConnectionId { value: 1 };
    let error =
        unsafe { NSError::errorWithDomain_code_userInfo(&NSString::from_str("test"), 1, None) };
    for failure in [None, Some(&*error)] {
        let mut state = discovering(id);
        let deadline = state.connection(id).unwrap().watchdog.active().unwrap();
        assert_eq!(deadline.1, WatchdogKind::Discovery);
        let mut events = Vec::new();
        for command in 4..=6 {
            enqueue(&mut state, id, rssi(id, command)).unwrap();
            drive_io(&mut state, id, &mut events);
        }
        assert_eq!(
            cancel_operation(&mut state, 2.into(), &mut events),
            CancelOutcome::NotCancellable
        );
        assert_eq!(
            cancel_operation(&mut state, 5.into(), &mut events),
            CancelOutcome::Requested
        );
        assert!(
            matches!(events.as_slice(), [BleEvent::CommandCompleted { command_id, error: Some(err) }]
            if command_id.value == 5 && err.category == BleErrorCategory::Cancelled)
        );
        let link = state.connection(id).unwrap();
        assert_eq!(link.watchdog.active(), Some(deadline));
        assert!(link.orphans.watchdog_active().is_none() && link.io.active().is_none());
        assert_eq!(link.io.len(), 2);
        events.clear();
        handle_discovery_reply(
            &mut state,
            id,
            DiscoveryReply::Services,
            failure,
            &mut events,
            finish_step,
        );
        if failure.is_none() {
            assert!(
                matches!(events.remove(0), BleEvent::GattDiscovered { database, .. } if database.gatt_session_id.value == 3)
            );
        }
        // No CBPeripheral is installed in this fixture. Each attempted dispatch therefore has
        // a deterministic missing-peripheral terminal, in FIFO order after discovery's terminal.
        assert!(matches!(events.as_slice(), [
            BleEvent::CommandCompleted { command_id: discovery, error },
            BleEvent::CommandCompleted { command_id: a, error: Some(first) },
            BleEvent::CommandCompleted { command_id: b, error: Some(second) },
        ] if discovery.value == 2 && error.is_some() == failure.is_some()
            && (a.value, b.value) == (4, 6) && first.category == BleErrorCategory::Internal
            && second.category == BleErrorCategory::Internal));
        let link = state.connection(id).unwrap();
        assert!(link.lane_is_free() && link.io.is_empty());
        events.clear();
        handle_discovery_reply(
            &mut state,
            id,
            DiscoveryReply::Services,
            None,
            &mut events,
            finish_step,
        );
        crate::shared::expire_locked(&mut state, id.value, deadline.0, &mut events);
        assert!(events.is_empty());
    }
}

#[test]
fn discovery_respects_the_io_limit_and_cannot_start_over_an_active_rssi() {
    let id = ConnectionId { value: 1 };
    let mut state = discovering(id);
    let deadline = state.connection(id).unwrap().watchdog.active();
    for offset in 0..bleng_core::MAX_PENDING_IO_PER_CONNECTION {
        enqueue(&mut state, id, rssi(id, 4 + offset as u64)).unwrap();
    }
    assert!(matches!(
        enqueue(&mut state, id, rssi(id, 2000)),
        Err(CommandDispatchError::ResourceExhausted { .. })
    ));
    assert_eq!(state.connection(id).unwrap().watchdog.active(), deadline);

    let mut state = connected_state(id);
    state.connection_mut(id).unwrap().io.set_active(rssi(id, 4));
    state.arm_watchdog(id, crate::model::WatchdogKind::Io);
    let deadline = state.connection(id).unwrap().watchdog.active();
    assert!(
        state
            .begin_discovery(DiscoverGattCommand {
                command_id: 5.into(),
                connection_id: id,
                gatt_session_id: 6.into(),
            })
            .is_err()
    );
    let link = state.connection(id).unwrap();
    assert!(link.discovery.is_none() && link.io.active().is_some());
    assert_eq!(link.watchdog.active(), deadline);
}

#[test]
fn discovery_invalidation_preserves_queued_rssi_until_the_matching_orphan_reply() {
    use crate::discovery::{DiscoveryReply, handle_discovery_reply};

    let id = ConnectionId { value: 1 };
    let mut state = discovering(id);
    state.connection_mut(id).unwrap().gatt_session = Some(1.into());
    enqueue(&mut state, id, rssi(id, 4)).unwrap();
    enqueue(&mut state, id, rssi(id, 5)).unwrap();
    let mut events = Vec::new();
    crate::connection::handle_services_modified(&mut state, id, &mut events);
    assert!(matches!(events.as_slice(), [
        BleEvent::CommandCompleted { command_id, error: Some(_) }, BleEvent::GattInvalidated { .. },
    ] if command_id.value == 2));
    let link = state.connection(id).unwrap();
    let token = link.orphans.watchdog_active().unwrap();
    assert!(link.watchdog.active().is_none() && link.io.active().is_none());
    events.clear();
    crate::connection::handle_services_modified(&mut state, id, &mut events);
    assert!(events.is_empty());
    assert!(enqueue(&mut state, id, rssi(id, 6)).is_err());
    assert_eq!(
        cancel_operation(&mut state, 4.into(), &mut events),
        CancelOutcome::Requested
    );
    assert_eq!(
        state.connection(id).unwrap().orphans.watchdog_active(),
        Some(token)
    );
    assert_eq!(state.connection(id).unwrap().io.len(), 1);
    events.clear();
    handle_discovery_reply(
        &mut state,
        id,
        DiscoveryReply::Services,
        None,
        &mut events,
        finish_step,
    );
    assert!(
        matches!(events.as_slice(), [BleEvent::CommandCompleted { command_id, error: Some(_) }] if command_id.value == 5)
    );
    let link = state.connection(id).unwrap();
    assert!(link.gatt_session.is_none() && link.orphans.watchdog_active().is_none());
    assert!(link.lane_is_free() && link.io.is_empty());
}

#[test]
fn discovery_rejects_session_work_and_new_rssi_behind_orphan_io() {
    use crate::state_tests::{native_characteristic, read_op};

    let id = ConnectionId { value: 1 };
    let native = native_characteristic();
    let mut state = discovering(id);
    let read = || read_op(id, 4, 9.into(), &native);
    assert!(matches!(
        enqueue(&mut state, id, read()),
        Err(CommandDispatchError::InvalidState { .. })
    ));
    assert!(state.connection(id).unwrap().io.is_empty());

    let mut state = connected_state(id);
    state.connection_mut(id).unwrap().io.set_active(read());
    state.arm_watchdog(id, crate::model::WatchdogKind::Io);
    crate::connection::handle_services_modified(&mut state, id, &mut Vec::new());
    assert!(state.connection(id).unwrap().orphans.has_io());
    assert!(matches!(
        enqueue(&mut state, id, rssi(id, 5)),
        Err(CommandDispatchError::InvalidState { .. })
    ));
}

#[test]
fn discovery_attribute_errors_and_orphans_release_only_the_matching_step() {
    use crate::discovery::{DiscoveryReply, handle_discovery_reply};
    use crate::model::{CharacteristicDraft, DiscoveryStage, ServiceDraft, WatchdogKind};
    use crate::state_tests::native_characteristic;
    use objc2_core_bluetooth::CBMutableService;
    use objc2_foundation::NSError;

    let id = ConnectionId { value: 1 };
    let uuid = unsafe { CBUUID::UUIDWithString(&NSString::from_str("FFF0")) };
    let service = || {
        NativeRetained(
            unsafe {
                CBMutableService::initWithType_primary(CBMutableService::alloc(), &uuid, true)
            }
            .into_super(),
        )
    };
    let expected = service();
    let other = service();
    let characteristic = native_characteristic();
    let wrong = native_characteristic();
    let error =
        unsafe { NSError::errorWithDomain_code_userInfo(&NSString::from_str("test"), 1, None) };
    for (descriptors, invalidate) in [(false, false), (true, false), (false, true), (true, true)] {
        let mut state = discovering(id);
        enqueue(&mut state, id, rssi(id, 4)).unwrap();
        let mut events = Vec::new();
        handle_discovery_reply(
            &mut state,
            id,
            DiscoveryReply::Services,
            None,
            &mut events,
            |mut draft, state, _| {
                draft.services.push(ServiceDraft {
                    id: 5.into(),
                    native: expected.clone(),
                    uuid: mapper::canonical_uuid(&uuid),
                    primary: true,
                    characteristics: vec![CharacteristicDraft {
                        id: 6.into(),
                        native: characteristic.clone(),
                        uuid: mapper::canonical_uuid(&*unsafe { characteristic.as_ref().UUID() }),
                        properties: mapper::properties(unsafe {
                            characteristic.as_ref().properties()
                        }),
                        descriptors: Vec::new(),
                    }],
                });
                draft.stage = if descriptors {
                    DiscoveryStage::Descriptors {
                        service: 0,
                        characteristic: 0,
                    }
                } else {
                    DiscoveryStage::Characteristics { service: 0 }
                };
                state.connection_mut(id).unwrap().discovery = Some(draft);
                state.arm_watchdog(id, WatchdogKind::Discovery);
                Ok(())
            },
        );
        assert!(events.is_empty());
        if invalidate {
            crate::connection::handle_services_modified(&mut state, id, &mut events);
        }
        let (stale, matched) = if descriptors {
            (
                DiscoveryReply::Descriptors(wrong.as_ref()),
                DiscoveryReply::Descriptors(characteristic.as_ref()),
            )
        } else {
            (
                DiscoveryReply::Characteristics(other.as_ref()),
                DiscoveryReply::Characteristics(expected.as_ref()),
            )
        };
        let deadlines = |state: &State| {
            let link = state.connection(id).unwrap();
            (link.watchdog.active(), link.orphans.watchdog_active())
        };
        let before = deadlines(&state);
        for reply in [DiscoveryReply::Services, stale] {
            handle_discovery_reply(
                &mut state,
                id,
                reply,
                Some(&error),
                &mut events,
                finish_step,
            );
            assert_eq!(events.len(), usize::from(invalidate));
            assert_eq!(deadlines(&state), before);
            assert_eq!(state.connection(id).unwrap().io.len(), 1);
        }
        handle_discovery_reply(
            &mut state,
            id,
            matched,
            Some(&error),
            &mut events,
            finish_step,
        );
        assert!(matches!(events.as_slice(), [
            BleEvent::CommandCompleted { command_id: a, error: Some(_) },
            BleEvent::CommandCompleted { command_id: b, error: Some(_) },
        ] if (a.value, b.value) == (2, 4)));
        assert_eq!(deadlines(&state), (None, None));
        assert!(state.connection(id).unwrap().io.is_empty());
    }
}

#[test]
fn discovery_disconnect_and_watchdog_abort_queued_rssi_once() {
    use bleng_core::BleErrorCategory;

    let id = ConnectionId { value: 1 };
    for (invalidate, timeout) in [(false, false), (false, true), (true, false), (true, true)] {
        let mut state = discovering(id);
        enqueue(&mut state, id, rssi(id, 4)).unwrap();
        let mut events = Vec::new();
        if invalidate {
            crate::connection::handle_services_modified(&mut state, id, &mut events);
        }
        let link = state.connection(id).unwrap();
        let token = if invalidate {
            link.orphans.watchdog_active().unwrap()
        } else {
            link.watchdog.active().unwrap().0
        };
        if timeout {
            crate::shared::expire_locked(&mut state, id.value, token, &mut events);
        }
        crate::connection::handle_disconnected(&mut state, id, None, &mut events);
        assert!(matches!(events.as_slice(), [
            BleEvent::CommandCompleted { command_id: first, error: Some(discovery) },
            BleEvent::CommandCompleted { command_id: second, error: Some(queued) },
            BleEvent::ConnectionStateChanged { .. },
        ] if (first.value, second.value) == (2, 4)
            && (discovery.category == BleErrorCategory::Timeout) == (timeout && !invalidate)
            && queued.category == BleErrorCategory::OperationAborted));
        assert!(state.connection(id).is_none());
        events.clear();
        crate::shared::expire_locked(&mut state, id.value, token, &mut events);
        assert!(events.is_empty());
    }
}

#[test]
fn native_lane_blocks_rssi_until_orphan_discovery_drains() {
    let id = ConnectionId { value: 1 };
    let mut state = connected_state(id);
    state
        .begin_discovery(DiscoverGattCommand {
            command_id: CommandId { value: 2 },
            connection_id: id,
            gatt_session_id: bleng_core::GattSessionId { value: 3 },
        })
        .unwrap();
    let mut events = Vec::new();
    crate::connection::handle_services_modified(&mut state, id, &mut events);
    let token = state
        .connection(id)
        .unwrap()
        .orphans
        .watchdog_active()
        .unwrap();
    assert!(matches!(
        enqueue(&mut state, id, rssi(id, 4)),
        Err(CommandDispatchError::InvalidState { .. })
    ));
    let link = state.connection_mut(id).unwrap();
    assert!(!link.lane_is_free());
    assert!(link.io.is_empty());
    link.clear_orphan_discovery(None);
    assert!(link.lane_is_free());
    enqueue(&mut state, id, rssi(id, 5)).unwrap();
    events.clear();
    crate::shared::expire_locked(&mut state, id.value, token, &mut events);
    assert!(events.is_empty());
    assert_eq!(state.connection(id).unwrap().io.len(), 1);
}

#[test]
fn native_lane_rejects_overflow_before_admission() {
    let id = ConnectionId { value: 1 };
    let mut state = connected_state(id);
    state.connection_mut(id).unwrap().io.set_active(rssi(id, 2));
    for value in 3..1_026 {
        enqueue(&mut state, id, rssi(id, value)).unwrap();
    }
    assert!(matches!(
        enqueue(&mut state, id, rssi(id, 1_026)),
        Err(CommandDispatchError::ResourceExhausted { .. })
    ));
    assert_eq!(state.connection(id).unwrap().io.len(), 1_024);
}

fn isolated_controller() -> Arc<Controller> {
    Arc::new(Controller {
        shared: Arc::new(crate::shared::shared(DEFAULT_IO_TIMEOUT)),
        queue: serial_queue("dev.blengine.bleng.apple.recovery.test"),
        lease: Mutex::new(None),
        restore_identifier: None,
        recovery_thread: Mutex::new(None),
    })
}

#[test]
fn require_owner_allows_cancelling_init_while_initializing_and_require_ready_rejects_it() {
    let mut state = State::new(DEFAULT_IO_TIMEOUT);
    let init_cmd = CommandId { value: 1 };
    state.initializing = true;
    state.init_command = Some(init_cmd);

    assert!(require_owner(&state).is_ok());
    assert!(require_ready(&state).is_err());
    let mut events = Vec::new();
    assert_eq!(
        cancel_operation(&mut state, init_cmd, &mut events),
        CancelOutcome::NotCancellable
    );
    assert!(events.is_empty());
}

#[test]
fn only_the_installed_delegate_may_change_state_even_for_the_same_peer() {
    let controller = isolated_controller();
    let old = Delegate::new(Arc::downgrade(&controller));
    let new = Delegate::new(Arc::downgrade(&controller));
    let id = ConnectionId { value: 10 };
    controller.shared.act(|state, _| {
        state.delegate = Some(NativeRetained(old.clone()));
    });
    old.act(|state, _| {
        state.delegate = Some(NativeRetained(new.clone()));
        state.connection_by_identifier.insert("peer".to_owned(), id);
    });
    old.act(|state, events| {
        state.connection_by_identifier.clear();
        events.push(command_completed(CommandId { value: 5 }, None));
    });
    assert!(new.act(|state, _| {
        assert_eq!(state.route_link_terminal("peer"), Some(id));
        assert!(!state.was_recently_completed(CommandId { value: 5 }));
        state.disposed = true;
        true
    }));
    assert!(!new.act(|_, _| true));
    drop(controller);
    assert!(!old.act(|_, _| true));
}

#[test]
fn recovery_denies_submission_but_preserves_stopped_scan_and_terminal_cancellation() {
    let controller = isolated_controller();
    struct Sink;
    impl bleng_core::BleEventSink for Sink {
        fn on_event(&self, _: BleEvent) -> Result<(), bleng_core::EventSinkError> {
            Ok(())
        }
    }
    let backend = Arc::new(AppleBackend {
        shared: controller.shared.clone(),
        controller,
        timers: TimerService::start(|_, _| {}).unwrap(),
        dispose_gate: Mutex::new(()),
    });
    let gate = bleng_core::BackendGate::new(backend.clone(), Arc::new(Sink)).unwrap();
    let scan = ScanSessionId { value: 8 };
    let target = CommandId { value: 3 };
    backend.shared.act(|state, events| {
        state.scans.finish_stop(scan);
        events.push(command_completed(target, None));
    });
    for phase in [Recovery::Lost, Recovery::Queued, Recovery::AwaitingState] {
        backend.shared.act(|state, _| {
            state.recovery = phase;
            assert!(matches!(
                require_ready(state),
                Err(CommandDispatchError::BackendUnavailable { .. })
            ));
        });
        backend
            .stop_scan(StopScanCommand {
                command_id: CommandId { value: 20 },
                scan_session_id: scan,
            })
            .unwrap();
        assert_eq!(
            backend.cancel_operation(CancelOperationRequest {
                target_command_id: target
            }),
            Ok(CancelOutcome::AlreadyTerminal)
        );
    }
    gate.dispose().unwrap();
    backend.controller.replace_if_needed();
    assert!(
        backend
            .active_resource_counts()
            .iter()
            .all(|(_, count)| *count == 0)
    );
}

#[test]
fn concurrent_dispose_serializes_and_drains_delegate_queue_before_returning() {
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::mpsc;

    let controller = isolated_controller();
    let backend = Arc::new(AppleBackend {
        shared: controller.shared.clone(),
        controller,
        timers: TimerService::start(|_, _| {}).unwrap(),
        dispose_gate: Mutex::new(()),
    });

    // Block the serial delegate queue so we prove `dispose_inner()` drains `self.queue` and
    // serializes a second concurrent `dispose()` behind that drain.
    let (entered_tx, entered_rx) = mpsc::channel();
    let (release_tx, release_rx) = mpsc::channel();
    let drained = Arc::new(AtomicBool::new(false));
    let drained_bg = Arc::clone(&drained);
    backend.controller.queue.0.exec_async(move || {
        entered_tx.send(()).unwrap();
        release_rx.recv_timeout(Duration::from_secs(5)).unwrap();
        drained_bg.store(true, Ordering::SeqCst);
    });
    entered_rx.recv_timeout(Duration::from_secs(5)).unwrap();

    let b1 = Arc::clone(&backend);
    let t1 = std::thread::spawn(move || b1.dispose());
    std::thread::sleep(Duration::from_millis(30));

    let b2 = Arc::clone(&backend);
    let (t2_done_tx, t2_done_rx) = mpsc::channel();
    let t2 = std::thread::spawn(move || {
        let res = b2.dispose();
        let _ = t2_done_tx.send(drained.load(Ordering::SeqCst));
        res
    });

    // Neither dispose caller may return while the delegate queue callback is still executing.
    assert!(
        t2_done_rx.recv_timeout(Duration::from_millis(80)).is_err(),
        "second dispose() returned before first dispose() finished draining delegate queue"
    );
    release_tx.send(()).unwrap();
    assert!(t2_done_rx.recv_timeout(Duration::from_secs(5)).unwrap());
    t1.join().unwrap().unwrap();
    t2.join().unwrap().unwrap();
}

#[test]
fn rollback_from_queued_recovery_preserves_lost_state_on_subsequent_loss() {
    use objc2_core_bluetooth::{CBManagerAuthorization, CBManagerState};

    // Regression for C2-3: when `replace_if_needed()` rolls back to the retained manager,
    // `state.recovery` must be `Recovery::Queued` (not `Recovery::AwaitingState`) before calling
    // `handle_adapter_state_change` so `Resetting`/`PoweredOff`/`Unknown` keeps `Recovery::Lost`
    // even when the prior snapshot was already `PoweredOff` (`was_usable == false`).
    for code in [
        CBManagerState::Resetting,
        CBManagerState::PoweredOff,
        CBManagerState::Unknown,
    ] {
        let mut state = connected_state(ConnectionId { value: 1 });
        let _ = state.quarantine_connection(ConnectionId { value: 1 });
        state.adapter = crate::mapper::adapter_snapshot(
            CBManagerState::PoweredOff,
            CBManagerAuthorization::AllowedAlways,
        );
        state.recovery = Recovery::Queued;
        let mut events = Vec::new();
        let _ = crate::connection::handle_adapter_state_change(
            &mut state,
            code,
            CBManagerAuthorization::AllowedAlways,
            &mut events,
        );
        assert_eq!(
            state.recovery,
            Recovery::Lost,
            "rollback with {code:?} must keep Recovery::Lost armed"
        );
    }
}

#[test]
fn reentrant_dispose_from_delegate_queue_does_not_deadlock_on_dispose_gate() {
    use std::sync::mpsc;

    let controller = isolated_controller();
    let backend = Arc::new(AppleBackend {
        shared: controller.shared.clone(),
        controller,
        timers: TimerService::start(|_, _| {}).unwrap(),
        dispose_gate: Mutex::new(()),
    });

    // Simulate a delegate callback running on this backend's serial queue that calls `dispose()`
    // re-entrantly while an external caller already holds `dispose_gate` waiting in `exec_sync`.
    let (entered_tx, entered_rx) = mpsc::channel();
    let (release_tx, release_rx) = mpsc::channel();
    let bg_backend = Arc::clone(&backend);
    backend.controller.queue.0.exec_async(move || {
        let _queue_guard = crate::delegate::DelegateQueueGuard::enter(&bg_backend.controller);
        entered_tx.send(()).unwrap();
        release_rx.recv_timeout(Duration::from_secs(5)).unwrap();
        // External thread now holds `dispose_gate` and is blocked inside `queue.exec_sync`:
        // this re-entrant `dispose()` MUST return `Ok(())` immediately instead of deadlocking.
        bg_backend.dispose().unwrap();
    });
    entered_rx.recv_timeout(Duration::from_secs(5)).unwrap();

    let external = Arc::clone(&backend);
    let (done_tx, done_rx) = mpsc::channel();
    let t = std::thread::spawn(move || {
        let res = external.dispose();
        let _ = done_tx.send(res);
    });
    std::thread::sleep(Duration::from_millis(40));
    release_tx.send(()).unwrap();
    done_rx
        .recv_timeout(Duration::from_secs(3))
        .expect("re-entrant dispose from delegate queue deadlocked")
        .unwrap();
    t.join().unwrap();
}

#[test]
fn repeat_external_dispose_joins_recovery_worker_after_reentrant_dispose() {
    use crate::backend::AppleBackend;
    use bleng_core::BleBackend;
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::{Arc, Mutex, mpsc};

    let shared = Arc::new(Shared::new(State::new(Duration::from_secs(30))));
    let controller = Arc::new(Controller {
        shared: Arc::clone(&shared),
        queue: crate::native::NativeQueue(dispatch2::DispatchQueue::new(
            "dev.blengine.test.repeat-dispose",
            dispatch2::DispatchQueueAttr::SERIAL,
        )),
        lease: Mutex::new(None),
        restore_identifier: None,
        recovery_thread: Mutex::new(None),
    });
    let timers = bleng_backend_kit::timer::TimerService::start(|_, _| {}).unwrap();
    let backend = Arc::new(AppleBackend {
        shared,
        controller,
        timers,
        dispose_gate: Mutex::new(()),
    });

    // Simulate a recovery thread calling `dispose()` re-entrantly (which skips joining itself)
    // and then continuing work until released; a subsequent external `dispose()` must still
    // join `recovery_thread` before returning `Ok(())`.
    let (disposed_tx, disposed_rx) = mpsc::channel();
    let (finish_tx, finish_rx) = mpsc::channel();
    let worker_finished = Arc::new(AtomicBool::new(false));
    let worker_backend = Arc::clone(&backend);
    let worker_flag = Arc::clone(&worker_finished);
    let handle = std::thread::spawn(move || {
        let _guard = crate::recovery::RecoveryThreadGuard::enter(&worker_backend.controller);
        worker_backend.dispose().unwrap();
        disposed_tx.send(()).unwrap();
        finish_rx.recv_timeout(Duration::from_secs(5)).unwrap();
        worker_flag.store(true, Ordering::Release);
    });
    *backend.controller.recovery_thread.lock().unwrap() = Some(handle);

    disposed_rx.recv_timeout(Duration::from_secs(5)).unwrap();

    let external_backend = Arc::clone(&backend);
    let (ext_done_tx, ext_done_rx) = mpsc::channel();
    let ext = std::thread::spawn(move || {
        external_backend.dispose().unwrap();
        ext_done_tx.send(()).unwrap();
    });
    // External dispose must still be waiting for the recovery thread to finish.
    assert!(
        ext_done_rx.recv_timeout(Duration::from_millis(60)).is_err(),
        "repeat external dispose() must wait to join recovery_thread"
    );
    finish_tx.send(()).unwrap();
    ext_done_rx
        .recv_timeout(Duration::from_secs(3))
        .expect("repeat external dispose() should complete once recovery_thread exits");
    assert!(
        worker_finished.load(Ordering::Acquire),
        "recovery_thread must have finished before external dispose() returned"
    );
    ext.join().unwrap();
}

#[test]
fn reentrant_delegate_dispose_keeps_process_lease_until_external_dispose_drains_queue() {
    use crate::backend::AppleBackend;
    use bleng_backend_kit::lease::ProcessLease;
    use bleng_core::BleBackend;
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::{Arc, Mutex, mpsc};

    static TEST_APPLE_LEASE: AtomicBool = AtomicBool::new(false);
    let lease = ProcessLease::acquire(&TEST_APPLE_LEASE, "busy").expect("acquire test lease");
    let shared = Arc::new(Shared::new(State::new(Duration::from_secs(30))));
    let controller = Arc::new(Controller {
        shared: Arc::clone(&shared),
        queue: crate::native::NativeQueue(dispatch2::DispatchQueue::new(
            "dev.blengine.test.delegate-lease",
            dispatch2::DispatchQueueAttr::SERIAL,
        )),
        lease: Mutex::new(Some(lease)),
        restore_identifier: None,
        recovery_thread: Mutex::new(None),
    });
    let timers = bleng_backend_kit::timer::TimerService::start(|_, _| {}).unwrap();
    let backend = Arc::new(AppleBackend {
        shared,
        controller,
        timers,
        dispose_gate: Mutex::new(()),
    });

    let (disposed_tx, disposed_rx) = mpsc::channel();
    let (release_tx, release_rx) = mpsc::channel();
    let held_during_callback = Arc::new(AtomicBool::new(false));
    let bg_backend = Arc::clone(&backend);
    let bg_flag = Arc::clone(&held_during_callback);
    backend.controller.queue.0.exec_async(move || {
        let _guard = crate::delegate::DelegateQueueGuard::enter(&bg_backend.controller);
        bg_backend.dispose().unwrap();
        bg_flag.store(TEST_APPLE_LEASE.load(Ordering::Acquire), Ordering::Release);
        disposed_tx.send(()).unwrap();
        release_rx.recv_timeout(Duration::from_secs(5)).unwrap();
    });

    disposed_rx.recv_timeout(Duration::from_secs(5)).unwrap();
    assert!(
        held_during_callback.load(Ordering::Acquire),
        "re-entrant delegate-queue dispose() must NOT drop ProcessLease while delegate block is still executing"
    );
    assert!(
        TEST_APPLE_LEASE.load(Ordering::Acquire),
        "ProcessLease must remain held until external dispose() drains the delegate queue"
    );

    release_tx.send(()).unwrap();
    backend.dispose().unwrap();
    assert!(
        !TEST_APPLE_LEASE.load(Ordering::Acquire),
        "external dispose() must release ProcessLease after draining the delegate queue"
    );
}

#[test]
fn cb_uuid_rejects_malformed_uuid_without_objc_exception_and_require_ready_rejects_pending_init() {
    let bad = bleng_core::BluetoothUuid {
        value: "not-a-valid-uuid".to_owned(),
    };
    assert!(matches!(
        crate::mapper::cb_uuid(&bad),
        Err(CommandDispatchError::InvalidRequest { .. })
    ));

    let mut state = State::new(Duration::from_secs(30));
    state.initializing = false;
    state.init_command = Some(CommandId { value: 1 });
    assert!(matches!(
        require_ready(&state),
        Err(CommandDispatchError::InvalidState { .. })
    ));
}
