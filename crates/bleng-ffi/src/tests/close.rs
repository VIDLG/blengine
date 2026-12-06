use std::{
    panic::{AssertUnwindSafe, catch_unwind},
    sync::atomic::AtomicU64,
    sync::{Arc, Mutex, mpsc},
    time::Duration,
};

use bleng_backend_in_memory::FakeBackend;
use bleng_core::BleBackend;

use super::{Central, CentralFfiError, CentralState};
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
        inner: Mutex::new(CentralState::Starting),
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
        inner: Mutex::new(CentralState::Starting),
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
        inner: Mutex::new(CentralState::Starting),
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
            vec![(
                "callbacks".to_owned(),
                self.1.load(std::sync::atomic::Ordering::Relaxed),
            )]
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
    assert!(matches!(err, CentralFfiError::ResourcesNotZero { .. }));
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

#[test]
fn startup_cleanup_failure_reports_owner_closed_with_failure() {
    struct FailingStartupAndDisposeBackend(FakeBackend);

    impl BleBackend for FailingStartupAndDisposeBackend {
        fn capabilities(
            &self,
        ) -> Result<bleng_core::BackendCapabilities, bleng_core::BackendError> {
            self.0.capabilities()
        }
        fn bind_event_ingress(
            &self,
            _ingress: Arc<bleng_core::BackendEventIngressHandle>,
        ) -> Result<(), bleng_core::BackendError> {
            Err(bleng_core::BackendError::BackendAssembly {
                detail: "simulated bind failure".to_owned(),
            })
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
                detail: "simulated cleanup failure".to_owned(),
                platform_details: None,
            })
        }
        fn active_resource_counts(&self) -> Vec<(String, u64)> {
            self.0.active_resource_counts()
        }
    }

    let rt = runtime();
    let central = Central::from_backend(Arc::new(FailingStartupAndDisposeBackend(
        FakeBackend::new(),
    )));
    let err = rt.block_on(central.start()).unwrap_err();
    assert!(matches!(err, CentralFfiError::StartupCleanup { .. }));
    let receipt = rt.block_on(central.shutdown_receipt());
    assert!(receipt.owner_closed);
    let failure = receipt.failure.expect("startup cleanup failure");
    assert_eq!(failure.code, "central.startup_cleanup_failed");
    assert!(matches!(
        rt.block_on(central.start()),
        Err(CentralFfiError::Closed)
    ));
}

#[test]
fn adopt_peripheral_rejects_starting_and_shutting_down_as_busy() {
    for state in [CentralState::Starting, CentralState::ShuttingDown] {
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
