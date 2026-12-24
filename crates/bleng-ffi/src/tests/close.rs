use std::{
    panic::{AssertUnwindSafe, catch_unwind},
    sync::atomic::{AtomicU64, Ordering},
    sync::{Arc, Mutex, mpsc},
    task::{Context, Waker},
    time::Duration,
};

use bleng_backend_in_memory::FakeBackend;
use bleng_core::BleBackend;

use super::{Central, CentralFfiError, CentralState, InFlightShutdown, InFlightStart};
use crate::BlengFfiError;
use bleng_core::ScanOptions;

fn runtime() -> tokio::runtime::Runtime {
    tokio::runtime::Builder::new_current_thread()
        .enable_time()
        .build()
        .unwrap()
}

fn blank_options() -> ScanOptions {
    ScanOptions::default()
}

#[test]
fn close_view_distinguishes_busy_from_poison_without_caching_either() {
    let central = Central {
        owner_id: 1,
        inner: Mutex::new(CentralState::Starting {
            in_flight: Arc::new(Mutex::new(InFlightStart::default())),
        }),
        close_view: Mutex::new(None),
    };
    let busy = runtime().block_on(central.shutdown_receipt());
    assert!(!busy.owner_closed);
    assert_eq!(busy.failure.unwrap().code, "central.busy");
    assert!(central.close_view.lock().unwrap().is_none());
    assert!(
        catch_unwind(AssertUnwindSafe(|| {
            let _guard = central.inner.lock().unwrap();
            panic!("poison only this test's central");
        }))
        .is_err()
    );
    let unavailable = runtime().block_on(central.shutdown_receipt());
    assert!(!unavailable.owner_closed);
    let failure = unavailable.failure.unwrap();
    assert_eq!(failure.code, "central.unavailable");
    assert_eq!(failure.message, "central is unavailable");
    assert!(central.close_view.lock().unwrap().is_none());
}

#[test]
fn close_view_reports_mutex_contention_without_waiting_for_its_holder() {
    let central = Arc::new(Central {
        owner_id: 2,
        inner: Mutex::new(CentralState::Starting {
            in_flight: Arc::new(Mutex::new(InFlightStart::default())),
        }),
        close_view: Mutex::new(None),
    });
    let guard = central.inner.lock().unwrap();
    let (tx, rx) = mpsc::channel();
    let caller = Arc::clone(&central);
    let worker = std::thread::spawn(move || {
        tx.send(runtime().block_on(caller.shutdown_receipt()))
            .unwrap();
    });
    let result = rx.recv_timeout(Duration::from_secs(1));
    drop(guard);
    worker.join().unwrap();
    let view = result.expect("shutdown_receipt waited for the lifecycle mutex");
    assert!(!view.owner_closed);
    assert_eq!(view.failure.unwrap().code, "central.busy");
    assert!(central.close_view.lock().unwrap().is_none());
}

#[test]
fn submission_rejects_mutex_contention_without_waiting_for_its_holder() {
    let central = Arc::new(Central {
        owner_id: 3,
        inner: Mutex::new(CentralState::Starting {
            in_flight: Arc::new(Mutex::new(InFlightStart::default())),
        }),
        close_view: Mutex::new(None),
    });
    let guard = central.inner.lock().unwrap();
    let (tx, rx) = mpsc::channel();
    let caller = Arc::clone(&central);
    let worker = std::thread::spawn(move || {
        tx.send(caller.begin_scan(blank_options())).unwrap();
    });
    let result = rx.recv_timeout(Duration::from_secs(1));
    drop(guard);
    worker.join().unwrap();
    let BlengFfiError::Operation { failure } = result
        .expect("begin_scan waited for the mutex")
        .err()
        .expect("busy failure");
    assert_eq!(failure.domain, bleng_core::FailureDomain::Lifecycle);
    assert_eq!(failure.code, "central.busy");
}

#[test]
fn lifecycle_start_shutdown_and_resource_count_enforcement() {
    struct LeakyBackend(FakeBackend, AtomicU64);

    impl BleBackend for LeakyBackend {
        fn capabilities(
            &self,
        ) -> Result<bleng_core::BackendCapabilities, bleng_core::BackendError> {
            self.0.capabilities()
        }
        fn bind_event_ingress(
            &self,
            ingress: Arc<bleng_core::BackendEventIngressHandle>,
        ) -> Result<(), bleng_core::BackendError> {
            self.0.bind_event_ingress(ingress)
        }
        fn dispatch(
            &self,
            cmd: bleng_core::BleCommand,
        ) -> Result<(), bleng_core::CommandDispatchError> {
            self.0.dispatch(cmd)
        }
        fn cancel_operation(
            &self,
            req: bleng_core::CancelOperationRequest,
        ) -> Result<bleng_core::CancelOutcome, bleng_core::CommandDispatchError> {
            self.0.cancel_operation(req)
        }
        fn dispose(&self) -> Result<(), bleng_core::BackendError> {
            self.0.dispose()
        }
        fn active_resource_counts(&self) -> Vec<(String, u64)> {
            vec![
                ("callbacks".to_owned(), self.1.load(Ordering::Relaxed)),
                ("timers".to_owned(), 0),
                ("callbacks".to_owned(), 0),
            ]
        }
    }

    let rt = runtime();
    // Clean start -> already started -> clean shutdown -> idempotent shutdown_view
    let central = Central::from_backend(Arc::new(FakeBackend::new()));
    assert!(!central.is_active().unwrap());
    let started = rt.block_on(central.start()).unwrap();
    assert_eq!(
        started.adapter_snapshot.state,
        bleng_core::AdapterState::PoweredOn
    );
    assert!(central.is_active().unwrap());
    assert!(matches!(
        rt.block_on(central.start()),
        Err(CentralFfiError::AlreadyStarted)
    ));
    let counts = rt.block_on(central.shutdown()).unwrap();
    assert_eq!(counts[0].name, "callbacks");
    assert_eq!(counts[0].count, 0);
    assert!(!central.is_active().unwrap());
    let second_close = rt.block_on(central.shutdown_receipt());
    assert!(second_close.owner_closed);
    assert!(second_close.failure.is_none());

    // Non-zero resource count surfaces ResourcesNotZero and caches close failure
    let leaky = Central::from_backend(Arc::new(LeakyBackend(
        FakeBackend::new(),
        AtomicU64::new(2),
    )));
    rt.block_on(leaky.start()).unwrap();
    let err = rt.block_on(leaky.shutdown()).unwrap_err();
    assert_eq!(
        err,
        CentralFfiError::ResourcesNotZero {
            resources: vec![super::ForeignResourceCount {
                name: "callbacks".to_owned(),
                count: 2,
            }],
        }
    );
    assert_eq!(rt.block_on(leaky.shutdown()), Err(err));
    let close_view = rt.block_on(leaky.shutdown_receipt());
    assert!(close_view.owner_closed);
    assert_eq!(
        close_view.failure.unwrap().code,
        "central.resources_not_zero"
    );
}

#[test]
fn unstarted_shutdown_succeeds_without_ambient_tokio_runtime() {
    use std::future::Future;
    use std::task::{Context, Poll, Wake, Waker};

    struct ThreadUnparker(std::thread::Thread);
    impl Wake for ThreadUnparker {
        fn wake(self: Arc<Self>) {
            self.0.unpark();
        }
    }

    let central = Central::from_backend(Arc::new(FakeBackend::new()));
    let waker = Waker::from(Arc::new(ThreadUnparker(std::thread::current())));
    let mut cx = Context::from_waker(&waker);
    let mut future = std::pin::pin!(central.shutdown());
    let result = loop {
        match future.as_mut().poll(&mut cx) {
            Poll::Ready(res) => break res,
            Poll::Pending => std::thread::park_timeout(std::time::Duration::from_millis(50)),
        }
    };
    assert!(result.is_ok(), "unstarted shutdown failed: {result:?}");
}

#[test]
fn retirement_cleanup_failure_reports_owner_closed_with_failure() {
    struct FailingDisposeBackend(FakeBackend);

    impl BleBackend for FailingDisposeBackend {
        fn capabilities(
            &self,
        ) -> Result<bleng_core::BackendCapabilities, bleng_core::BackendError> {
            self.0.capabilities()
        }
        fn bind_event_ingress(
            &self,
            ingress: Arc<bleng_core::BackendEventIngressHandle>,
        ) -> Result<(), bleng_core::BackendError> {
            self.0.bind_event_ingress(ingress)
        }
        fn dispatch(
            &self,
            cmd: bleng_core::BleCommand,
        ) -> Result<(), bleng_core::CommandDispatchError> {
            self.0.dispatch(cmd)
        }
        fn cancel_operation(
            &self,
            req: bleng_core::CancelOperationRequest,
        ) -> Result<bleng_core::CancelOutcome, bleng_core::CommandDispatchError> {
            self.0.cancel_operation(req)
        }
        fn dispose(&self) -> Result<(), bleng_core::BackendError> {
            Err(bleng_core::BackendError::BackendCleanup {
                detail: "simulated dispose failure".to_owned(),
                platform_details: None,
            })
        }
        fn active_resource_counts(&self) -> Vec<(String, u64)> {
            self.0.active_resource_counts()
        }
    }

    let rt = runtime();

    // Running owner whose shutdown cleanup fails still permanently closes the Rust owner.
    let running = Central::from_backend(Arc::new(FailingDisposeBackend(FakeBackend::new())));
    rt.block_on(running.start()).unwrap();
    let err = rt.block_on(running.shutdown()).unwrap_err();
    assert!(matches!(err, CentralFfiError::RetirementCleanup { .. }));
    assert_eq!(rt.block_on(running.shutdown()), Err(err));
    let receipt = rt.block_on(running.shutdown_receipt());
    assert!(receipt.owner_closed);
    let failure = receipt.failure.expect("retirement cleanup failure");
    assert_eq!(failure.code, "central.retirement_cleanup_failed");
    assert!(!running.is_active().unwrap());

    // Unstarted owner whose dispose fails also closes permanently with a failure.
    let unstarted = Central::from_backend(Arc::new(FailingDisposeBackend(FakeBackend::new())));
    let receipt = rt.block_on(unstarted.shutdown_receipt());
    assert!(receipt.owner_closed);
    let failure = receipt.failure.expect("unstarted cleanup failure");
    assert_eq!(failure.code, "central.retirement_cleanup_failed");
    assert!(matches!(
        rt.block_on(unstarted.start()),
        Err(CentralFfiError::Closed)
    ));
}

#[derive(Default)]
struct StartupBackend {
    inner: FakeBackend,
    counts: StartupCounts,
    pause_capabilities: Option<(mpsc::Sender<()>, Mutex<mpsc::Receiver<()>>)>,
    fail_bind: bool,
    fail_dispose: bool,
    callbacks: u64,
    disposing: tokio::sync::Notify,
    resume: Option<Mutex<mpsc::Receiver<()>>>,
}

#[derive(Default)]
struct StartupCounts {
    capabilities_calls: AtomicU64,
    disposals: AtomicU64,
    final_counts: Option<mpsc::Sender<(u64, u64)>>,
}

impl Drop for StartupCounts {
    fn drop(&mut self) {
        if let Some(tx) = &self.final_counts {
            let _ = tx.send((
                *self.capabilities_calls.get_mut(),
                *self.disposals.get_mut(),
            ));
        }
    }
}

impl BleBackend for StartupBackend {
    fn capabilities(&self) -> Result<bleng_core::BackendCapabilities, bleng_core::BackendError> {
        self.counts
            .capabilities_calls
            .fetch_add(1, Ordering::Relaxed);
        if let Some((entered, release)) = &self.pause_capabilities {
            entered.send(()).unwrap();
            release
                .lock()
                .unwrap()
                .recv_timeout(Duration::from_secs(5))
                .unwrap();
        }
        self.inner.capabilities()
    }
    fn bind_event_ingress(
        &self,
        ingress: Arc<bleng_core::BackendEventIngressHandle>,
    ) -> Result<(), bleng_core::BackendError> {
        if self.fail_bind {
            return Err(bleng_core::BackendError::BackendAssembly {
                detail: "simulated bind failure".to_owned(),
            });
        }
        self.inner.bind_event_ingress(ingress)
    }
    fn dispatch(&self, _: bleng_core::BleCommand) -> Result<(), bleng_core::CommandDispatchError> {
        Err(bleng_core::CommandDispatchError::InvalidState {
            detail: "simulated init failure".to_owned(),
        })
    }
    fn cancel_operation(
        &self,
        req: bleng_core::CancelOperationRequest,
    ) -> Result<bleng_core::CancelOutcome, bleng_core::CommandDispatchError> {
        self.inner.cancel_operation(req)
    }
    fn dispose(&self) -> Result<(), bleng_core::BackendError> {
        self.counts.disposals.fetch_add(1, Ordering::Relaxed);
        self.disposing.notify_one();
        if let Some(resume) = &self.resume {
            resume
                .lock()
                .unwrap()
                .recv_timeout(Duration::from_secs(5))
                .unwrap();
        }
        self.inner.dispose()?;
        if self.fail_dispose {
            return Err(bleng_core::BackendError::BackendCleanup {
                detail: "simulated cleanup failure".to_owned(),
                platform_details: None,
            });
        }
        Ok(())
    }
    fn active_resource_counts(&self) -> Vec<(String, u64)> {
        vec![("callbacks".to_owned(), self.callbacks)]
    }
}

fn track_startup(mut backend: StartupBackend) -> (Arc<Central>, mpsc::Receiver<(u64, u64)>) {
    let (tx, counts) = mpsc::channel();
    backend.counts.final_counts = Some(tx);
    (Central::from_backend(Arc::new(backend)), counts)
}

#[test]
fn startup_rollback_only_schedules_unclaimed_backends_and_never_runs_a_queued_job_inline() {
    for claimed in [false, true] {
        let backend = Arc::new(StartupBackend::default());
        let (tx, rx) = tokio::sync::watch::channel(None);
        let candidate = super::AssemblyBackend {
            backend: backend.clone(),
            rollback: Mutex::new(Some(tx)),
        };
        if claimed {
            candidate.capabilities().unwrap();
        }
        let mut scheduled = None;
        candidate.rollback_with(|job| {
            scheduled = Some(job);
            Ok(())
        });
        drop(candidate);
        assert_eq!(backend.counts.disposals.load(Ordering::Relaxed), 0);
        assert_eq!(scheduled.is_some(), !claimed);
        if let Some(job) = scheduled {
            job();
            assert_eq!(backend.counts.disposals.load(Ordering::Relaxed), 1);
        }
        assert_eq!(rx.borrow().clone().unwrap(), Ok(()));
    }
}

#[test]
fn startup_rollback_spawn_failure_disposes_once_even_after_cancellation() {
    for (cancelled, fail_dispose, callbacks) in [
        (true, false, 0),
        (false, false, 0),
        (false, true, 0),
        (false, false, 2),
    ] {
        let backend = Arc::new(StartupBackend {
            fail_dispose,
            callbacks,
            ..Default::default()
        });
        let (tx, rx) = tokio::sync::watch::channel(None);
        let candidate = super::AssemblyBackend {
            backend: backend.clone(),
            rollback: Mutex::new(Some(tx)),
        };
        let receiver = (!cancelled).then_some(rx);
        candidate.rollback_with(|_| Err(std::io::ErrorKind::WouldBlock.into()));
        drop(candidate);
        assert_eq!(backend.counts.disposals.load(Ordering::Relaxed), 1);
        if let Some(receiver) = receiver {
            let result = receiver.borrow().clone().expect("rollback result");
            if fail_dispose {
                assert!(result.unwrap_err().contains("simulated cleanup failure"));
            } else if callbacks != 0 {
                assert!(result.unwrap_err().contains("callbacks"));
            } else {
                assert_eq!(result, Ok(()));
            }
        }
    }
}

#[test]
fn startup_cancel_before_gate_disposes_once_even_when_close_beats_admission() {
    let (central, counts) = track_startup(StartupBackend::default());
    // Retain the queued work across cancellation, then run real admission after close.
    let (queued, worker) = mpsc::channel();
    let mut start = Box::pin(central.start_with(async move |bleng, backend| {
        queued.send((bleng, backend)).unwrap();
        std::future::pending().await
    }));
    let mut cx = Context::from_waker(Waker::noop());
    assert!(start.as_mut().poll(&mut cx).is_pending());
    let (bleng, backend) = worker.try_recv().unwrap();
    drop(start);
    let rt = runtime();
    rt.block_on(bleng.shutdown()).unwrap();
    assert!(rt.block_on(bleng.assemble_backend(backend)).is_err());
    assert_eq!(counts.recv_timeout(Duration::from_secs(5)).unwrap(), (0, 1));
    let receipt = rt.block_on(central.shutdown_receipt());
    assert!(receipt.owner_closed && receipt.failure.is_some());
    assert_eq!(central.last_close(), Some(receipt));
    assert_eq!(rt.block_on(central.start()), Err(CentralFfiError::Closed));
}

#[test]
fn startup_cancel_inside_gate_leaves_disposal_to_gate() {
    let (entered, paused) = mpsc::channel();
    let (release, resume) = mpsc::channel();
    let (central, counts) = track_startup(StartupBackend {
        pause_capabilities: Some((entered, Mutex::new(resume))),
        ..Default::default()
    });
    let mut start = Box::pin(central.start());
    let mut cx = Context::from_waker(Waker::noop());
    assert!(start.as_mut().poll(&mut cx).is_pending());
    paused.recv_timeout(Duration::from_secs(5)).unwrap();
    drop(start);
    release.send(()).unwrap();
    assert_eq!(counts.recv_timeout(Duration::from_secs(5)).unwrap(), (1, 1));
    let receipt = runtime().block_on(central.shutdown_receipt());
    assert!(receipt.owner_closed && receipt.failure.is_some());
    assert_eq!(central.last_close(), Some(receipt));
}

#[tokio::test]
async fn startup_duplicate_assembly_cannot_dispose_the_live_backend() {
    let backend = Arc::new(StartupBackend::default());
    let central = Central::from_backend(backend.clone());
    let err = central
        .start_with(async |bleng, candidate| {
            bleng.assemble_backend(Arc::clone(&candidate)).await?;
            let duplicate = bleng.assemble_backend(candidate).await;
            assert!(matches!(duplicate, Err(bleng::BlengError::Busy { .. })));
            assert_eq!(backend.counts.disposals.load(Ordering::Relaxed), 0);
            duplicate
        })
        .await
        .unwrap_err();
    assert!(matches!(err, CentralFfiError::Platform { .. }));
    assert_eq!(backend.counts.capabilities_calls.load(Ordering::Relaxed), 1);
    assert_eq!(backend.counts.disposals.load(Ordering::Relaxed), 1);
    assert!(central.shutdown_receipt().await.failure.is_none());
}

#[tokio::test]
async fn startup_rejection_before_gate_reports_disposal_failure() {
    let backend = Arc::new(StartupBackend {
        fail_dispose: true,
        ..Default::default()
    });
    let central = Central::from_backend(backend.clone());
    let err = central
        .start_with(async |bleng, backend| {
            bleng.shutdown().await?;
            bleng.assemble_backend(backend).await
        })
        .await
        .unwrap_err();
    let CentralFfiError::StartupCleanup { primary, cleanup } = &err else {
        panic!("expected rejection and cleanup failure: {err}");
    };
    assert_eq!(primary, &bleng::BlengError::Closed.to_string());
    assert!(cleanup.contains("simulated cleanup failure"));
    assert_eq!(backend.counts.capabilities_calls.load(Ordering::Relaxed), 0);
    assert_eq!(backend.counts.disposals.load(Ordering::Relaxed), 1);
    assert_eq!(
        central.shutdown_receipt().await,
        super::ForeignOwnerClose::from_error(true, &err)
    );
}

#[test]
fn startup_cleanup_failure_reports_owner_closed_with_failure() {
    let rt = runtime();
    let backend = Arc::new(StartupBackend {
        fail_bind: true,
        fail_dispose: true,
        ..Default::default()
    });
    let central = Central::from_backend(backend.clone());
    let err = rt.block_on(central.start()).unwrap_err();
    let CentralFfiError::StartupCleanup { primary, cleanup } = &err else {
        panic!("expected both startup and rollback failures: {err}");
    };
    assert!(primary.contains("simulated bind failure"));
    assert!(primary.contains("simulated cleanup failure"));
    assert!(cleanup.contains("rollback failed during assembly"));
    let receipt = rt.block_on(central.shutdown_receipt());
    assert_eq!(receipt, rt.block_on(central.shutdown_receipt()));
    assert_eq!(backend.counts.disposals.load(Ordering::Relaxed), 1);
    assert!(receipt.owner_closed);
    let failure = receipt.failure.expect("startup cleanup failure");
    assert_eq!(failure.code, "central.startup_cleanup_failed");
    for cause in ["simulated bind failure", "simulated cleanup failure"] {
        assert_eq!(
            failure.message.matches(cause).count(),
            1,
            "{}",
            failure.message
        );
    }
    assert!(matches!(
        rt.block_on(central.start()),
        Err(CentralFfiError::Closed)
    ));
}

#[test]
fn startup_bind_failure_with_clean_rollback_disposes_once() {
    let rt = runtime();
    let backend = Arc::new(StartupBackend {
        fail_bind: true,
        ..Default::default()
    });
    let central = Central::from_backend(backend.clone());
    let err = rt.block_on(central.start()).unwrap_err();
    assert!(
        matches!(err, CentralFfiError::Platform { detail } if detail.contains("simulated bind failure"))
    );
    assert!(rt.block_on(central.shutdown()).unwrap().is_empty());
    assert_eq!(backend.counts.disposals.load(Ordering::Relaxed), 1);
}

#[test]
fn startup_bind_failure_with_nonzero_counts_seals_cleanup_failure() {
    let rt = runtime();
    let backend = Arc::new(StartupBackend {
        fail_bind: true,
        callbacks: 2,
        ..Default::default()
    });
    let central = Central::from_backend(backend.clone());
    let err = rt.block_on(central.start()).unwrap_err();
    let CentralFfiError::StartupCleanup { primary, cleanup } = &err else {
        panic!("expected bind failure and leaked callbacks: {err}");
    };
    assert!(primary.contains("simulated bind failure"));
    assert!(primary.contains("callbacks"));
    assert!(cleanup.contains("rollback failed during assembly"));
    assert_eq!(err.to_string().matches("callbacks").count(), 1);
    let receipt = super::ForeignOwnerClose::from_error(true, &err);
    assert_eq!(central.last_close(), Some(receipt.clone()));
    assert_eq!(rt.block_on(central.shutdown_receipt()), receipt);
    assert_eq!(backend.counts.disposals.load(Ordering::Relaxed), 1);
}

#[test]
fn startup_rollback_keeps_init_failure_and_nonzero_counts() {
    let rt = runtime();
    let backend = Arc::new(StartupBackend {
        callbacks: 2,
        ..Default::default()
    });
    let central = Central::from_backend(backend.clone());
    let err = rt.block_on(central.start()).unwrap_err();
    let CentralFfiError::StartupCleanup { primary, cleanup } = &err else {
        panic!("expected init failure and leaked callbacks: {err}");
    };
    assert!(primary.contains("simulated init failure"));
    assert!(cleanup.contains("callbacks"));
    let receipt = super::ForeignOwnerClose::from_error(true, &err);
    assert_eq!(central.last_close(), Some(receipt.clone()));
    assert_eq!(rt.block_on(central.shutdown()), Err(err));
    assert_eq!(rt.block_on(central.shutdown_receipt()), receipt);
    assert_eq!(rt.block_on(central.start()), Err(CentralFfiError::Closed));
    assert_eq!(backend.counts.disposals.load(Ordering::Relaxed), 1);
}

#[tokio::test]
async fn disposal_error_keeps_residual_counts_on_startup_and_unstarted_close() {
    for start in [false, true] {
        let backend = Arc::new(StartupBackend {
            fail_dispose: true,
            callbacks: 2,
            ..Default::default()
        });
        let central = Central::from_backend(backend.clone());
        let error = if start {
            central.start().await.unwrap_err()
        } else {
            central.shutdown().await.unwrap_err()
        };
        let detail = match &error {
            CentralFfiError::StartupCleanup { primary, cleanup } if start => {
                assert!(primary.contains("simulated init failure"));
                cleanup
            }
            CentralFfiError::RetirementCleanup { additional, .. } if !start => additional,
            _ => panic!("unexpected cleanup failure {error}"),
        };
        assert!(detail.contains("simulated cleanup failure"), "{detail}");
        assert!(detail.contains("callbacks"), "{detail}");
        assert!(detail.contains('2'), "{detail}");
        assert_eq!(
            central.shutdown_receipt().await,
            super::ForeignOwnerClose::from_error(true, &error)
        );
        assert_eq!(central.shutdown().await, Err(error));
        assert_eq!(backend.counts.disposals.load(Ordering::Relaxed), 1);
    }
}

#[tokio::test]
async fn cancelled_shutdown_seals_unverified_cleanup_and_never_disposes_twice() {
    let (resume, paused) = mpsc::channel();
    let (central, counts) = track_startup(StartupBackend {
        resume: Some(Mutex::new(paused)),
        ..Default::default()
    });
    let mut shutdown = Box::pin(central.shutdown());
    assert!(
        shutdown
            .as_mut()
            .poll(&mut Context::from_waker(Waker::noop()))
            .is_pending()
    );
    assert_eq!(central.shutdown().await, Err(CentralFfiError::Busy));
    drop(shutdown);
    let receipt = central
        .last_close()
        .expect("cancelled shutdown is terminal");
    assert!(receipt.owner_closed);
    let failure = receipt.failure.as_ref().expect("interrupted cleanup");
    assert!(failure.message.contains("unverified"));
    resume.send(()).unwrap();
    assert_eq!(counts.recv_timeout(Duration::from_secs(5)).unwrap(), (0, 1));
    assert_eq!(central.shutdown_receipt().await, receipt);
    let error = central.shutdown().await.unwrap_err();
    assert_eq!(super::ForeignOwnerClose::from_error(true, &error), receipt);
}

#[tokio::test]
async fn startup_cancel_during_rollback_preserves_primary_and_rejects_concurrent_close() {
    let (resume, paused) = mpsc::channel();
    let backend = Arc::new(StartupBackend {
        resume: Some(Mutex::new(paused)),
        ..Default::default()
    });
    let central = Central::from_backend(backend.clone());
    let mut start = Box::pin(central.start());
    tokio::select! {
        result = &mut start => panic!("rollback should still be pending: {result:?}"),
        () = async {
            // The actor can begin disposal before the init error reaches Central.
            backend.disposing.notified().await;
            while matches!(*central.inner.lock().unwrap(), CentralState::Starting { .. }) {
                tokio::task::yield_now().await;
            }
        } => (),
        () = tokio::time::sleep(Duration::from_secs(2)) => panic!("rollback did not start"),
    }
    assert_eq!(
        central.shutdown_receipt().await,
        super::ForeignOwnerClose::busy()
    );
    assert_eq!(central.shutdown().await, Err(CentralFfiError::Busy));
    assert_eq!(central.start().await, Err(CentralFfiError::Busy));
    drop(start);
    resume.send(()).unwrap();
    let receipt = central.shutdown_receipt().await;
    assert!(receipt.owner_closed);
    assert_eq!(receipt, central.shutdown_receipt().await);
    assert_eq!(central.start().await, Err(CentralFfiError::Closed));
    assert_eq!(backend.counts.disposals.load(Ordering::Relaxed), 1);
    let message = receipt.failure.unwrap().message;
    assert!(message.contains("simulated init failure"), "{message}");
    assert!(message.contains("interrupted"), "{message}");
}

#[test]
fn adopt_peripheral_rejects_starting_and_shutting_down_as_busy() {
    for state in [
        CentralState::Starting {
            in_flight: Arc::new(Mutex::new(InFlightStart::default())),
        },
        CentralState::ShuttingDown {
            in_flight: InFlightShutdown::new(None, None, None, None).0,
        },
    ] {
        let central = Arc::new(Central {
            owner_id: 99,
            inner: Mutex::new(state),
            close_view: Mutex::new(None),
        });
        let BlengFfiError::Operation { failure } =
            central.adopt_peripheral("42".to_owned()).err().unwrap();
        assert_eq!(failure.domain, bleng_core::FailureDomain::Lifecycle);
        assert_eq!(failure.code, "central.busy");
    }
}

#[tokio::test]
async fn idle_adapter_observation_does_not_pin_bleng_on_central_drop() {
    let backend = Arc::new(FakeBackend::new());
    let central = Central::from_backend(backend);
    central.start().await.expect("start");
    let obs = central.begin_observe_adapter().expect("observe adapter");
    drop(central);
    let event = obs
        .next_observation(1_000)
        .await
        .expect("owner closed observation");
    assert_eq!(
        event,
        crate::ForeignAdapterObservation::Ended {
            reason: crate::ForeignStreamEndReason::OwnerClosed,
        }
    );
}

#[tokio::test]
async fn gatt_session_await_invalidated_completes_across_central_shutdown() {
    let central = Central::from_backend(Arc::new(FakeBackend::new()));
    central.start().await.expect("start");
    let peripheral = Arc::clone(&central)
        .adopt_peripheral("1".to_owned())
        .expect("adopt");
    let connection = peripheral
        .begin_connect(false)
        .expect("begin connect")
        .wait(5_000)
        .await
        .expect("connected");
    let session = connection
        .begin_discover_gatt()
        .expect("begin discover")
        .wait(5_000)
        .await
        .expect("discovered");
    let waiter = tokio::spawn({
        let session = Arc::clone(&session);
        async move { session.await_invalidated(5_000).await }
    });
    tokio::task::yield_now().await;
    central.shutdown().await.expect("clean shutdown");
    waiter
        .await
        .expect("join")
        .expect("invalidation must resolve cleanly across owner shutdown");
}

#[tokio::test]
async fn shutdown_waits_for_cancelled_shutdown_disposal_barrier_before_returning() {
    let (resume, paused) = mpsc::channel();
    let backend = Arc::new(StartupBackend {
        resume: Some(Mutex::new(paused)),
        ..Default::default()
    });
    let central = Central::from_backend(backend.clone());
    let mut shutdown = Box::pin(central.shutdown());
    assert!(
        shutdown
            .as_mut()
            .poll(&mut Context::from_waker(Waker::noop()))
            .is_pending()
    );
    backend.disposing.notified().await;
    drop(shutdown);

    // Follow-up shutdown() must wait until background disposal completes rather than racing
    // ProcessLease on immediate owner recreation.
    let mut waiter = tokio::spawn({
        let central = Arc::clone(&central);
        async move { central.shutdown().await }
    });
    tokio::select! {
        res = &mut waiter => panic!("shutdown returned before disposal finished: {res:?}"),
        () = tokio::time::sleep(Duration::from_millis(80)) => {}
    }
    resume.send(()).unwrap();
    let err = waiter.await.expect("join").expect_err("interrupted close");
    assert!(err.to_string().contains("unverified"), "{err}");
    assert_eq!(backend.counts.disposals.load(Ordering::Relaxed), 1);
}

#[tokio::test]
async fn cancelled_start_before_gate_waits_for_unattached_rollback_disposal_barrier() {
    let (resume, paused) = mpsc::channel();
    let backend = Arc::new(StartupBackend {
        resume: Some(Mutex::new(paused)),
        ..Default::default()
    });
    let central = Central::from_backend(backend.clone());
    let mut start = Box::pin(central.start_with(async move |_bleng, candidate| {
        // Never call `assemble_backend` so `candidate` drops unattached on cancel.
        let _keep = candidate;
        std::future::pending().await
    }));
    assert!(
        start
            .as_mut()
            .poll(&mut Context::from_waker(Waker::noop()))
            .is_pending()
    );
    drop(start);
    backend.disposing.notified().await;

    let mut receipt_waiter = tokio::spawn({
        let central = Arc::clone(&central);
        async move { central.shutdown_receipt().await }
    });
    tokio::select! {
        res = &mut receipt_waiter => panic!("shutdown_receipt returned before unattached rollback finished: {res:?}"),
        () = tokio::time::sleep(Duration::from_millis(80)) => {}
    }
    resume.send(()).unwrap();
    let receipt = receipt_waiter.await.expect("join");
    assert!(receipt.owner_closed);
    assert!(receipt.failure.is_some());
    assert_eq!(backend.counts.disposals.load(Ordering::Relaxed), 1);
}

#[tokio::test]
async fn force_retire_aborts_abandoned_starting_and_shutting_down_futures_without_busy_spin() {
    use std::time::Instant;

    // 1. Abandoned `start()` future still alive (never dropped!) in `CentralState::Starting`:
    //    `retention::retire(token)` must force-retire it cleanly in < 2s without a 10s Busy spin.
    let backend_start = Arc::new(StartupBackend::default());
    let central_start = Central::from_backend(backend_start.clone());
    let token_start = crate::retention::hold(central_start.owner_id());
    assert!(token_start > 0);
    let mut abandoned_start = Box::pin(central_start.start_with(async move |_bleng, candidate| {
        // Hold `candidate` forever inside the abandoned foreign `RustFuture`.
        let _leaked = candidate;
        std::future::pending().await
    }));
    assert!(
        abandoned_start
            .as_mut()
            .poll(&mut Context::from_waker(Waker::noop()))
            .is_pending()
    );
    let started = Instant::now();
    let outcome = tokio::task::spawn_blocking(move || crate::retention::retire(token_start))
        .await
        .expect("join");
    assert_eq!(outcome, crate::retention::RETIRED);
    assert!(
        started.elapsed() < Duration::from_secs(2),
        "abandoned Starting future took too long to force-retire: {:?}",
        started.elapsed()
    );
    assert_eq!(backend_start.counts.disposals.load(Ordering::Relaxed), 1);
    assert_eq!(
        crate::retention::hold(central_start.owner_id()),
        crate::retention::INVALID_HANDLE
    );
    // Dropping the leaked future afterwards must be a complete no-op (no double dispose).
    drop(abandoned_start);
    assert_eq!(backend_start.counts.disposals.load(Ordering::Relaxed), 1);

    // 2. Abandoned `shutdown()` future still alive in `CentralState::ShuttingDown` AND
    //    `hold()` rejected as soon as `ShuttingDown` starts.
    let (resume, paused) = mpsc::channel();
    let backend_stop = Arc::new(StartupBackend {
        resume: Some(Mutex::new(paused)),
        ..Default::default()
    });
    let central_stop = Central::from_backend(backend_stop.clone());
    let token_stop = crate::retention::hold(central_stop.owner_id());
    assert!(token_stop > 0);
    let mut abandoned_shutdown = Box::pin(central_stop.shutdown());
    assert!(
        abandoned_shutdown
            .as_mut()
            .poll(&mut Context::from_waker(Waker::noop()))
            .is_pending()
    );
    backend_stop.disposing.notified().await;
    // C1-HIGH-3: once `ShuttingDown` begins, a fresh `hold(owner_id)` must be refused.
    assert_eq!(
        crate::retention::hold(central_stop.owner_id()),
        crate::retention::INVALID_HANDLE
    );

    let retire_task = tokio::task::spawn_blocking(move || crate::retention::retire(token_stop));
    tokio::time::sleep(Duration::from_millis(50)).await;
    resume.send(()).unwrap();
    let stop_outcome = tokio::time::timeout(Duration::from_secs(2), retire_task)
        .await
        .expect("force_retire must not stall on abandoned ShuttingDown future")
        .expect("join");
    assert_eq!(stop_outcome, crate::retention::RETIRED);
    assert_eq!(backend_stop.counts.disposals.load(Ordering::Relaxed), 1);
    drop(abandoned_shutdown);
    assert_eq!(backend_stop.counts.disposals.load(Ordering::Relaxed), 1);
}

#[tokio::test]
async fn force_retire_preserves_created_disposal_error_and_seals_on_timeout_drop() {
    // 1. R2-A1: Failed unstarted disposal during an abandoned `shutdown()` must propagate its
    //    `RetirementCleanup` error through `force_retire()` and stay sealed on `last_close()`.
    let (resume, paused) = mpsc::channel();
    let backend_err = Arc::new(StartupBackend {
        fail_dispose: true,
        resume: Some(Mutex::new(paused)),
        ..Default::default()
    });
    let central_err = Central::from_backend(backend_err.clone());
    let mut abandoned = Box::pin(central_err.shutdown());
    assert!(
        abandoned
            .as_mut()
            .poll(&mut Context::from_waker(Waker::noop()))
            .is_pending()
    );
    backend_err.disposing.notified().await;

    let retire_fut = tokio::spawn({
        let central = Arc::clone(&central_err);
        async move { central.force_retire().await }
    });
    tokio::time::sleep(Duration::from_millis(30)).await;
    resume.send(()).unwrap();
    let forced = tokio::time::timeout(Duration::from_secs(2), retire_fut)
        .await
        .expect("force_retire joined failed Created disposal")
        .expect("join");
    assert!(
        matches!(forced, Err(CentralFfiError::RetirementCleanup { .. })),
        "force_retire must preserve Created disposal error, got {forced:?}"
    );
    let receipt = central_err.last_close().expect("sealed close view");
    assert!(receipt.owner_closed && receipt.failure.is_some());
    drop(abandoned);

    // 2. R2-A2: Dropping `force_retire()` mid-await (e.g., on SHUTDOWN_BUDGET timeout) must run
    //    `ForceRetireGuard` and seal `Closed` rather than leaving `Central` wedged in `ShuttingDown`.
    let (resume_stuck, paused_stuck) = mpsc::channel();
    let backend_stuck = Arc::new(StartupBackend {
        resume: Some(Mutex::new(paused_stuck)),
        ..Default::default()
    });
    let central_stuck = Central::from_backend(backend_stuck.clone());
    let mut abandoned_shutdown = Box::pin(central_stuck.shutdown());
    assert!(
        abandoned_shutdown
            .as_mut()
            .poll(&mut Context::from_waker(Waker::noop()))
            .is_pending()
    );
    backend_stuck.disposing.notified().await;

    let mut stalled_force = Box::pin(central_stuck.force_retire());
    assert!(
        stalled_force
            .as_mut()
            .poll(&mut Context::from_waker(Waker::noop()))
            .is_pending()
    );
    // Drop both futures while disposal is still paused: `ForceRetireGuard` must seal `Closed`
    // with the disposal barrier attached, never leaving `Central` wedged in `ShuttingDown`.
    drop(abandoned_shutdown);
    drop(stalled_force);
    assert!(
        central_stuck.last_close().is_some(),
        "dropping force_retire must seal Closed instead of wedging ShuttingDown"
    );
    resume_stuck.send(()).unwrap();
    let receipt = tokio::time::timeout(Duration::from_secs(2), central_stuck.shutdown_receipt())
        .await
        .expect("shutdown_receipt must not wedge after dropped force_retire");
    assert!(receipt.owner_closed);
    assert_eq!(backend_stuck.counts.disposals.load(Ordering::Relaxed), 1);
}
