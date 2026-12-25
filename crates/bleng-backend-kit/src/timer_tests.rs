//! The timer thread's contract: one expiry per armed deadline, and a shutdown that returns.

use std::sync::mpsc;
use std::time::{Duration, Instant};

use super::*;

#[test]
fn an_armed_deadline_expires_once() {
    let (expired, received) = mpsc::channel();
    let service = TimerService::start(move |connection, token| {
        let _ = expired.send((connection, token));
    })
    .expect("the timer thread starts");
    assert!(
        service
            .handle()
            .arm(Instant::now() + Duration::from_millis(20), 7, 3)
    );
    let (connection, token) = received
        .recv_timeout(Duration::from_secs(5))
        .expect("the deadline expires");
    assert_eq!((connection, token), (7, 3));
    // Nothing arms it again, so a second expiry would be a defect.
    assert!(received.recv_timeout(Duration::from_millis(200)).is_err());
}

#[test]
fn a_panicking_expiry_does_not_kill_the_timer_thread() {
    let (expired, received) = mpsc::channel();
    let calls = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let counter = std::sync::Arc::clone(&calls);
    let service = TimerService::start(move |connection, token| {
        if counter.fetch_add(1, std::sync::atomic::Ordering::SeqCst) == 0 {
            panic!("intentional expiry panic");
        }
        let _ = expired.send((connection, token));
    })
    .expect("the timer thread starts");
    let handle = service.handle();
    assert!(handle.arm(Instant::now() + Duration::from_millis(10), 1, 1));
    assert!(handle.arm(Instant::now() + Duration::from_millis(50), 2, 2));

    let fired = received
        .recv_timeout(Duration::from_secs(5))
        .expect("the timer thread must survive a panicking expiry");
    assert_eq!(fired, (2, 2));
    assert_eq!(calls.load(std::sync::atomic::Ordering::SeqCst), 2);
}

#[test]
fn a_deadline_that_has_not_come_is_not_expired() {
    let (expired, received) = mpsc::channel();
    let service = TimerService::start(move |connection, token| {
        let _ = expired.send((connection, token));
    })
    .expect("the timer thread starts");
    assert!(
        service
            .handle()
            .arm(Instant::now() + Duration::from_secs(30), 1, 1)
    );
    assert!(received.recv_timeout(Duration::from_millis(300)).is_err());
}

/// The defect this module exists for: a handle clone left in backend state used to keep the channel
/// connected, so the join waited for the next deadline (up to an hour with nothing armed).
#[test]
fn shutdown_returns_promptly_while_a_handle_clone_is_still_alive() {
    let service = TimerService::start(|_, _| {}).expect("the timer thread starts");
    let leaked = service.handle();
    assert!(leaked.arm(Instant::now() + Duration::from_secs(3_600), 1, 1));

    let started = Instant::now();
    service.shutdown();
    let elapsed = started.elapsed();
    assert!(
        elapsed < Duration::from_secs(2),
        "shutdown waited {elapsed:?} with a live handle clone"
    );

    // The clone outlives the thread: arming into it is answered, never a panic.
    assert!(!leaked.arm(Instant::now() + Duration::from_secs(1), 2, 2));
}

#[test]
fn shutdown_is_idempotent_and_a_dropped_service_stops_the_thread() {
    let expired = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let counter = expired.clone();
    let service = TimerService::start(move |_, _| {
        counter.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
    })
    .expect("the timer thread starts");
    let handle = service.handle();
    drop(service);
    // The handle is still valid memory, but the thread is gone: nothing may expire.
    let _ = handle.arm(Instant::now() + Duration::from_millis(20), 1, 1);
    std::thread::sleep(Duration::from_millis(200));
    assert_eq!(expired.load(std::sync::atomic::Ordering::SeqCst), 0);
}

#[test]
fn disarmed_deadline_does_not_fire() {
    let (expired, received) = mpsc::channel();
    let service = TimerService::start(move |connection, token| {
        let _ = expired.send((connection, token));
    })
    .expect("the timer thread starts");
    let handle = service.handle();
    assert!(handle.arm(Instant::now() + Duration::from_millis(40), 7, 1));
    assert!(handle.arm(Instant::now() + Duration::from_millis(60), 7, 2));
    handle.disarm(7, 1);

    let first = received
        .recv_timeout(Duration::from_secs(2))
        .expect("second token fires");
    assert_eq!(first, (7, 2));
    assert!(received.recv_timeout(Duration::from_millis(100)).is_err());
}

#[test]
fn continuous_arm_load_does_not_starve_expired_deadlines() {
    let (expired, received) = mpsc::channel();
    let service = TimerService::start(move |connection, token| {
        let _ = expired.send((connection, token));
    })
    .expect("the timer thread starts");
    let handle = service.handle();
    assert!(handle.arm(Instant::now() + Duration::from_millis(20), 99, 1));

    let stop = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
    let feeder_stop = stop.clone();
    let feeder_handle = handle.clone();
    let feeder = std::thread::spawn(move || {
        let mut token = 10u64;
        while !feeder_stop.load(std::sync::atomic::Ordering::Relaxed) {
            feeder_handle.arm(Instant::now() + Duration::from_secs(30), 1, token);
            token += 1;
            std::thread::sleep(Duration::from_millis(1));
        }
    });

    let outcome = received
        .recv_timeout(Duration::from_secs(2))
        .expect("expired deadline must not be starved by continuous arms");
    stop.store(true, std::sync::atomic::Ordering::Release);
    feeder.join().unwrap();
    assert_eq!(outcome, (99, 1));
}

#[test]
fn watchdog_slot_disarms_prior_token_and_matches_current_token() {
    let (expired, received) = mpsc::channel();
    let service = TimerService::start(move |connection, token| {
        let _ = expired.send((connection, token));
    })
    .expect("timer thread starts");
    let handle = service.handle();

    let mut slot = WatchdogSlot::new();
    let mut next_token = 0u64;
    let first = slot.arm(
        Some(&handle),
        4,
        "io",
        Duration::from_millis(30),
        &mut next_token,
    );
    let second = slot.arm(
        Some(&handle),
        4,
        "discovery",
        Duration::from_millis(60),
        &mut next_token,
    );
    assert_ne!(first, second);
    assert_eq!(slot.take_if_matching(first), None);

    let fired = received
        .recv_timeout(Duration::from_secs(2))
        .expect("only second token should fire");
    assert_eq!(fired, (4, second));
    assert_eq!(slot.take_if_matching(second), Some("discovery"));
    assert_eq!(slot.active(), None);
}

#[test]
fn shutdown_from_an_expiry_on_the_timer_thread_returns() {
    // An expiry whose delivery re-enters disposal calls `shutdown` on the timer thread itself.
    // Joining your own thread would be EDEADLK (a panic in `JoinHandle::join`); the service must
    // only post the sentinel and let the loop exit once the expiry returns.
    let service: std::sync::Arc<std::sync::OnceLock<TimerService>> = Default::default();
    let (done, received) = mpsc::channel();
    let inside = std::sync::Arc::clone(&service);
    let started = TimerService::start(move |_, _| {
        if let Some(service) = inside.get() {
            service.shutdown();
        }
        let _ = done.send(());
    })
    .expect("the timer thread starts");
    let handle = started.handle();
    assert!(service.set(started).is_ok());
    assert!(handle.arm(Instant::now() + Duration::from_millis(10), 1, 1));
    received
        .recv_timeout(Duration::from_secs(5))
        .expect("the expiry ran and shutdown returned");
    // The thread exited on the sentinel: a later arm finds no receiver.
    let deadline = Instant::now() + Duration::from_secs(5);
    while handle.arm(Instant::now() + Duration::from_secs(60), 2, 2) {
        assert!(Instant::now() < deadline, "the timer thread did not stop");
        std::thread::sleep(Duration::from_millis(10));
    }
}

#[test]
fn reentrant_shutdown_from_timer_thread_preserves_join_handle_for_external_shutdown() {
    use std::sync::{
        Arc, Condvar, Mutex, OnceLock,
        atomic::{AtomicBool, Ordering},
    };

    let service: Arc<OnceLock<TimerService>> = Arc::default();
    let expiry_finished = Arc::new(AtomicBool::new(false));
    let gate = Arc::new((Mutex::new(false), Condvar::new()));
    let (entered_tx, entered_rx) = mpsc::channel();

    let inside_service = Arc::clone(&service);
    let inside_finished = Arc::clone(&expiry_finished);
    let inside_gate = Arc::clone(&gate);
    let started = TimerService::start(move |_, _| {
        if let Some(svc) = inside_service.get() {
            svc.shutdown();
        }
        let _ = entered_tx.send(());
        let (lock, cvar) = &*inside_gate;
        let mut released = lock.lock().unwrap();
        while !*released {
            released = cvar.wait(released).unwrap();
        }
        inside_finished.store(true, Ordering::Release);
    })
    .expect("timer thread starts");
    let handle = started.handle();
    assert!(service.set(started).is_ok());
    assert!(handle.arm(Instant::now() + Duration::from_millis(10), 1, 1));

    // Wait until the timer thread has already called `service.shutdown()` inside `expire`.
    entered_rx
        .recv_timeout(Duration::from_secs(2))
        .expect("expiry entered and called re-entrant shutdown");

    // External `shutdown()` must still join until `expire` actually returns.
    let ext_service = Arc::clone(&service);
    let (ext_done_tx, ext_done_rx) = mpsc::channel();
    let external = std::thread::spawn(move || {
        ext_service.get().unwrap().shutdown();
        let _ = ext_done_tx.send(());
    });
    assert!(
        ext_done_rx.recv_timeout(Duration::from_millis(60)).is_err(),
        "external shutdown returned while expiry was still executing on the timer thread"
    );

    {
        let (lock, cvar) = &*gate;
        *lock.lock().unwrap() = true;
        cvar.notify_all();
    }
    ext_done_rx
        .recv_timeout(Duration::from_secs(2))
        .expect("external shutdown completes once expiry finishes");
    external.join().unwrap();
    assert!(expiry_finished.load(Ordering::Acquire));
}

#[test]
fn validate_io_timeout_rejects_zero_and_overflow_and_accepts_bounded_durations() {
    assert!(validate_io_timeout(Duration::ZERO).is_err());
    assert!(validate_io_timeout(Duration::MAX).is_err());
    assert!(validate_io_timeout(MAX_IO_TIMEOUT + Duration::from_millis(1)).is_err());
    assert!(validate_io_timeout(Duration::from_millis(1)).is_ok());
    assert!(validate_io_timeout(MAX_IO_TIMEOUT).is_ok());
}
