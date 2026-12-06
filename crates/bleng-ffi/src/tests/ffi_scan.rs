use std::{
    future::{Future, poll_fn},
    mem::size_of,
    panic::{AssertUnwindSafe, catch_unwind, resume_unwind},
    sync::Arc,
    sync::mpsc as std_mpsc,
    task::Poll,
    thread,
    time::Duration,
};

use crate::views::scan::{CentralScan, ScanSessionError};
use crate::{
    BlengFfiError, Central, CentralPeripheral, ForeignScanDeliverySnapshot, ForeignScanObservation,
    OperationFailure,
};
use bleng::lanes::{ScanDeliveryError, ScanEvent};
use bleng::{BlengBusyReason, BlengError, CancelOutcome};
use bleng_core::{
    AdapterSnapshot, AdapterState, AdvertisementObservation, AuthorizationState, BleErrorCategory,
    BleEvent, BleEventError, BluetoothUuid, CommandDispatchError, CommandId, ConnectCommand,
    ConnectionPriority, ConnectionState, ConnectionStateResult, DisconnectCommand,
    DiscoverGattCommand, EventIngressStatus, InitializeCommand, ManufacturerData, MtuCommand,
    MtuInfo, ReadCharacteristicCommand, ReadDescriptorCommand, ReadRssiCommand, ScanOptions,
    ScanStopReason, ScanStopResult, ServiceData, SetConnectionPriorityCommand, StartScanCommand,
    StopScanCommand, WriteCharacteristicCommand, WriteDescriptorCommand, WriteType,
};
use bleng_testkit::{EventScenario, RecordedCommand, ScenarioBackend, ScenarioBackendHandle};
use tokio::sync::oneshot;

const WAIT_MS: u32 = 2_000;
const WAIT_MS_U64: u64 = WAIT_MS as u64;
const PENDING_PULL_MS: u32 = 60_000;
const PENDING_PULL_MS_U64: u64 = PENDING_PULL_MS as u64;
const INVALID_LONG_TIMEOUT_MS: u32 = 24 * 60 * 60 * 1_000 + 1;
const INVALID_LONG_TIMEOUT_MS_U64: u64 = INVALID_LONG_TIMEOUT_MS as u64;

fn run<F: Future<Output = ()>>(test: impl FnOnce() -> F) {
    let (cancel_tx, cancel_rx) = oneshot::channel();
    let (finished_tx, finished_rx) = std_mpsc::sync_channel(1);
    let watchdog = thread::spawn(move || {
        if finished_rx.recv_timeout(Duration::from_secs(10)).is_err() {
            let _ = cancel_tx.send(());
        }
    });
    let result = catch_unwind(AssertUnwindSafe(|| {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .build()
            .unwrap();
        runtime.block_on(async {
            tokio::select! {
                biased;
                _ = cancel_rx => panic!("external FFI scan test deadline expired"),
                () = test() => {},
            }
        });
    }));
    let _ = finished_tx.send(());
    watchdog.join().expect("FFI scan watchdog failed to join");
    if let Err(panic) = result {
        resume_unwind(panic);
    }
}

fn scan_options() -> ScanOptions {
    ScanOptions::default()
}

fn assert_failure_value(failure: OperationFailure, domain: bleng_core::FailureDomain, code: &str) {
    assert_eq!(failure.domain, domain);
    assert_eq!(failure.code, code);
}

fn assert_ffi_failure<T>(
    result: Result<T, BlengFfiError>,
    domain: bleng_core::FailureDomain,
    code: &str,
) {
    let BlengFfiError::Operation { failure } = result.err().expect("expected projected failure");
    assert_failure_value(failure, domain, code);
}

fn connect(command: u64, connection: u64, peripheral: u64, events: Vec<BleEvent>) -> EventScenario {
    EventScenario::emit_before_return(
        RecordedCommand::Connect(ConnectCommand {
            auto_connect: false,
            command_id: command.into(),
            connection_id: connection.into(),
            peripheral_id: peripheral.into(),
        }),
        events,
    )
}

fn connected(command: u64, connection: u64) -> BleEvent {
    BleEvent::ConnectionStateChanged {
        command_id: Some(command.into()),
        connection_id: connection.into(),
        result: ConnectionStateResult::Ok {
            state: ConnectionState::Connected,
        },
    }
}

fn advertised() -> Vec<EventScenario> {
    vec![
        start(
            2,
            1,
            vec![
                started(2, 1),
                observed_ad(advertisement(1, 0)),
                completed(2),
            ],
        ),
        connect(3, 2, 17, vec![connected(3, 2), completed(3)]),
    ]
}

async fn begin_connection(fixture: &mut Fixture) -> Arc<crate::CentralConnection> {
    let scan = Arc::clone(fixture.central())
        .begin_scan(scan_options())
        .expect("scan submission");
    scan.wait_started(WAIT_MS).await.expect("scan start");
    fixture.source.observed(completed(2)).await;
    let ForeignScanObservation::Advertisement { advertisement } =
        scan.next_observation(WAIT_MS).await.expect("advertisement")
    else {
        panic!("expected advertisement observation");
    };
    advertisement
        .peripheral
        .begin_connect(false)
        .expect("connect submission")
        .wait(WAIT_MS)
        .await
        .expect("connection capability")
}

fn adapter_ready() -> BleEvent {
    BleEvent::AdapterSnapshotChanged {
        command_id: None,
        snapshot: AdapterSnapshot {
            state: AdapterState::PoweredOn,
            scan_authorization: AuthorizationState::Authorized,
            connection_authorization: AuthorizationState::Authorized,
            name: None,
        },
    }
}

fn initialization() -> EventScenario {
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
            completed(1),
        ],
    )
}

fn start(command: u64, scan: u64, events: Vec<BleEvent>) -> EventScenario {
    EventScenario::emit_before_return(
        RecordedCommand::StartScan(StartScanCommand {
            command_id: command.into(),
            scan_session_id: scan.into(),
            options: ScanOptions::default(),
        }),
        events,
    )
}

fn started(command: u64, scan: u64) -> BleEvent {
    BleEvent::ScanStarted {
        command_id: command.into(),
        scan_id: scan.into(),
    }
}

fn completed(command: u64) -> BleEvent {
    BleEvent::CommandCompleted {
        command_id: command.into(),
        error: None,
    }
}

fn stopped(command: u64, scan: u64) -> BleEvent {
    BleEvent::ScanStopped {
        scan_id: scan.into(),
        result: ScanStopResult::Ok {
            reason: ScanStopReason::Requested {
                command_id: command.into(),
            },
        },
    }
}

fn stop(command: u64, scan: u64, events: Vec<BleEvent>) -> EventScenario {
    EventScenario::emit_before_return(
        RecordedCommand::StopScan(StopScanCommand {
            command_id: command.into(),
            scan_session_id: scan.into(),
        }),
        events,
    )
}

fn successful_stop(command: u64, scan: u64) -> EventScenario {
    stop(
        command,
        scan,
        vec![stopped(command, scan), completed(command)],
    )
}

fn delivered_stop(command: u64, scan: u64) -> ScanEvent {
    let BleEvent::ScanStopped { scan_id, result } = stopped(command, scan) else {
        unreachable!()
    };
    ScanEvent::Stopped { scan_id, result }
}

fn advertisement(scan: u64, marker: u8) -> AdvertisementObservation {
    AdvertisementObservation {
        scan_session_id: scan.into(),
        peripheral_id: 17.into(),
        local_name: None,
        advertised_services: vec![],
        manufacturer_data: vec![ManufacturerData {
            company_id: 0x004c,
            payload: vec![marker, 0, 255],
        }],
        service_data: vec![],
        rssi: Some(-127),
        connectable: Some(false),
    }
}

fn observed_ad(advertisement: AdvertisementObservation) -> BleEvent {
    BleEvent::AdvertisementObserved { advertisement }
}

struct Source {
    backend: ScenarioBackendHandle,
}

impl Source {
    fn new(operations: impl IntoIterator<Item = EventScenario>) -> (Self, ScenarioBackend) {
        let (backend, handle) =
            ScenarioBackend::scripted([initialization()].into_iter().chain(operations));
        (Self { backend: handle }, backend)
    }

    async fn observed(&mut self, _expected: BleEvent) {
        tokio::task::yield_now().await;
        thread::sleep(Duration::from_millis(5));
    }

    async fn emit_and_observe(&mut self, event: BleEvent) {
        assert_eq!(self.backend.emit(event), EventIngressStatus::Delivered);
        tokio::task::yield_now().await;
        thread::sleep(Duration::from_millis(5));
    }

    fn assert_retired(&self) {
        assert_eq!(self.backend.dispose_count(), 1);
        assert!(self.backend.contract_violations().is_empty());
    }
}

struct Fixture {
    central: Option<Arc<Central>>,
    source: Source,
}

impl Fixture {
    fn new(operations: impl IntoIterator<Item = EventScenario>) -> Self {
        let (source, backend) = Source::new(operations);
        Self {
            central: Some(Central::from_backend(Arc::new(backend))),
            source,
        }
    }

    fn central(&self) -> &Arc<Central> {
        self.central.as_ref().expect("central not dropped")
    }

    fn begin_scan(&self) -> Arc<CentralScan> {
        Arc::clone(self.central())
            .begin_scan(scan_options())
            .expect("scan submission accepted")
    }

    async fn shutdown(&self) {
        self.central().shutdown().await.unwrap();
        self.source.assert_retired();
    }
}

async fn assert_started(scan: &CentralScan) {
    assert!(matches!(scan.wait_until_started(WAIT_MS_U64).await, Ok(())));
}

fn assert_empty(scan: &CentralScan) {
    let snapshot: ForeignScanDeliverySnapshot = scan.observation_snapshot();
    let counts: (u64, u64, u64) = (
        snapshot.queued_advertisements,
        snapshot.queued_bytes,
        snapshot.queued_stop_bytes,
    );
    assert_eq!(counts, (0, 0, 0));
    assert!(!snapshot.pull_pending);
}

fn assert_delivery(result: Result<ScanEvent, ScanSessionError>, expected: ScanDeliveryError) {
    match result {
        Err(ScanSessionError::Delivery { error }) => assert_eq!(error, expected),
        other => panic!("expected delivery failure {expected:?}, got {other:?}"),
    }
}

async fn poll_pending<F: Future>(future: std::pin::Pin<&mut F>) {
    let mut future = future;
    poll_fn(|cx| {
        assert!(future.as_mut().poll(cx).is_pending());
        Poll::Ready(())
    })
    .await;
}

async fn await_pull_pending(scan: &CentralScan) {
    while !scan.observation_snapshot().pull_pending {
        tokio::task::yield_now().await;
    }
}

#[test]
fn callback_before_return_preserves_payload_budgets_and_original_typed_stop() {
    run(|| async {
        let mut ad = advertisement(1, 128);
        let uuid = BluetoothUuid::canonicalize("180d").unwrap();
        ad.local_name = Some("é🦀\0peer".to_owned());
        ad.advertised_services = vec![uuid.clone(), uuid.clone()];
        ad.service_data = vec![ServiceData {
            service_uuid: uuid.clone(),
            payload: vec![0, 255, 128],
        }];
        let bytes = "é🦀\0peer".len()
            + 2 * (size_of::<BluetoothUuid>() + uuid.value.len())
            + size_of::<ManufacturerData>()
            + 3
            + size_of::<ServiceData>()
            + uuid.value.len()
            + 3;
        let mut fixture = Fixture::new([
            start(
                2,
                1,
                vec![observed_ad(ad.clone()), started(2, 1), completed(2)],
            ),
            successful_stop(3, 1),
        ]);
        fixture.central().start().await.unwrap();
        let scan = fixture.begin_scan();
        assert_started(&scan).await;
        let stop: Arc<bleng::StopScanOperation> = scan.begin_stop_inner().unwrap();
        fixture.source.observed(completed(2)).await;
        let snapshot = scan.observation_snapshot();
        assert_eq!(snapshot.queued_advertisements, 1_u64);
        assert_eq!(snapshot.queued_bytes, bytes as u64);
        assert_eq!(snapshot.queued_stop_bytes, 0_u64);
        assert!(!snapshot.pull_pending);
        assert_eq!(stop.command_id(), CommandId::from(3));
        assert!(matches!(stop.wait(WAIT_MS_U64).await, Ok(())));
        fixture.source.observed(completed(3)).await;
        assert!(matches!(
            stop.wait(WAIT_MS_U64).await,
            Err(BlengError::OperationResultConsumed)
        ));
        assert!(matches!(
            stop.cancel().await,
            Ok(CancelOutcome::AlreadyTerminal)
        ));
        let event: ScanEvent = scan.next_event(WAIT_MS_U64).await.unwrap();
        assert_eq!(event, ScanEvent::Advertisement { advertisement: ad });
        assert_eq!(
            scan.next_event(WAIT_MS_U64).await.unwrap(),
            delivered_stop(3, 1)
        );
        assert_empty(&scan);
        fixture.shutdown().await;
    });
}

#[test]
fn timerless_pull_timeout_releases_its_reader_and_later_receipted_advertisement_succeeds() {
    run(|| async {
        let mut fixture = Fixture::new([start(2, 1, vec![started(2, 1), completed(2)])]);
        fixture.central().start().await.unwrap();
        let scan = fixture.begin_scan();
        assert_started(&scan).await;
        fixture.source.observed(completed(2)).await;
        for timeout in [0, INVALID_LONG_TIMEOUT_MS_U64] {
            assert!(matches!(
                scan.next_event(timeout).await,
                Err(ScanSessionError::Observation {
                    error: BlengError::InvalidTimeout
                })
            ));
            assert_empty(&scan);
        }
        assert!(matches!(
            scan.next_event(1).await,
            Err(ScanSessionError::Observation {
                error: BlengError::Timeout
            })
        ));
        assert_empty(&scan);
        assert_eq!(fixture.source.backend.commands().len(), 2);

        let first = advertisement(1, 7);
        fixture
            .source
            .emit_and_observe(observed_ad(first.clone()))
            .await;
        assert_eq!(
            scan.next_event(WAIT_MS_U64).await.unwrap(),
            ScanEvent::Advertisement {
                advertisement: first
            }
        );
        assert_empty(&scan);

        let mut pending = Box::pin(scan.next_event(PENDING_PULL_MS_U64));
        poll_pending(pending.as_mut()).await;
        await_pull_pending(&scan).await;
        assert_delivery(
            scan.next_event(WAIT_MS_U64).await,
            ScanDeliveryError::PullBusy,
        );
        assert!(scan.observation_snapshot().pull_pending);
        let second = advertisement(1, 8);
        fixture
            .source
            .emit_and_observe(observed_ad(second.clone()))
            .await;
        assert_eq!(
            pending.await.unwrap(),
            ScanEvent::Advertisement {
                advertisement: second
            }
        );
        assert_empty(&scan);
        fixture.shutdown().await;
    });
}

#[test]
fn invalid_and_duplicate_start_waits_do_not_detach_or_corrupt_delivery() {
    run(|| async {
        let ad = advertisement(1, 42);
        let mut fixture = Fixture::new([
            start(
                2,
                1,
                vec![started(2, 1), observed_ad(ad.clone()), completed(2)],
            ),
            successful_stop(3, 1),
        ]);
        fixture.central().start().await.unwrap();
        let scan = fixture.begin_scan();
        fixture.source.observed(completed(2)).await;
        for timeout in [0, INVALID_LONG_TIMEOUT_MS_U64] {
            assert!(matches!(
                scan.wait_until_started(timeout).await,
                Err(ScanSessionError::Operation {
                    error: BlengError::InvalidTimeout
                })
            ));
            assert_eq!(scan.observation_snapshot().queued_advertisements, 1);
        }
        assert_started(&scan).await;
        assert!(matches!(
            scan.wait_until_started(WAIT_MS_U64).await,
            Err(ScanSessionError::Operation {
                error: BlengError::OperationResultConsumed
            })
        ));
        assert!(matches!(
            scan.cancel_start_inner().await,
            Ok(CancelOutcome::AlreadyTerminal)
        ));
        let second = Arc::clone(fixture.central()).begin_scan(scan_options());
        assert_ffi_failure(second, bleng_core::FailureDomain::Delivery, "delivery.busy");
        assert_eq!(fixture.source.backend.commands().len(), 2);
        assert_eq!(
            scan.next_event(WAIT_MS_U64).await.unwrap(),
            ScanEvent::Advertisement { advertisement: ad }
        );
        let stop: Arc<bleng::StopScanOperation> = scan.begin_stop_inner().unwrap();
        stop.wait(WAIT_MS_U64).await.unwrap();
        fixture.source.observed(completed(3)).await;
        assert_eq!(
            scan.next_event(WAIT_MS_U64).await.unwrap(),
            delivered_stop(3, 1)
        );
        fixture.shutdown().await;
    });
}

#[test]
fn start_timeout_keeps_delivery_and_original_cancel_then_observed_started_enables_stop() {
    run(|| async {
        let mut fixture = Fixture::new([
            start(2, 1, vec![adapter_ready()]),
            stop(3, 1, vec![adapter_ready()]),
        ]);
        fixture.central().start().await.unwrap();
        let scan = fixture.begin_scan();
        fixture.source.observed(adapter_ready()).await;
        assert!(matches!(
            scan.begin_stop_inner(),
            Err(failure) if failure.code == "scan.start_not_observed"
        ));
        assert!(matches!(
            scan.wait_until_started(1).await,
            Err(ScanSessionError::Operation {
                error: BlengError::Timeout
            })
        ));
        assert!(matches!(
            scan.begin_stop_inner(),
            Err(failure) if failure.code == "scan.start_not_observed"
        ));
        // A timed-out wait hands its claim back: the start is still unanswered, not consumed.
        assert!(matches!(
            scan.wait_until_started(1).await,
            Err(ScanSessionError::Operation {
                error: BlengError::Timeout
            })
        ));
        assert!(matches!(
            scan.cancel_start_inner().await,
            Ok(CancelOutcome::NotCancellable)
        ));
        let second = Arc::clone(fixture.central()).begin_scan(scan_options());
        assert_ffi_failure(second, bleng_core::FailureDomain::Delivery, "delivery.busy");
        assert_eq!(fixture.source.backend.commands().len(), 2);
        fixture.source.emit_and_observe(started(2, 1)).await;
        fixture.source.emit_and_observe(completed(2)).await;
        let ad = advertisement(1, 99);
        fixture
            .source
            .emit_and_observe(observed_ad(ad.clone()))
            .await;
        assert_eq!(
            scan.next_event(WAIT_MS_U64).await.unwrap(),
            ScanEvent::Advertisement { advertisement: ad }
        );

        let stop: Arc<bleng::StopScanOperation> = scan.begin_stop_inner().unwrap();
        assert_eq!(stop.command_id(), CommandId::from(3));
        fixture.source.observed(adapter_ready()).await;
        assert!(matches!(
            stop.wait(0).await,
            Err(BlengError::InvalidTimeout)
        ));
        assert!(matches!(
            stop.cancel().await,
            Ok(CancelOutcome::NotCancellable)
        ));
        fixture.source.emit_and_observe(stopped(3, 1)).await;
        fixture.source.emit_and_observe(completed(3)).await;
        assert!(matches!(stop.wait(WAIT_MS_U64).await, Ok(())));
        assert!(matches!(
            stop.wait(WAIT_MS_U64).await,
            Err(BlengError::OperationResultConsumed)
        ));
        assert_eq!(
            scan.next_event(WAIT_MS_U64).await.unwrap(),
            delivered_stop(3, 1)
        );
        fixture.shutdown().await;
    });
}

#[test]
fn actual_start_failure_wakes_pending_pull_preserves_operation_error_and_releases_slot() {
    run(|| async {
        let failure = BleEventError {
            category: BleErrorCategory::Backend,
            message: "original native scan failure é\0".to_owned(),
            platform_details: None,
        };
        let failed = BleEvent::CommandCompleted {
            command_id: 2.into(),
            error: Some(failure.clone()),
        };
        let mut fixture = Fixture::new([
            start(2, 1, vec![adapter_ready()]),
            start(3, 2, vec![started(3, 2), completed(3)]),
            successful_stop(4, 2),
        ]);
        fixture.central().start().await.unwrap();
        let scan = fixture.begin_scan();
        fixture.source.observed(adapter_ready()).await;
        let mut pending = Box::pin(scan.next_event(PENDING_PULL_MS_U64));
        poll_pending(pending.as_mut()).await;
        await_pull_pending(&scan).await;
        fixture.source.emit_and_observe(failed).await;
        match scan.wait_until_started(WAIT_MS_U64).await {
            Err(ScanSessionError::Operation {
                error: BlengError::Operation { error },
            }) => {
                assert_eq!(error, failure);
            }
            other => panic!("original start error was rewritten: {other:?}"),
        }
        assert_delivery(pending.await, ScanDeliveryError::StartFailed);
        assert_empty(&scan);
        assert!(matches!(
            scan.wait_until_started(WAIT_MS_U64).await,
            Err(ScanSessionError::Operation {
                error: BlengError::OperationResultConsumed
            })
        ));
        assert_delivery(
            scan.next_event(WAIT_MS_U64).await,
            ScanDeliveryError::StartFailed,
        );
        assert_eq!(fixture.source.backend.commands().len(), 2);

        let next = fixture.begin_scan();
        assert_started(&next).await;
        fixture.source.observed(completed(3)).await;
        let ad = advertisement(2, 11);
        fixture
            .source
            .emit_and_observe(observed_ad(ad.clone()))
            .await;
        assert_eq!(
            next.next_event(WAIT_MS_U64).await.unwrap(),
            ScanEvent::Advertisement { advertisement: ad }
        );
        next.begin_stop_inner()
            .unwrap()
            .wait(WAIT_MS_U64)
            .await
            .unwrap();
        fixture.source.observed(completed(4)).await;
        assert_eq!(
            next.next_event(WAIT_MS_U64).await.unwrap(),
            delivered_stop(4, 2)
        );
        assert_delivery(
            scan.next_event(WAIT_MS_U64).await,
            ScanDeliveryError::StartFailed,
        );
        fixture.shutdown().await;
    });
}

enum StartWaitDisposition {
    Unclaimed,
    TimedOut,
    Dropped,
}

async fn late_start_failure_without_result_consumer(disposition: StartWaitDisposition) {
    let failure = BleEventError {
        category: BleErrorCategory::Backend,
        message: "late native failure without Started/Stopped".to_owned(),
        platform_details: None,
    };
    let mut fixture = Fixture::new([
        start(2, 1, vec![adapter_ready()]),
        start(3, 2, vec![started(3, 2), completed(3)]),
        successful_stop(4, 2),
    ]);
    fixture.central().start().await.unwrap();
    let scan = fixture.begin_scan();
    fixture.source.observed(adapter_ready()).await;
    match disposition {
        StartWaitDisposition::Unclaimed => {}
        StartWaitDisposition::TimedOut => assert!(matches!(
            scan.wait_until_started(1).await,
            Err(ScanSessionError::Operation {
                error: BlengError::Timeout,
            })
        )),
        StartWaitDisposition::Dropped => {
            let mut wait = Box::pin(scan.wait_until_started(PENDING_PULL_MS_U64));
            poll_pending(wait.as_mut()).await;
            drop(wait);
        }
    }
    let mut pull = Box::pin(scan.next_event(WAIT_MS_U64));
    poll_pending(pull.as_mut()).await;
    await_pull_pending(&scan).await;
    fixture
        .source
        .emit_and_observe(BleEvent::CommandCompleted {
            command_id: 2.into(),
            error: Some(failure.clone()),
        })
        .await;
    assert_delivery(pull.await, ScanDeliveryError::StartFailed);
    assert_empty(&scan);
    // Whatever happened to an earlier wait (none, timed out, dropped), it never consumed the
    // result: the late start failure is still the answer. A dropped wait returns its claim once
    // its private task is torn down, so allow that to land.
    let settled = loop {
        match scan.wait_until_started(WAIT_MS_U64).await {
            Err(ScanSessionError::Operation {
                error: BlengError::OperationResultConsumed,
            }) if matches!(disposition, StartWaitDisposition::Dropped) => {
                tokio::task::yield_now().await;
            }
            other => break other,
        }
    };
    match settled {
        Err(ScanSessionError::Operation {
            error: BlengError::Operation { error },
        }) => assert_eq!(error, failure),
        other => panic!("observation consumed or rewrote the original result: {other:?}"),
    }
    assert_eq!(fixture.source.backend.commands().len(), 2);
    assert_eq!(fixture.source.backend.dispose_count(), 0);
    let next = fixture.begin_scan();
    assert_started(&next).await;
    fixture.source.observed(completed(3)).await;
    next.begin_stop_inner()
        .unwrap()
        .wait(WAIT_MS_U64)
        .await
        .unwrap();
    fixture.source.observed(completed(4)).await;
    assert_delivery(
        scan.next_event(WAIT_MS_U64).await,
        ScanDeliveryError::StartFailed,
    );
    fixture.shutdown().await;
}

#[test]
fn late_start_failure_without_wait_releases_delivery() {
    run(|| late_start_failure_without_result_consumer(StartWaitDisposition::Unclaimed));
}

#[test]
fn late_start_failure_after_wait_timeout_releases_delivery() {
    run(|| late_start_failure_without_result_consumer(StartWaitDisposition::TimedOut));
}

#[test]
fn late_start_failure_after_wait_drop_releases_delivery() {
    run(|| late_start_failure_without_result_consumer(StartWaitDisposition::Dropped));
}

#[test]
fn failed_start_releases_admission_without_any_wait_pull_or_snapshot() {
    run(|| async {
        let failure = BleEventError {
            category: BleErrorCategory::Backend,
            message: "failure with no observation consumer".to_owned(),
            platform_details: None,
        };
        let terminal = BleEvent::CommandCompleted {
            command_id: 2.into(),
            error: Some(failure.clone()),
        };
        let mut fixture = Fixture::new([
            start(2, 1, vec![terminal.clone()]),
            start(3, 2, vec![started(3, 2), completed(3)]),
            successful_stop(4, 2),
        ]);
        fixture.central().start().await.unwrap();
        let failed = fixture.begin_scan();
        fixture.source.observed(terminal).await;
        fixture.source.emit_and_observe(adapter_ready()).await;
        let next = fixture.begin_scan();
        assert_started(&next).await;
        fixture.source.observed(completed(3)).await;
        match failed.wait_until_started(WAIT_MS_U64).await {
            Err(ScanSessionError::Operation {
                error: BlengError::Operation { error },
            }) => assert_eq!(error, failure),
            other => panic!("original unclaimed error was lost: {other:?}"),
        }
        assert_delivery(
            failed.next_event(WAIT_MS_U64).await,
            ScanDeliveryError::StartFailed,
        );
        next.begin_stop_inner()
            .unwrap()
            .wait(WAIT_MS_U64)
            .await
            .unwrap();
        fixture.source.observed(completed(4)).await;
        fixture.shutdown().await;
    });
}

#[test]
fn admission_rejection_without_public_event_or_start_wait_releases_delivery() {
    run(|| async {
        let mut fixture = Fixture::new([
            start(2, 1, vec![started(2, 1), completed(2)]),
            successful_stop(4, 1),
            start(5, 2, vec![started(5, 2), completed(5)]),
            successful_stop(6, 2),
        ]);
        fixture.central().start().await.unwrap();
        let old = fixture.begin_scan();
        assert_started(&old).await;
        fixture.source.observed(completed(2)).await;
        old.detach();
        let rejected = fixture.begin_scan();
        let stop = old.begin_stop_inner().unwrap();
        assert_eq!(stop.command_id(), 4.into());
        stop.wait(WAIT_MS_U64).await.unwrap();
        fixture.source.observed(completed(4)).await;
        assert_eq!(fixture.source.backend.commands().len(), 3);
        assert_delivery(
            rejected.next_event(WAIT_MS_U64).await,
            ScanDeliveryError::StartFailed,
        );
        assert_empty(&rejected);
        assert!(matches!(
            rejected.wait_until_started(WAIT_MS_U64).await,
            Err(ScanSessionError::Operation {
                error: BlengError::Busy {
                    reason: BlengBusyReason::Scan
                },
            })
        ));
        let next = fixture.begin_scan();
        assert_started(&next).await;
        fixture.source.observed(completed(5)).await;
        next.begin_stop_inner()
            .unwrap()
            .wait(WAIT_MS_U64)
            .await
            .unwrap();
        fixture.source.observed(completed(6)).await;
        fixture.shutdown().await;
    });
}

#[test]
fn dispatch_rejection_without_public_event_or_start_wait_releases_delivery() {
    run(|| async {
        let failure = CommandDispatchError::InvalidState {
            detail: "synchronous scan rejection without callback".to_owned(),
        };
        let mut fixture = Fixture::new([
            EventScenario::reject(
                RecordedCommand::StartScan(StartScanCommand {
                    command_id: 2.into(),
                    scan_session_id: 1.into(),
                    options: ScanOptions::default(),
                }),
                failure.clone(),
            ),
            start(3, 2, vec![started(3, 2), completed(3)]),
            successful_stop(4, 2),
        ]);
        fixture.central().start().await.unwrap();
        let rejected = fixture.begin_scan();
        assert_delivery(
            rejected.next_event(WAIT_MS_U64).await,
            ScanDeliveryError::StartFailed,
        );
        assert_empty(&rejected);
        match rejected.wait_until_started(WAIT_MS_U64).await {
            Err(ScanSessionError::Operation {
                error: BlengError::DispatchRejected { error },
            }) => assert_eq!(error, failure),
            other => panic!("original dispatch error was consumed or rewritten: {other:?}"),
        }
        assert_eq!(fixture.source.backend.commands().len(), 2);
        assert_eq!(fixture.source.backend.dispose_count(), 0);
        let next = fixture.begin_scan();
        assert_started(&next).await;
        fixture.source.observed(completed(3)).await;
        next.begin_stop_inner()
            .unwrap()
            .wait(WAIT_MS_U64)
            .await
            .unwrap();
        fixture.source.observed(completed(4)).await;
        fixture.shutdown().await;
    });
}

#[test]
fn successful_start_and_failed_stop_terminals_do_not_end_delivery() {
    run(|| async {
        let failure = BleEventError {
            category: BleErrorCategory::Backend,
            message: "stop failed without ScanStopped".to_owned(),
            platform_details: None,
        };
        let failed_stop = BleEvent::CommandCompleted {
            command_id: 3.into(),
            error: Some(failure.clone()),
        };
        let mut fixture = Fixture::new([
            start(2, 1, vec![started(2, 1), completed(2)]),
            stop(3, 1, vec![failed_stop.clone()]),
            successful_stop(4, 1),
        ]);
        fixture.central().start().await.unwrap();
        let scan = fixture.begin_scan();
        fixture.source.observed(completed(2)).await;
        assert!(matches!(
            scan.next_event(1).await,
            Err(ScanSessionError::Observation {
                error: BlengError::Timeout
            })
        ));
        let stop = scan.begin_stop_inner().unwrap();
        fixture.source.observed(failed_stop).await;
        match stop.wait(WAIT_MS_U64).await {
            Err(BlengError::Operation { error }) => assert_eq!(error, failure),
            other => panic!("stop result was rewritten: {other:?}"),
        }
        let ad = advertisement(1, 73);
        fixture
            .source
            .emit_and_observe(observed_ad(ad.clone()))
            .await;
        assert_eq!(
            scan.next_event(WAIT_MS_U64).await.unwrap(),
            ScanEvent::Advertisement { advertisement: ad }
        );
        assert_started(&scan).await;
        let second = Arc::clone(fixture.central()).begin_scan(scan_options());
        assert_ffi_failure(second, bleng_core::FailureDomain::Delivery, "delivery.busy");
        scan.begin_stop_inner()
            .unwrap()
            .wait(WAIT_MS_U64)
            .await
            .unwrap();
        fixture.source.observed(completed(4)).await;
        assert_eq!(
            scan.next_event(WAIT_MS_U64).await.unwrap(),
            delivered_stop(4, 1)
        );
        fixture.shutdown().await;
    });
}

#[test]
fn detach_and_last_scan_drop_release_only_observation_not_native_scan_admission() {
    run(|| async {
        for direct_drop in [false, true] {
            let mut fixture = Fixture::new([
                start(2, 1, vec![started(2, 1), completed(2)]),
                successful_stop(4, 1),
            ]);
            fixture.central().start().await.unwrap();
            let scan = fixture.begin_scan();
            assert_started(&scan).await;
            fixture.source.observed(completed(2)).await;
            if direct_drop {
                let weak_scan = Arc::downgrade(&scan);
                drop(scan);
                assert!(weak_scan.upgrade().is_none());
            } else {
                let mut pending = Box::pin(scan.next_event(PENDING_PULL_MS_U64));
                poll_pending(pending.as_mut()).await;
                await_pull_pending(&scan).await;
                scan.detach();
                scan.detach();
                assert_delivery(pending.await, ScanDeliveryError::Detached);
                assert_empty(&scan);
                assert!(matches!(
                    scan.cancel_start_inner().await,
                    Ok(CancelOutcome::AlreadyTerminal)
                ));
                drop(scan);
            }
            assert_eq!(
                fixture.source.backend.commands().len(),
                2,
                "detach/drop must not submit a BLE stop"
            );
            let rejected = fixture.begin_scan();
            assert!(matches!(
                rejected.wait_until_started(WAIT_MS_U64).await,
                Err(ScanSessionError::Operation {
                    error: BlengError::Busy {
                        reason: BlengBusyReason::Scan
                    }
                })
            ));
            assert_delivery(
                rejected.next_event(WAIT_MS_U64).await,
                ScanDeliveryError::StartFailed,
            );
            assert_eq!(
                fixture.source.backend.commands().len(),
                2,
                "releasing a delivery slot must not bypass actual BLeng scan admission"
            );
            let stop: Arc<bleng::StopScanOperation> = fixture
                .central()
                .submit(|bleng| bleng.begin_stop_scan(1.into()))
                .unwrap();
            assert_eq!(stop.command_id(), CommandId::from(4));
            stop.wait(WAIT_MS_U64).await.unwrap();
            fixture.source.observed(completed(4)).await;
            fixture.shutdown().await;
        }
    });
}

#[test]
fn shutdown_and_central_drop_retire_old_and_current_deliveries_without_scan_keepalive() {
    run(|| async {
        for direct_drop in [false, true] {
            for pending_pull in [false, true] {
                let mut fixture = Fixture::new([
                    start(
                        2,
                        1,
                        vec![
                            started(2, 1),
                            observed_ad(advertisement(1, 7)),
                            completed(2),
                        ],
                    ),
                    successful_stop(3, 1),
                    start(
                        4,
                        2,
                        vec![
                            started(4, 2),
                            observed_ad(advertisement(2, 8)),
                            completed(4),
                        ],
                    ),
                ]);
                fixture.central().start().await.unwrap();
                let old = fixture.begin_scan();
                assert_started(&old).await;
                fixture.source.observed(completed(2)).await;
                old.begin_stop_inner()
                    .unwrap()
                    .wait(WAIT_MS_U64)
                    .await
                    .unwrap();
                fixture.source.observed(completed(3)).await;
                let current = fixture.begin_scan();
                assert_started(&current).await;
                fixture.source.observed(completed(4)).await;
                assert_eq!(old.observation_snapshot().queued_advertisements, 1);
                assert_eq!(current.observation_snapshot().queued_advertisements, 1);
                let mut pending = if pending_pull {
                    assert!(matches!(
                        current.next_event(WAIT_MS_U64).await,
                        Ok(ScanEvent::Advertisement { .. })
                    ));
                    Some(Box::pin(current.next_event(PENDING_PULL_MS_U64)))
                } else {
                    None
                };
                if let Some(pull) = pending.as_mut() {
                    poll_pending(pull.as_mut()).await;
                    await_pull_pending(&current).await;
                }
                if direct_drop {
                    let central = fixture.central.take().unwrap();
                    let weak_central = Arc::downgrade(&central);
                    drop(central);
                    assert!(
                        weak_central.upgrade().is_none(),
                        "CentralScan must hold only a weak Central reference"
                    );
                } else {
                    fixture.shutdown().await;
                }
                if let Some(pull) = pending {
                    assert_delivery(pull.await, ScanDeliveryError::OwnerRetired);
                }
                for scan in [&old, &current] {
                    assert_delivery(
                        scan.next_event(WAIT_MS_U64).await,
                        ScanDeliveryError::OwnerRetired,
                    );
                    assert_delivery(
                        scan.next_event(WAIT_MS_U64).await,
                        ScanDeliveryError::OwnerRetired,
                    );
                    assert_empty(scan);
                    if direct_drop {
                        assert!(matches!(
                            scan.begin_stop_inner(),
                            Err(failure) if failure.code == "delivery.owner_retired"
                        ));
                    } else {
                        assert!(matches!(
                            scan.begin_stop_inner(),
                            Err(failure) if failure.code == "central.unavailable"
                        ));
                    }
                }
                if direct_drop {
                    while fixture.source.backend.dispose_count() == 0 {
                        tokio::task::yield_now().await;
                        thread::sleep(Duration::from_millis(2));
                    }
                    fixture.source.assert_retired();
                }
                assert_eq!(
                    fixture.source.backend.commands().len(),
                    4,
                    "retirement must not synthesize an extra stop operation"
                );
            }
        }
    });
}

#[path = "ffi_scan/view.rs"]
mod scan_view;

#[path = "ffi_scan/connection_view.rs"]
mod connection_view;

#[path = "ffi_scan/connection_end.rs"]
mod connection_end;

#[path = "ffi_scan/gatt_view.rs"]
mod gatt_view;

#[path = "ffi_scan/notification_view.rs"]
mod notification_view;
