use std::{
    future::Future,
    pin::{Pin, pin},
    task::{Context, Poll, Waker},
};

use bleng_core::{AdvertisementObservation, ManufacturerData, ScanStopReason, ScanStopResult};

use super::{
    MAX_SCAN_ADVERTISEMENTS, MAX_SCAN_DATA_BYTES, MAX_SCAN_STOP_DATA_BYTES, ScanDelivery,
    ScanDeliveryError, ScanEvent,
};

fn delivery() -> ScanDelivery {
    ScanDelivery::new(41.into())
}

fn started(command_id: u64, scan_id: u64) -> ScanEvent {
    ScanEvent::Started {
        command_id: command_id.into(),
        scan_id: scan_id.into(),
    }
}

fn advertisement(scan_id: u64, marker: u8, bytes: usize) -> ScanEvent {
    ScanEvent::Advertisement {
        advertisement: AdvertisementObservation {
            scan_session_id: scan_id.into(),
            peripheral_id: 17.into(),
            local_name: None,
            advertised_services: vec![],
            manufacturer_data: vec![ManufacturerData {
                company_id: 0x004c,
                payload: vec![marker; bytes],
            }],
            service_data: vec![],
            rssi: Some(-127),
            connectable: Some(false),
        },
    }
}

fn stopped(scan_id: u64) -> ScanEvent {
    ScanEvent::Stopped {
        scan_id: scan_id.into(),
        result: ScanStopResult::Ok {
            reason: ScanStopReason::Requested {
                command_id: 42.into(),
            },
        },
    }
}

fn poll_once<F: Future>(future: Pin<&mut F>) -> Poll<F::Output> {
    future.poll(&mut Context::from_waker(Waker::noop()))
}

fn next_ready(delivery: &ScanDelivery) -> Result<ScanEvent, ScanDeliveryError> {
    let mut next = pin!(delivery.next_event());
    match poll_once(next.as_mut()) {
        Poll::Ready(result) => result,
        Poll::Pending => panic!("expected an immediately available scan event or error"),
    }
}

#[test]
fn bound_and_staged_advertisements_transfer_the_owned_payload() {
    for early in [false, true] {
        let delivery = delivery();
        let event = advertisement(7, 9, 64);
        let ScanEvent::Advertisement {
            advertisement: input,
        } = &event
        else {
            unreachable!()
        };
        let payload = input.manufacturer_data[0].payload.as_ptr();
        if !early {
            delivery.offer(started(41, 7));
        }
        delivery.offer(event);
        if early {
            delivery.offer(started(41, 7));
        }
        let ScanEvent::Advertisement {
            advertisement: output,
        } = next_ready(&delivery).unwrap()
        else {
            panic!("missing advertisement");
        };
        assert_eq!(
            output.manufacturer_data[0].payload.as_ptr(),
            payload,
            "early={early}"
        );
        assert_eq!(output.manufacturer_data[0].payload, [9; 64]);
        assert_eq!(delivery.snapshot().queued_bytes, 0);
    }
}

#[test]
fn start_stages_matching_events_drains_ads_and_retains_stop() {
    let delivery = delivery();
    assert!(!delivery.is_scanning());
    delivery.offer(advertisement(7, 1, 2));
    delivery.offer(advertisement(99, 2, 2));
    delivery.offer(stopped(7));
    delivery.offer(started(41, 7));

    assert!(delivery.observed_scan_id() == Some(7.into()));
    assert!(!delivery.is_scanning(), "already stopped when bound");
    assert!(matches!(
        next_ready(&delivery),
        Ok(ScanEvent::Advertisement { .. })
    ));
    assert!(matches!(
        next_ready(&delivery),
        Ok(ScanEvent::Stopped { .. })
    ));
    assert!(matches!(
        next_ready(&delivery),
        Ok(ScanEvent::Stopped { .. })
    ));
    assert!(delivery.can_replace());
}

#[test]
fn mark_start_failed_latches_start_failed_and_clears_buffer() {
    let delivery = delivery();
    delivery.offer(advertisement(7, 1, 8));
    delivery.mark_start_failed();
    assert_eq!(next_ready(&delivery), Err(ScanDeliveryError::StartFailed));
    assert_eq!(next_ready(&delivery), Err(ScanDeliveryError::StartFailed));
    assert!(delivery.can_replace());
}

#[test]
fn staged_stops_do_not_spend_the_64_advertisement_budget() {
    let delivery = delivery();
    for i in 0..64 {
        delivery.offer(stopped(99));
        delivery.offer(advertisement(7, i, 1));
    }
    assert_eq!(delivery.snapshot().queued_advertisements, 64);
    delivery.offer(started(41, 7));
    assert_eq!(delivery.snapshot().queued_advertisements, 64);
    delivery.offer(advertisement(7, 64, 1));
    assert_eq!(
        next_ready(&delivery),
        Err(ScanDeliveryError::AdvertisementOverflow)
    );
    assert!(!delivery.is_native_ended());
    delivery.offer(stopped(7));
    assert!(delivery.is_native_ended());
    assert_eq!(delivery.snapshot().queued_bytes, 0);
}

#[test]
fn overflow_does_not_allow_slot_replacement_until_detached() {
    let delivery = delivery();
    delivery.offer(started(41, 7));
    for i in 0..MAX_SCAN_ADVERTISEMENTS {
        delivery.offer(advertisement(7, i as u8, 1));
    }
    assert!(!delivery.can_replace());
    delivery.offer(advertisement(7, 255, 1));
    assert_eq!(
        next_ready(&delivery),
        Err(ScanDeliveryError::AdvertisementOverflow)
    );
    assert!(!delivery.can_replace());
    delivery.detach();
    assert!(delivery.can_replace());
    assert_eq!(
        next_ready(&delivery),
        Err(ScanDeliveryError::AdvertisementOverflow)
    );
}

#[test]
fn byte_and_stop_data_budgets_fail_closed() {
    let d1 = delivery();
    d1.offer(started(41, 7));
    d1.offer(advertisement(7, 1, MAX_SCAN_DATA_BYTES + 1));
    assert_eq!(next_ready(&d1), Err(ScanDeliveryError::ByteOverflow));

    let d2 = delivery();
    d2.offer(started(41, 7));
    d2.offer(ScanEvent::Stopped {
        scan_id: 7.into(),
        result: ScanStopResult::Err {
            error: bleng_core::BleEventError {
                category: bleng_core::BleErrorCategory::Internal,
                message: "x".repeat(MAX_SCAN_STOP_DATA_BYTES + 1),
                platform_details: None,
            },
        },
    });
    assert_eq!(next_ready(&d2), Err(ScanDeliveryError::StopDataOverflow));
}

#[test]
fn conflicting_start_fails_closed() {
    let delivery = delivery();
    delivery.offer(started(41, 7));
    delivery.offer(started(41, 8));
    assert_eq!(
        next_ready(&delivery),
        Err(ScanDeliveryError::ConflictingStart)
    );
}

#[test]
fn concurrent_pull_returns_pull_busy() {
    let delivery = delivery();
    let mut first = pin!(delivery.next_event());
    assert!(matches!(poll_once(first.as_mut()), Poll::Pending));
    assert_eq!(next_ready(&delivery), Err(ScanDeliveryError::PullBusy));
}

#[test]
fn pre_bind_overflow_then_pre_bind_stop_then_start_allows_replacement() {
    let delivery = delivery();
    // Overflow while still Pending (before ScanStarted binds the route).
    for i in 0..=MAX_SCAN_ADVERTISEMENTS {
        delivery.offer(advertisement(7, i as u8, 1));
    }
    assert_eq!(
        next_ready(&delivery),
        Err(ScanDeliveryError::AdvertisementOverflow)
    );
    assert!(!delivery.can_replace());

    // ScanStopped arrives while route is still Pending, then ScanStarted binds it.
    delivery.offer(stopped(7));
    assert!(!delivery.can_replace());
    delivery.offer(started(41, 7));

    assert!(
        delivery.can_replace(),
        "binding after pre-bind stop must mark native_ended so replacement is not wedged"
    );
    assert_eq!(
        next_ready(&delivery),
        Err(ScanDeliveryError::AdvertisementOverflow)
    );
}

#[test]
fn mark_start_failed_after_stopped_preserves_buffered_ads_and_stopped_terminal() {
    let delivery = delivery();
    delivery.offer(started(41, 7));
    delivery.offer(advertisement(7, 1, 8));
    delivery.offer(stopped(7));

    // Late start_failed signal must not wipe buffered ads or overwrite Stopped.
    delivery.mark_start_failed();
    assert!(matches!(
        next_ready(&delivery),
        Ok(ScanEvent::Advertisement { .. })
    ));
    assert!(matches!(
        next_ready(&delivery),
        Ok(ScanEvent::Stopped { .. })
    ));
    assert!(delivery.can_replace());
}
