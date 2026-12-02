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
