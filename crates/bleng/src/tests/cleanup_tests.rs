use super::{AssemblyAdmissionError, BackendCleanup, CleanupError, CleanupStartResult};
use bleng_core::{
    BackendCapabilities, BackendError, BackendEventIngressHandle, BackendGate, BleBackend,
    BleEvent, BleEventSink, CancelOperationRequest, CancelOutcome, CommandDispatchError,
    EventSinkError,
};
use bleng_testkit::ScenarioBackend;

use std::{
    sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
        mpsc::{self, Receiver, SyncSender},
    },
    time::Duration,
};

impl BackendCleanup {
    pub(crate) fn commit_for_test(
        self: &Arc<Self>,
        gate: Arc<BackendGate>,
    ) -> Result<(), AssemblyAdmissionError> {
        self.with_admission(|| true, |admission| admission.commit(gate, || true))
    }
}

struct Sink;

impl BleEventSink for Sink {
    fn on_event(&self, _: BleEvent) -> Result<(), EventSinkError> {
        Ok(())
    }
}

struct BlockingDisposeBackend {
    inner: ScenarioBackend,
    entered_tx: SyncSender<()>,
    release_rx: std::sync::Mutex<Receiver<()>>,
    attempts: Arc<AtomicUsize>,
    error: Option<BackendError>,
    callbacks: u64,
}

impl BleBackend for BlockingDisposeBackend {
    fn capabilities(&self) -> Result<BackendCapabilities, BackendError> {
        self.inner.capabilities()
    }

    fn bind_event_ingress(
        &self,
        ingress: Arc<BackendEventIngressHandle>,
    ) -> Result<(), BackendError> {
        self.inner.bind_event_ingress(ingress)
    }

    fn dispatch(&self, command: bleng_core::BleCommand) -> Result<(), CommandDispatchError> {
        self.inner.dispatch(command)
    }

    fn cancel_operation(
        &self,
        request: CancelOperationRequest,
    ) -> Result<CancelOutcome, CommandDispatchError> {
        self.inner.cancel_operation(request)
    }

    fn dispose(&self) -> Result<(), BackendError> {
        self.attempts.fetch_add(1, Ordering::SeqCst);
        self.entered_tx
            .send(())
            .expect("dispose entry receiver dropped");
        self.release_rx
            .lock()
            .unwrap()
            .recv_timeout(Duration::from_secs(3))
            .expect("test did not release blocked dispose");
        self.inner.dispose()?;
        self.error.clone().map_or(Ok(()), Err)
    }

    fn active_resource_counts(&self) -> Vec<(String, u64)> {
        vec![("callbacks".into(), self.callbacks), ("timers".into(), 0)]
    }
}

struct ReleaseOnDrop(Option<SyncSender<()>>);

impl ReleaseOnDrop {
    fn release(&mut self) {
        if let Some(release_tx) = self.0.take() {
            let _ = release_tx.try_send(());
        }
    }
}

impl Drop for ReleaseOnDrop {
    fn drop(&mut self) {
        self.release();
    }
}

#[derive(Default, Clone)]
struct CleanupTrace(Arc<std::sync::Mutex<String>>);

impl tracing::Subscriber for CleanupTrace {
    fn enabled(&self, metadata: &tracing::Metadata) -> bool {
        metadata.target() == "bleng::cleanup"
    }

    fn event(&self, event: &tracing::Event) {
        use std::fmt::Write;
        let mut output = self.0.lock().unwrap();
        event.record(
            &mut |field: &tracing::field::Field, value: &dyn std::fmt::Debug| {
                writeln!(output, "{field}={value:?}").unwrap();
            },
        );
    }

    fn new_span(&self, _: &tracing::span::Attributes) -> tracing::span::Id {
        tracing::span::Id::from_u64(1)
    }
    fn record(&self, _: &tracing::span::Id, _: &tracing::span::Record) {}
    fn record_follows_from(&self, _: &tracing::span::Id, _: &tracing::span::Id) {}
    fn enter(&self, _: &tracing::span::Id) {}
    fn exit(&self, _: &tracing::span::Id) {}
}

#[test]
fn open_reports_disposal_failure_after_initialization_timeout() {
    use bleng_testkit::{EventScenario, RecordedCommand};

    let scenario =
        EventScenario::accept(RecordedCommand::Initialize(bleng_core::InitializeCommand {
            command_id: 1.into(),
        }));
    assert_rollback_failure(scenario, 50, "bleng.timeout", "timed out");
}

#[test]
fn rollback_trace_omits_both_backend_error_details() {
    use bleng_testkit::{EventScenario, RecordedCommand};

    let scenario = EventScenario::reject(
        RecordedCommand::Initialize(bleng_core::InitializeCommand {
            command_id: 1.into(),
        }),
        CommandDispatchError::InvalidState {
            detail: "private startup detail".into(),
        },
    );
    assert_rollback_failure(
        scenario,
        2000,
        "bleng.dispatch_rejected.invalid_state",
        "private startup detail",
    );
}

fn assert_rollback_failure(
    scenario: bleng_testkit::EventScenario,
    timeout_ms: u64,
    code: &str,
    primary: &str,
) {
    let (inner, _) = ScenarioBackend::scripted([scenario]);
    let (entered_tx, _entered_rx) = mpsc::sync_channel(1);
    let (release_tx, release_rx) = mpsc::sync_channel(1);
    release_tx.send(()).unwrap();
    let attempts = Arc::new(AtomicUsize::new(0));
    let platform = Box::new(bleng_core::PlatformErrorDetails {
        platform: bleng_core::Platform::Test,
        code: Some("E_ROLLBACK".into()),
        name: None,
        message: Some("private platform detail".into()),
        status: Some(17),
        att_code: None,
    });
    let error = BackendError::BackendCleanup {
        detail: "initialization rollback failed".into(),
        platform_details: Some(platform.clone()),
    };
    let backend = BlockingDisposeBackend {
        inner,
        entered_tx,
        release_rx: std::sync::Mutex::new(release_rx),
        attempts: Arc::clone(&attempts),
        error: Some(error),
        callbacks: 2,
    };
    let trace = CleanupTrace::default();
    let _guard = tracing::subscriber::set_default(trace.clone());
    let result = tokio::runtime::Builder::new_current_thread()
        .enable_time()
        .build()
        .unwrap()
        .block_on(crate::Bleng::open(
            Arc::new(backend),
            Duration::from_millis(timeout_ms),
        ));
    assert_eq!(attempts.load(Ordering::SeqCst), 1);
    let Err(error @ crate::BlengError::Cleanup { .. }) = result else {
        panic!("expected the rollback error");
    };
    let failure = bleng_core::OperationFailure::from(error);
    assert_eq!(failure.code, "bleng.cleanup.backend_cleanup");
    assert_eq!(failure.platform_details, Some(*platform));
    assert!(failure.message.contains(primary), "{}", failure.message);
    assert!(failure.message.contains("initialization rollback failed"));
    assert!(failure.message.contains("callbacks"));
    let log = trace.0.lock().unwrap();
    assert!(!log.contains("callbacks"));
    assert!(!log.contains("private platform detail"));
    assert!(!log.contains("E_ROLLBACK"));
    assert!(!log.contains("private startup detail"));
    assert!(!log.contains("initialization rollback failed"));
    assert!(log.contains(code));
    assert!(log.contains("backend_cleanup"));
}

#[test]
fn open_keeps_init_rejection_when_the_rollback_worker_stops() {
    use bleng_testkit::{EventScenario, RecordedCommand};

    let (inner, _) = ScenarioBackend::scripted([EventScenario::reject(
        RecordedCommand::Initialize(bleng_core::InitializeCommand {
            command_id: 1.into(),
        }),
        CommandDispatchError::InvalidState {
            detail: "initialization refused".into(),
        },
    )]);
    let (entered_tx, _entered_rx) = mpsc::sync_channel(1);
    let (release_tx, release_rx) = mpsc::sync_channel(1);
    // Disconnect the release barrier so the disposal worker unwinds inside dispose().
    drop(release_tx);
    let backend = BlockingDisposeBackend {
        inner,
        entered_tx,
        release_rx: std::sync::Mutex::new(release_rx),
        attempts: Arc::new(AtomicUsize::new(0)),
        error: None,
        callbacks: 0,
    };
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_time()
        .build()
        .unwrap();
    let Err(error) = runtime.block_on(crate::Bleng::open(
        Arc::new(backend),
        Duration::from_secs(5),
    )) else {
        panic!("startup unexpectedly succeeded");
    };
    let failure = bleng_core::OperationFailure::from(error);
    assert_eq!(failure.code, "bleng.worker_stopped");
    assert!(failure.message.contains("initialization refused"));
    assert!(failure.message.contains("worker stopped"));
    assert!(!failure.message.contains("release blocked dispose"));
}

#[test]
fn open_requires_zero_after_successful_dispose_on_init_rejection() {
    use bleng_testkit::{EventScenario, RecordedCommand};

    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_time()
        .build()
        .unwrap();
    for callbacks in [0, 2] {
        let rejection = CommandDispatchError::InvalidState {
            detail: "initialization refused".into(),
        };
        let (inner, handle) = ScenarioBackend::scripted([EventScenario::reject(
            RecordedCommand::Initialize(bleng_core::InitializeCommand {
                command_id: 1.into(),
            }),
            rejection.clone(),
        )]);
        let (entered_tx, _entered_rx) = mpsc::sync_channel(1);
        let (release_tx, release_rx) = mpsc::sync_channel(1);
        release_tx.send(()).unwrap();
        let backend = BlockingDisposeBackend {
            inner,
            entered_tx,
            release_rx: std::sync::Mutex::new(release_rx),
            attempts: Arc::new(AtomicUsize::new(0)),
            error: None,
            callbacks,
        };
        let Err(error) = runtime.block_on(
            crate::ResourceScope::default().open(Arc::new(backend), Duration::from_secs(5)),
        ) else {
            panic!("initialization should have failed");
        };
        assert_eq!(handle.dispose_count(), 1);
        if callbacks == 0 {
            assert!(
                matches!(error, crate::BlengError::DispatchRejected { error } if error == rejection)
            );
        } else {
            let failure = bleng_core::OperationFailure::from(error);
            assert_eq!(failure.code, "bleng.cleanup.backend_cleanup");
            assert!(failure.message.contains("initialization refused"));
            assert!(failure.message.contains("callbacks"));
            assert!(failure.message.contains('2'));
            assert!(!failure.message.contains("timers"));
        }
    }
}

#[test]
fn concurrent_admission_is_rejected_while_primary_admission_is_in_flight() {
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .enable_time()
        .build()
        .unwrap();
    let cleanup = Arc::new(BackendCleanup::new());
    let admission = cleanup.begin_admission(|| true).unwrap();
    assert!(matches!(
        cleanup.begin_admission(|| true),
        Err(AssemblyAdmissionError::SlotOccupied)
    ));

    let (primary_backend, primary_handle) = ScenarioBackend::scripted([]);
    let primary = BackendGate::new(Arc::new(primary_backend), Arc::new(Sink)).unwrap();
    admission.commit(primary, || true).unwrap();
    assert!(matches!(
        cleanup.begin_admission(|| true),
        Err(AssemblyAdmissionError::SlotOccupied)
    ));

    cleanup.start_cleanup();
    runtime.block_on(async {
        for _ in 0..2 {
            assert_eq!(
                tokio::time::timeout(Duration::from_secs(2), cleanup.wait_for_completion()).await,
                Ok(Ok(()))
            );
        }
    });
    assert_eq!(primary_handle.dispose_count(), 1);
}

#[test]
fn empty_close_is_repeatable_after_a_cancelled_waiter() {
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .enable_time()
        .build()
        .unwrap();
    let cleanup = BackendCleanup::new();
    let pending = runtime.block_on(async {
        tokio::time::timeout(std::time::Duration::ZERO, cleanup.wait_for_completion()).await
    });
    assert!(pending.is_err());
    cleanup.start_cleanup();
    cleanup.start_cleanup();
    runtime.block_on(async {
        assert_eq!(cleanup.wait_for_completion().await, Ok(()));
        assert_eq!(cleanup.wait_for_completion().await, Ok(()));
    });
}

#[test]
fn blocking_dispose_does_not_block_start_or_runtime_and_shares_error_after_cancellation() {
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(1)
        .enable_time()
        .build()
        .unwrap();
    let cleanup = Arc::new(BackendCleanup::new());
    let (backend, backend_handle) = ScenarioBackend::scripted([]);
    let (entered_tx, entered_rx) = mpsc::sync_channel(1);
    let (release_tx, release_rx) = mpsc::sync_channel(1);
    let mut release = ReleaseOnDrop(Some(release_tx));
    let attempts = Arc::new(AtomicUsize::new(0));
    let error = BackendError::BackendCleanup {
        detail: "bounded disposal failure".to_owned(),
        platform_details: None,
    };
    let gate = BackendGate::new(
        Arc::new(BlockingDisposeBackend {
            inner: backend,
            entered_tx,
            release_rx: std::sync::Mutex::new(release_rx),
            attempts: Arc::clone(&attempts),
            error: Some(error.clone()),
            callbacks: 0,
        }),
        Arc::new(Sink),
    )
    .unwrap();
    assert!(cleanup.commit_for_test(gate).is_ok());

    let (started_tx, started_rx) = mpsc::sync_channel(1);
    let starter_cleanup = Arc::clone(&cleanup);
    let starter = std::thread::spawn(move || {
        starter_cleanup.start_cleanup();
        let _ = started_tx.send(());
    });
    entered_rx
        .recv_timeout(Duration::from_secs(2))
        .expect("dispose did not enter");
    started_rx
        .recv_timeout(Duration::from_millis(500))
        .expect("start blocked on dispose");
    starter.join().unwrap();

    runtime.block_on(async {
        tokio::time::timeout(Duration::from_millis(500), async {
            tokio::spawn(async { tokio::task::yield_now().await })
                .await
                .unwrap();
        })
        .await
        .expect("async runtime stalled during dispose");
        assert!(
            tokio::time::timeout(Duration::from_millis(30), cleanup.wait_for_completion())
                .await
                .is_err()
        );
    });
    assert_eq!(attempts.load(Ordering::SeqCst), 1);
    assert_eq!(backend_handle.dispose_count(), 0);

    release.release();
    runtime.block_on(async {
        let expected = Err(CleanupError::Backend(error));
        assert_eq!(
            tokio::time::timeout(Duration::from_secs(2), cleanup.wait_for_completion())
                .await
                .expect("first waiter timed out"),
            expected
        );
        assert_eq!(
            tokio::time::timeout(Duration::from_secs(2), cleanup.wait_for_completion())
                .await
                .expect("second waiter timed out"),
            expected
        );
    });
    assert_eq!(attempts.load(Ordering::SeqCst), 1);
    assert_eq!(backend_handle.dispose_count(), 1);
}

#[test]
fn discarded_disposal_worker_preserves_root_and_failure_remains_observable() {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_time()
        .build()
        .unwrap();
    let cleanup = Arc::new(BackendCleanup::new());
    let (backend, handle) = ScenarioBackend::scripted([]);
    let gate = BackendGate::new(Arc::new(backend), Arc::new(Sink)).unwrap();
    let identity = Arc::downgrade(&gate);
    cleanup.commit_for_test(gate).unwrap();
    let CleanupStartResult::Started { gate: Some(gate) } =
        cleanup.shared.state.lock().unwrap().start_cleanup()
    else {
        panic!("primary disposal target missing");
    };

    drop(Arc::clone(&cleanup.shared).into_disposal_worker(gate));
    assert_eq!(handle.dispose_count(), 0);
    assert_eq!(identity.strong_count(), 1);
    cleanup
        .shared
        .record_disposal_result(Err(CleanupError::WorkerStopped));
    runtime.block_on(async {
        for _ in 0..2 {
            assert_eq!(
                tokio::time::timeout(Duration::from_secs(2), cleanup.wait_for_completion())
                    .await
                    .expect("failed disposal slot did not settle"),
                Err(CleanupError::WorkerStopped)
            );
        }
    });

    identity.upgrade().unwrap().dispose().unwrap();
    assert_eq!(handle.dispose_count(), 1);
}

#[test]
fn commit_after_cleanup_started_disposes_immediately_and_propagates_disposal_error() {
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .enable_time()
        .build()
        .unwrap();
    let cleanup = Arc::new(BackendCleanup::new());
    let admission = cleanup.begin_admission(|| true).unwrap();
    cleanup.start_cleanup();

    let (backend, handle) = ScenarioBackend::scripted([]);
    let (entered_tx, entered_rx) = mpsc::sync_channel(1);
    let (release_tx, release_rx) = mpsc::sync_channel(1);
    let mut release = ReleaseOnDrop(Some(release_tx));
    let error = BackendError::BackendCleanup {
        detail: "late assembly cleanup failed".to_owned(),
        platform_details: None,
    };
    let late = BackendGate::new(
        Arc::new(BlockingDisposeBackend {
            inner: backend,
            entered_tx,
            release_rx: std::sync::Mutex::new(release_rx),
            attempts: Arc::new(AtomicUsize::new(0)),
            error: Some(error.clone()),
            callbacks: 0,
        }),
        Arc::new(Sink),
    )
    .unwrap();
    assert_eq!(
        admission.commit(late, || false),
        Err(AssemblyAdmissionError::Closed)
    );
    entered_rx.recv_timeout(Duration::from_secs(2)).unwrap();
    runtime.block_on(async {
        assert!(
            tokio::time::timeout(Duration::from_millis(30), cleanup.wait_for_completion())
                .await
                .is_err()
        );
    });
    release.release();
    runtime.block_on(async {
        for _ in 0..2 {
            assert_eq!(
                tokio::time::timeout(Duration::from_secs(2), cleanup.wait_for_completion())
                    .await
                    .unwrap(),
                Err(CleanupError::Backend(error.clone()))
            );
        }
    });
    assert_eq!(handle.dispose_count(), 1);
}

#[test]
fn commit_racing_close_is_accounted_for() {
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .enable_time()
        .build()
        .unwrap();
    let cleanup = Arc::new(BackendCleanup::new());
    let (backend, handle) = ScenarioBackend::scripted([]);
    let gate = BackendGate::new(Arc::new(backend), Arc::new(Sink)).unwrap();
    let admission = cleanup.begin_admission(|| true).unwrap();
    let (ready_tx, ready_rx) = mpsc::sync_channel(0);
    let commit = std::thread::spawn(move || {
        ready_tx.send(()).unwrap();
        admission.commit(gate, || true)
    });
    ready_rx.recv_timeout(Duration::from_secs(2)).unwrap();
    cleanup.start_cleanup();
    let outcome = commit.join().unwrap();
    assert!(matches!(
        outcome,
        Ok(()) | Err(AssemblyAdmissionError::Closed)
    ));
    runtime.block_on(async {
        assert_eq!(
            tokio::time::timeout(Duration::from_secs(2), cleanup.wait_for_completion())
                .await
                .unwrap(),
            Ok(())
        );
    });
    assert_eq!(handle.dispose_count(), 1);
}

#[test]
fn cancelled_waiter_does_not_cancel_disposal_or_allow_late_admission() {
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .enable_time()
        .build()
        .unwrap();
    let cleanup = Arc::new(BackendCleanup::new());
    let (backend, backend_handle) = ScenarioBackend::scripted([]);
    let gate = BackendGate::new(Arc::new(backend), Arc::new(Sink)).unwrap();
    assert!(cleanup.commit_for_test(gate).is_ok());
    let cancelled = runtime.block_on(async {
        tokio::time::timeout(std::time::Duration::ZERO, cleanup.wait_for_completion()).await
    });
    assert!(cancelled.is_err());
    cleanup.start_cleanup();
    runtime.block_on(async {
        assert_eq!(cleanup.wait_for_completion().await, Ok(()));
        assert_eq!(cleanup.wait_for_completion().await, Ok(()));
    });
    assert_eq!(backend_handle.dispose_count(), 1);
    assert!(matches!(
        cleanup.begin_admission(|| false),
        Err(AssemblyAdmissionError::Closed)
    ));
}
