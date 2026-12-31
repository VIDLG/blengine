use std::{
    future::{Future, pending, poll_fn},
    sync::Arc,
    task::{Context, Poll, Wake, Waker},
    thread,
    time::{Duration, Instant},
};

use bleng_core::{
    AdapterSnapshot, AdapterState, AdvertisementObservation, AuthorizationState, BleEvent,
    EventIngressStatus, InitializeCommand, ManufacturerData, ScanOptions, StartScanCommand,
};
use bleng_testkit::{EventScenario, RecordedCommand, ScenarioBackend, ScenarioBackendHandle};

use crate::{
    Bleng, BlengError, CancelOutcome,
    lanes::{ScanDeliveryError, ScanEvent},
};

fn block_on_without_runtime<T>(future: impl Future<Output = T>) -> T {
    struct Caller(thread::Thread);
    impl Wake for Caller {
        fn wake(self: Arc<Self>) {
            self.0.unpark();
        }
    }

    assert!(tokio::runtime::Handle::try_current().is_err());
    let waker = Waker::from(Arc::new(Caller(thread::current())));
    let mut context = Context::from_waker(&waker);
    let mut future = std::pin::pin!(future);
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        assert!(Instant::now() < deadline, "foreign-executor wait stalled");
        if let Poll::Ready(output) = future.as_mut().poll(&mut context) {
            return output;
        }
        thread::park_timeout(deadline.saturating_duration_since(Instant::now()));
    }
}

fn scan_fixture(complete_scan: bool) -> (Arc<Bleng>, ScenarioBackendHandle) {
    let scan = RecordedCommand::StartScan(StartScanCommand {
        command_id: 2.into(),
        scan_session_id: 1.into(),
        options: ScanOptions::default(),
    });
    scan_fixture_with_scenario(if complete_scan {
        EventScenario::emit_before_return(
            scan,
            vec![
                BleEvent::ScanStarted {
                    command_id: 2.into(),
                    scan_id: 1.into(),
                },
                BleEvent::CommandCompleted {
                    command_id: 2.into(),
                    error: None,
                },
            ],
        )
    } else {
        EventScenario::accept(scan)
    })
}

fn scan_fixture_with_scenario(scan: EventScenario) -> (Arc<Bleng>, ScenarioBackendHandle) {
    let (backend, handle) = ScenarioBackend::scripted([
        EventScenario::emit_before_return(
            RecordedCommand::Initialize(InitializeCommand {
                command_id: 1.into(),
            }),
            vec![
                BleEvent::AdapterSnapshotChanged {
                    command_id: Some(1.into()),
                    snapshot: AdapterSnapshot {
                        state: AdapterState::PoweredOn,
                        scan_authorization: AuthorizationState::Authorized,
                        connection_authorization: AuthorizationState::Authorized,
                        name: None,
                    },
                },
                BleEvent::CommandCompleted {
                    command_id: 1.into(),
                    error: None,
                },
            ],
        ),
        scan,
    ]);
    let bleng = Bleng::new().unwrap();
    block_on_without_runtime(bleng.assemble_backend(Arc::new(backend))).unwrap();
    block_on_without_runtime(bleng.begin_initialize().unwrap().wait(2000)).unwrap();
    (bleng, handle)
}

#[test]
fn timeout_and_success_without_caller_runtime_preserve_start_result() {
    let (bleng, handle) = scan_fixture(true);
    let owner = Arc::clone(&bleng.owner);
    let release = block_on_without_runtime(
        bleng
            .owner
            .run_task(async move { owner.hold_actor_for_test().await }),
    )
    .unwrap();
    let operation = bleng.begin_start_scan(ScanOptions::default()).unwrap();

    assert!(matches!(
        block_on_without_runtime(operation.observe_with_timeout(10, pending::<()>())),
        Err(BlengError::Timeout)
    ));
    let value = block_on_without_runtime(operation.observe_with_timeout(86_400_000, async {
        assert!(tokio::runtime::Handle::try_current().is_ok());
        tokio::time::sleep(Duration::from_millis(1)).await;
        String::from("observed")
    }))
    .unwrap();
    assert_eq!(value, "observed");
    assert_eq!(handle.commands().len(), 1);
    assert_eq!(handle.dispose_count(), 0);

    release.notify_one();
    assert_eq!(
        block_on_without_runtime(operation.wait(2000)).unwrap(),
        1.into()
    );
    assert!(matches!(
        block_on_without_runtime(operation.wait(2000)),
        Err(BlengError::OperationResultConsumed)
    ));
    assert_eq!(handle.commands().len(), 2);
    block_on_without_runtime(bleng.shutdown()).unwrap();
    assert_eq!(handle.dispose_count(), 1);
    assert!(handle.contract_violations().is_empty());
}

#[test]
fn timeout_uses_private_timer_with_timerless_caller_runtimes() {
    let callers = [
        tokio::runtime::Builder::new_current_thread()
            .build()
            .unwrap(),
        tokio::runtime::Builder::new_multi_thread()
            .worker_threads(1)
            .build()
            .unwrap(),
    ];
    for caller in callers {
        caller.block_on(async {
            let bleng = Bleng::new().unwrap();
            let (backend, _) = ScenarioBackend::scripted([]);
            bleng.assemble_backend(Arc::new(backend)).await.unwrap();
            let operation = bleng.begin_start_scan(ScanOptions::default()).unwrap();
            assert!(matches!(
                operation.observe_with_timeout(1, pending::<()>()).await,
                Err(BlengError::Timeout)
            ));
            bleng.shutdown().await.unwrap();
        });
    }
}

#[test]
fn invalid_timeout_does_not_poll_observation_or_consume_start_result() {
    use std::sync::atomic::{AtomicUsize, Ordering};

    let (bleng, handle) = scan_fixture(true);
    let operation = bleng.begin_start_scan(ScanOptions::default()).unwrap();
    let polls = Arc::new(AtomicUsize::new(0));
    for timeout_ms in [0, 86_400_001, u64::MAX] {
        let polled = Arc::clone(&polls);
        assert!(matches!(
            block_on_without_runtime(operation.observe_with_timeout(
                timeout_ms,
                poll_fn(move |_| {
                    polled.fetch_add(1, Ordering::SeqCst);
                    Poll::Ready(())
                }),
            )),
            Err(BlengError::InvalidTimeout)
        ));
    }
    assert_eq!(polls.load(Ordering::SeqCst), 0);
    assert_eq!(
        block_on_without_runtime(operation.wait(2000)).unwrap(),
        1.into()
    );
    block_on_without_runtime(bleng.shutdown()).unwrap();
    assert_eq!(handle.dispose_count(), 1);
}

#[test]
fn scan_lane_delivers_start_failure_without_wait_for_late_backend_error() {
    for wait_mode in 0..3 {
        let (bleng, handle) = scan_fixture(false);
        let handoff = bleng.begin_scan_lane(ScanOptions::default()).unwrap();
        if wait_mode == 1 {
            assert!(matches!(
                block_on_without_runtime(handoff.operation.wait(1)),
                Err(BlengError::Timeout)
            ));
        } else if wait_mode == 2 {
            let mut wait = Box::pin(handoff.operation.wait(2000));
            assert!(
                wait.as_mut()
                    .poll(&mut Context::from_waker(Waker::noop()))
                    .is_pending()
            );
            drop(wait);
        }
        let error = bleng_core::BleEventError {
            category: bleng_core::BleErrorCategory::Internal,
            message: "late start failure".into(),
            platform_details: None,
        };
        assert_eq!(
            handle.emit(BleEvent::CommandCompleted {
                command_id: handoff.operation.command_id(),
                error: Some(error.clone()),
            }),
            EventIngressStatus::Delivered
        );
        let event = block_on_without_runtime(handoff.delivery.next_event());
        assert_eq!(event, Err(ScanDeliveryError::StartFailed));
        // A timed-out (mode 1) or dropped (mode 2) wait handed its claim back, so every mode
        // reads the same late failure.
        let result = block_on_without_runtime(handoff.operation.wait(2000));
        assert!(
            matches!(&result, Err(BlengError::Operation { error: actual }) if *actual == error),
            "wait_mode={wait_mode}: {result:?}"
        );
        block_on_without_runtime(bleng.shutdown()).unwrap();
    }
}

#[test]
fn scan_lane_reports_start_failed_for_admission_and_dispatch_rejection() {
    for dispatch in [false, true] {
        let (bleng, handle) = if dispatch {
            scan_fixture_with_scenario(EventScenario::reject(
                RecordedCommand::StartScan(StartScanCommand {
                    command_id: 2.into(),
                    scan_session_id: 1.into(),
                    options: ScanOptions::default(),
                }),
                bleng_core::CommandDispatchError::InvalidState {
                    detail: "start rejected".into(),
                },
            ))
        } else {
            let (backend, handle) = ScenarioBackend::scripted([]);
            let bleng = Bleng::new().unwrap();
            block_on_without_runtime(bleng.assemble_backend(Arc::new(backend))).unwrap();
            (bleng, handle)
        };
        let handoff = bleng.begin_scan_lane(ScanOptions::default()).unwrap();
        assert_eq!(
            block_on_without_runtime(handoff.delivery.next_event()),
            Err(ScanDeliveryError::StartFailed)
        );
        let result = block_on_without_runtime(handoff.operation.wait(2000));
        if dispatch {
            assert!(matches!(result, Err(BlengError::DispatchRejected { .. })));
            assert_eq!(handle.commands().len(), 2);
        } else {
            assert!(matches!(
                result,
                Err(BlengError::NotReady {
                    reason: crate::BlengNotReadyReason::NotInitialized
                })
            ));
            assert!(handle.commands().is_empty());
        }
        block_on_without_runtime(bleng.shutdown()).unwrap();
    }
}

#[test]
fn scan_lane_lifecycle_rejection_on_close_or_fault_reports_owner_retired_not_start_failed() {
    for fault in [false, true] {
        let (bleng, handle) = scan_fixture(false);
        let owner = Arc::clone(&bleng.owner);
        let release = block_on_without_runtime(
            bleng
                .owner
                .run_task(async move { owner.hold_actor_for_test().await }),
        )
        .unwrap();
        let handoff = bleng.begin_scan_lane(ScanOptions::default()).unwrap();
        if fault {
            bleng.owner.fault_read_runtime_for_test();
        } else {
            bleng.owner.request_close();
        }
        release.notify_one();
        block_on_without_runtime(bleng.shutdown()).unwrap();
        let result = block_on_without_runtime(handoff.operation.wait(2000));
        if fault {
            assert!(matches!(result, Err(BlengError::TransportFault)));
        } else {
            assert!(matches!(result, Err(BlengError::Closed)));
        }
        assert_eq!(
            block_on_without_runtime(handoff.delivery.next_event()),
            Err(ScanDeliveryError::OwnerRetired)
        );
        assert_eq!(handle.commands().len(), 1);
        assert_eq!(handle.dispose_count(), 1);
    }
}

#[test]
fn actor_routed_cancellation_needs_no_caller_runtime() {
    let (bleng, _) = scan_fixture(true);
    let operation = bleng.begin_start_scan(ScanOptions::default()).unwrap();
    block_on_without_runtime(operation.wait(2000)).unwrap();
    assert_eq!(
        block_on_without_runtime(operation.cancel()).unwrap(),
        CancelOutcome::AlreadyTerminal
    );
    assert_eq!(
        block_on_without_runtime(bleng.cancel_operation(999.into())).unwrap(),
        CancelOutcome::NotInFlight
    );
    block_on_without_runtime(bleng.shutdown_checked()).unwrap();
}

#[test]
fn scan_lane_preclaim_cancel_reports_start_failed_without_dispatch() {
    let (bleng, handle) = scan_fixture(false);
    let owner = Arc::clone(&bleng.owner);
    let release = block_on_without_runtime(
        bleng
            .owner
            .run_task(async move { owner.hold_actor_for_test().await }),
    )
    .unwrap();
    let handoff = bleng.begin_scan_lane(ScanOptions::default()).unwrap();
    assert_eq!(
        block_on_without_runtime(handoff.operation.cancel()).unwrap(),
        CancelOutcome::Requested
    );
    assert_eq!(
        block_on_without_runtime(handoff.delivery.next_event()),
        Err(ScanDeliveryError::StartFailed)
    );
    release.notify_one();
    assert!(matches!(
        block_on_without_runtime(handoff.operation.wait(2000)),
        Err(BlengError::Cancelled)
    ));
    block_on_without_runtime(bleng.shutdown()).unwrap();
    assert_eq!(handle.commands().len(), 1);
}

#[test]
fn observation_task_panic_keeps_worker_failure_mapping_and_cleanup() {
    let (bleng, handle) = scan_fixture(false);
    let operation = bleng.begin_start_scan(ScanOptions::default()).unwrap();
    assert!(matches!(
        block_on_without_runtime(operation.observe_with_timeout(2000, async {
            panic!("observation task failed");
        })),
        Err(BlengError::WorkerStopped)
    ));
    assert!(matches!(
        block_on_without_runtime(operation.wait(2000)),
        Err(BlengError::TransportFault)
    ));
    block_on_without_runtime(bleng.shutdown()).unwrap();
    assert_eq!(handle.dispose_count(), 1);
}

#[test]
fn advertisement_burst_over_ingress_capacity_drops_excess_without_faulting_runtime() {
    use bleng_core::{ScanStopReason, ScanStopResult, StopScanCommand};

    let (backend, handle) = ScenarioBackend::scripted([
        EventScenario::emit_before_return(
            RecordedCommand::Initialize(InitializeCommand {
                command_id: 1.into(),
            }),
            vec![
                BleEvent::AdapterSnapshotChanged {
                    command_id: Some(1.into()),
                    snapshot: AdapterSnapshot {
                        state: AdapterState::PoweredOn,
                        scan_authorization: AuthorizationState::Authorized,
                        connection_authorization: AuthorizationState::Authorized,
                        name: None,
                    },
                },
                BleEvent::CommandCompleted {
                    command_id: 1.into(),
                    error: None,
                },
            ],
        ),
        EventScenario::emit_before_return(
            RecordedCommand::StartScan(StartScanCommand {
                command_id: 2.into(),
                scan_session_id: 1.into(),
                options: ScanOptions::default(),
            }),
            vec![
                BleEvent::ScanStarted {
                    command_id: 2.into(),
                    scan_id: 1.into(),
                },
                BleEvent::CommandCompleted {
                    command_id: 2.into(),
                    error: None,
                },
            ],
        ),
        EventScenario::emit_before_return(
            RecordedCommand::StopScan(StopScanCommand {
                command_id: 3.into(),
                scan_session_id: 1.into(),
            }),
            vec![
                BleEvent::ScanStopped {
                    scan_id: 1.into(),
                    result: ScanStopResult::Ok {
                        reason: ScanStopReason::Requested {
                            command_id: 3.into(),
                        },
                    },
                },
                BleEvent::CommandCompleted {
                    command_id: 3.into(),
                    error: None,
                },
            ],
        ),
    ]);
    let bleng = Bleng::new().unwrap();
    block_on_without_runtime(bleng.assemble_backend(Arc::new(backend))).unwrap();
    block_on_without_runtime(bleng.begin_initialize().unwrap().wait(2000)).unwrap();

    let handoff = bleng.begin_scan_lane(ScanOptions::default()).unwrap();
    let scan_id = block_on_without_runtime(handoff.operation.wait(2000)).unwrap();

    let owner = Arc::clone(&bleng.owner);
    let release = block_on_without_runtime(
        bleng
            .owner
            .run_task(async move { owner.hold_actor_for_test().await }),
    )
    .unwrap();

    for marker in 0..700u16 {
        let status = handle.emit(BleEvent::AdvertisementObserved {
            advertisement: AdvertisementObservation {
                scan_session_id: scan_id,
                peripheral_id: 17.into(),
                local_name: None,
                advertised_services: vec![],
                manufacturer_data: vec![ManufacturerData {
                    company_id: marker,
                    payload: vec![1, 2, 3],
                }],
                service_data: vec![],
                rssi: Some(-50),
                connectable: Some(true),
            },
        });
        assert_eq!(status, EventIngressStatus::Delivered);
    }

    release.notify_one();

    let first = block_on_without_runtime(handoff.delivery.next_event());
    assert!(
        matches!(
            first,
            Ok(ScanEvent::Advertisement { .. }) | Err(ScanDeliveryError::AdvertisementOverflow)
        ),
        "unexpected first scan delivery result after burst: {first:?}"
    );
    handoff.delivery.detach();
    block_on_without_runtime(bleng.begin_stop_scan(scan_id).unwrap().wait(2000)).unwrap();
    block_on_without_runtime(bleng.shutdown()).unwrap();
}

#[test]
fn bleng_open_and_watch_adapter_observe_initial_and_live_snapshot_updates() {
    let (backend, handle) = ScenarioBackend::scripted([EventScenario::emit_before_return(
        RecordedCommand::Initialize(InitializeCommand {
            command_id: 1.into(),
        }),
        vec![
            BleEvent::AdapterSnapshotChanged {
                command_id: Some(1.into()),
                snapshot: AdapterSnapshot {
                    state: AdapterState::PoweredOn,
                    scan_authorization: AuthorizationState::Authorized,
                    connection_authorization: AuthorizationState::Authorized,
                    name: Some("open-adapter".to_owned()),
                },
            },
            BleEvent::CommandCompleted {
                command_id: 1.into(),
                error: None,
            },
        ],
    )]);

    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_time()
        .build()
        .unwrap();
    runtime.block_on(async {
        let (bleng, snapshot) = Bleng::open(Arc::new(backend), Duration::from_secs(2))
            .await
            .unwrap();
        assert_eq!(snapshot.state, AdapterState::PoweredOn);
        assert_eq!(bleng.adapter_snapshot(), snapshot);
        assert!(bleng.capabilities().is_some());

        let mut watch = bleng.watch_adapter();
        assert_eq!(watch.borrow().clone(), snapshot);

        let powered_off = AdapterSnapshot {
            state: AdapterState::PoweredOff,
            scan_authorization: AuthorizationState::Authorized,
            connection_authorization: AuthorizationState::Authorized,
            name: Some("open-adapter".to_owned()),
        };
        assert_eq!(
            handle.emit(BleEvent::AdapterSnapshotChanged {
                command_id: None,
                snapshot: powered_off.clone(),
            }),
            EventIngressStatus::Delivered
        );
        tokio::time::timeout(Duration::from_secs(2), watch.changed())
            .await
            .unwrap()
            .unwrap();
        assert_eq!(watch.borrow_and_update().clone(), powered_off);
        assert_eq!(bleng.adapter_snapshot(), powered_off);

        bleng.shutdown().await.unwrap();
    });
}
