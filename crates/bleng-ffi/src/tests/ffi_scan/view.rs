use super::*;
use crate::{ForeignScanAdvertisement, ForeignScanEnd, ForeignScanEndReason};

fn begin(fixture: &Fixture) -> Arc<CentralScan> {
    Arc::clone(fixture.central())
        .begin_scan(scan_options())
        .expect("scan submission")
}

fn invalid_timeouts() -> [u32; 3] {
    [0, INVALID_LONG_TIMEOUT_MS, u32::MAX]
}

fn expect_advertisement(
    result: Result<ForeignScanObservation, BlengFfiError>,
) -> ForeignScanAdvertisement {
    match result.expect("expected advertisement observation") {
        ForeignScanObservation::Advertisement { advertisement } => advertisement,
        ForeignScanObservation::Ended { end } => {
            panic!("expected advertisement, got ended: {end:?}")
        }
    }
}

fn expect_ended(result: Result<ForeignScanObservation, BlengFfiError>) -> ForeignScanEnd {
    match result.expect("expected ended observation") {
        ForeignScanObservation::Ended { end } => end,
        ForeignScanObservation::Advertisement { .. } => {
            panic!("expected ended observation, got advertisement")
        }
    }
}

#[test]
fn options_follow_owner_gates_and_invalid_inputs_allocate_no_command_or_delivery() {
    run(|| async {
        let mut fixture = Fixture::new([start(2, 1, vec![started(2, 1), completed(2)])]);
        let mut invalid = scan_options();
        invalid.name_prefix = Some(String::new());
        let result = Arc::clone(fixture.central()).begin_scan(invalid);
        assert_ffi_failure(
            result,
            bleng_core::FailureDomain::Lifecycle,
            "central.unavailable",
        );
        fixture.central().start().await.unwrap();
        for (uuids, prefix, detail) in [
            (
                vec![BluetoothUuid {
                    value: "not-a-uuid".to_owned(),
                }],
                None,
                "service_uuids[0] is not a valid Bluetooth UUID",
            ),
            (vec![], Some(String::new()), "name_prefix must not be empty"),
            (
                vec![],
                Some("é".repeat(125)),
                "name_prefix exceeds 248 UTF-8 bytes",
            ),
        ] {
            let mut invalid = scan_options();
            invalid.service_uuids = uuids;
            invalid.name_prefix = prefix;
            let BlengFfiError::Operation { failure } = Arc::clone(fixture.central())
                .begin_scan(invalid)
                .err()
                .expect("expected projected failure");
            assert_eq!(failure.domain, bleng_core::FailureDomain::Input);
            assert_eq!(failure.code, "invalid_scan_options");
            assert!(failure.message.contains(detail), "{failure:?}");
        }
        assert_eq!(fixture.source.backend.commands().len(), 1);
        let scan = begin(&fixture);
        scan.wait_started(WAIT_MS).await.unwrap();
        fixture.source.observed(completed(2)).await;
        fixture.shutdown().await;
    });
}

#[test]
fn projected_original_slots_bytes_optionals_and_requested_stop_are_preserved() {
    run(|| async {
        let mut ad = advertisement(1, 128);
        ad.local_name = Some("é🦀\0peer".to_owned());
        ad.advertised_services = vec![BluetoothUuid::canonicalize("180d").unwrap()];
        ad.service_data = vec![ServiceData {
            service_uuid: BluetoothUuid::canonicalize("180f").unwrap(),
            payload: vec![0, 255, 128],
        }];
        ad.rssi = None;
        ad.connectable = Some(false);
        let mut fixture = Fixture::new([
            start(
                2,
                1,
                vec![started(2, 1), observed_ad(ad.clone()), completed(2)],
            ),
            successful_stop(3, 1),
        ]);
        fixture.central().start().await.unwrap();
        let scan = begin(&fixture);
        fixture.source.observed(completed(2)).await;
        for timeout in invalid_timeouts() {
            assert_ffi_failure(
                scan.wait_started(timeout).await,
                bleng_core::FailureDomain::Input,
                "invalid_timeout",
            );
            assert_ffi_failure(
                scan.next_observation(timeout).await,
                bleng_core::FailureDomain::Input,
                "invalid_timeout",
            );
            assert_eq!(scan.observation_snapshot().queued_advertisements, 1);
            assert!(!scan.observation_snapshot().pull_pending);
        }
        scan.wait_started(INVALID_LONG_TIMEOUT_MS - 1)
            .await
            .unwrap();
        assert_eq!(
            scan.cancel_start().await,
            Ok(CancelOutcome::AlreadyTerminal),
            "a completed start must answer with a typed outcome"
        );
        let projected = expect_advertisement(scan.next_observation(WAIT_MS).await);
        assert_eq!(projected.local_name, ad.local_name);
        assert_eq!(projected.advertised_services, ad.advertised_services);
        assert_eq!(projected.manufacturer_data, ad.manufacturer_data);
        assert_eq!(projected.service_data, ad.service_data);
        assert_eq!(projected.rssi, None);
        assert_eq!(projected.connectable, Some(false));
        let empty = AdvertisementObservation {
            local_name: None,
            advertised_services: vec![],
            manufacturer_data: vec![],
            service_data: vec![],
            rssi: Some(-127),
            connectable: None,
            ..ad.clone()
        };
        fixture.source.emit_and_observe(observed_ad(empty)).await;
        let same = expect_advertisement(scan.next_observation(WAIT_MS).await);
        assert!(
            projected
                .peripheral
                .same_peripheral(Arc::clone(&same.peripheral))
        );
        assert_eq!(projected.peripheral.key(), same.peripheral.key());
        assert!(!projected.peripheral.key().is_empty());
        assert!(same.local_name.is_none() && same.connectable.is_none());
        assert!(same.manufacturer_data.is_empty() && same.service_data.is_empty());
        assert_eq!(same.rssi, Some(-127));
        let stop = scan.begin_stop().unwrap();
        for timeout in invalid_timeouts() {
            assert_ffi_failure(
                stop.wait(timeout).await,
                bleng_core::FailureDomain::Input,
                "invalid_timeout",
            );
        }
        stop.wait(INVALID_LONG_TIMEOUT_MS - 1).await.unwrap();
        assert_eq!(
            stop.cancel().await,
            Ok(CancelOutcome::AlreadyTerminal),
            "a completed operation must answer with a typed outcome, not a failure"
        );
        assert_ffi_failure(
            stop.wait(WAIT_MS).await,
            bleng_core::FailureDomain::Operation,
            "bleng.operation_result_consumed",
        );
        fixture.source.observed(completed(3)).await;
        let ended = expect_ended(scan.next_observation(WAIT_MS).await);
        assert_eq!(ended.reason, ForeignScanEndReason::Requested);
        assert!(ended.failure.is_none());
        fixture.shutdown().await;
    });
}

#[test]
fn batched_scan_pull_carries_a_burst_in_one_crossing_then_the_end() {
    run(|| async {
        let mut fixture = Fixture::new([
            start(2, 1, vec![started(2, 1), completed(2)]),
            successful_stop(3, 1),
        ]);
        fixture.central().start().await.unwrap();
        let scan = begin(&fixture);
        scan.wait_started(WAIT_MS).await.unwrap();
        fixture.source.observed(completed(2)).await;

        for marker in 1..=4u8 {
            fixture
                .source
                .emit_and_observe(observed_ad(advertisement(1, marker)))
                .await;
        }
        for timeout in invalid_timeouts() {
            assert_ffi_failure(
                scan.next_observations(4, timeout).await,
                bleng_core::FailureDomain::Input,
                "invalid_timeout",
            );
            assert_eq!(scan.observation_snapshot().queued_advertisements, 4);
        }

        let first = scan.next_observations(3, WAIT_MS).await.unwrap();
        assert!(first.ended.is_none());
        assert_eq!(first.advertisements.len(), 3);
        let markers: Vec<u8> = first
            .advertisements
            .iter()
            .map(|ad| ad.manufacturer_data[0].payload[0])
            .collect();
        assert_eq!(markers, vec![1, 2, 3]);

        let stop = scan.begin_stop().unwrap();
        stop.wait(WAIT_MS).await.unwrap();
        fixture.source.observed(completed(3)).await;

        // A zero budget clamps to 1 item: returns the remaining advertisement without the end.
        let rest = scan.next_observations(0, WAIT_MS).await.unwrap();
        assert_eq!(rest.advertisements.len(), 1);
        assert_eq!(rest.advertisements[0].manufacturer_data[0].payload[0], 4);
        assert!(rest.ended.is_none());

        let end = scan.next_observations(64, WAIT_MS).await.unwrap();
        assert!(end.advertisements.is_empty());
        let ended = end.ended.expect("requested stop end");
        assert_eq!(ended.reason, ForeignScanEndReason::Requested);
        assert!(ended.failure.is_none());
        fixture.shutdown().await;
    });
}

#[test]
fn projected_start_failure_is_not_timeout_and_releases_only_its_delivery() {
    run(|| async {
        let error = BleEventError {
            category: BleErrorCategory::Backend,
            message: "real native failure é\0".to_owned(),
            platform_details: None,
        };
        let failed = BleEvent::CommandCompleted {
            command_id: 2.into(),
            error: Some(error.clone()),
        };
        let mut fixture = Fixture::new([
            start(2, 1, vec![adapter_ready()]),
            start(3, 2, vec![started(3, 2), completed(3)]),
        ]);
        fixture.central().start().await.unwrap();
        let scan = begin(&fixture);
        fixture.source.observed(adapter_ready()).await;
        let pending = scan.next_observation(PENDING_PULL_MS);
        tokio::pin!(pending);
        poll_pending(pending.as_mut()).await;
        await_pull_pending(&scan).await;
        fixture.source.emit_and_observe(failed).await;
        let BlengFfiError::Operation { failure } = scan.wait_started(WAIT_MS).await.unwrap_err();
        assert_eq!(failure.code, "bleng.operation.backend");
        assert_eq!(failure.message, error.message);
        assert_ffi_failure(
            pending.await,
            bleng_core::FailureDomain::Delivery,
            "delivery.start_failed",
        );
        let next = begin(&fixture);
        next.wait_started(WAIT_MS).await.unwrap();
        fixture.source.observed(completed(3)).await;
        fixture.shutdown().await;
    });
    run(|| async {
        let mut fixture = Fixture::new([start(2, 1, vec![adapter_ready()])]);
        fixture.central().start().await.unwrap();
        let scan = begin(&fixture);
        fixture.source.observed(adapter_ready()).await;
        assert_ffi_failure(
            scan.wait_started(1).await,
            bleng_core::FailureDomain::Operation,
            "bleng.timeout",
        );
        let result = Arc::clone(fixture.central()).begin_scan(scan_options());
        assert_ffi_failure(result, bleng_core::FailureDomain::Delivery, "delivery.busy");
        assert_ffi_failure(
            scan.next_observation(1).await,
            bleng_core::FailureDomain::Observation,
            "bleng.timeout",
        );
        assert_eq!(
            scan.cancel_start().await,
            Ok(CancelOutcome::NotCancellable),
            "a non-cancellable start must answer with a typed outcome"
        );
        fixture.shutdown().await;
    });
}

#[test]
fn failed_and_suspended_native_ends_and_owner_retirement_are_distinct() {
    run(|| async {
        let mut fixture = Fixture::new([start(2, 1, vec![started(2, 1), completed(2)])]);
        fixture.central().start().await.unwrap();
        let scan = begin(&fixture);
        scan.wait_started(WAIT_MS).await.unwrap();
        fixture.source.observed(completed(2)).await;
        let error = BleEventError {
            category: BleErrorCategory::Permission,
            message: "native stop failure".to_owned(),
            platform_details: Some(Box::new(bleng_core::PlatformErrorDetails {
                platform: bleng_core::Platform::Apple,
                code: Some("42".to_owned()),
                name: Some("SDKError".to_owned()),
                message: Some("native SDK details".to_owned()),
                status: Some(42),
                att_code: None,
            })),
        };
        fixture
            .source
            .emit_and_observe(BleEvent::ScanStopped {
                scan_id: 1.into(),
                result: ScanStopResult::Err {
                    error: error.clone(),
                },
            })
            .await;
        let end = expect_ended(scan.next_observation(WAIT_MS).await);
        assert_eq!(end.reason, ForeignScanEndReason::Failed);
        let failure = end.failure.unwrap();
        assert_eq!(failure.domain, bleng_core::FailureDomain::Operation);
        assert_eq!(failure.code, "ble.permission");
        assert_eq!(failure.message, error.message);
        assert_eq!(
            failure.platform_details.as_ref(),
            error.platform_details.as_deref()
        );
        fixture.shutdown().await;
        let end = expect_ended(scan.next_observation(WAIT_MS).await);
        assert_eq!(end.reason, ForeignScanEndReason::OwnerClosed);
        assert!(end.failure.is_none());
        assert_eq!(fixture.source.backend.commands().len(), 2);
    });
    run(|| async {
        let mut fixture = Fixture::new([start(2, 1, vec![started(2, 1), completed(2)])]);
        fixture.central().start().await.unwrap();
        let scan = begin(&fixture);
        scan.wait_started(WAIT_MS).await.unwrap();
        fixture.source.observed(completed(2)).await;
        fixture
            .source
            .emit_and_observe(BleEvent::ScanStopped {
                scan_id: 1.into(),
                result: ScanStopResult::Ok {
                    reason: ScanStopReason::SystemSuspended,
                },
            })
            .await;
        let end = expect_ended(scan.next_observation(WAIT_MS).await);
        assert_eq!(end.reason, ForeignScanEndReason::SystemSuspended);
        assert!(end.failure.is_none());
        fixture.shutdown().await;
    });
}

#[test]
fn projected_first_overflow_survives_detach_and_owner_close() {
    run(|| async {
        let mut fixture = Fixture::new([start(2, 1, vec![started(2, 1), completed(2)])]);
        fixture.central().start().await.unwrap();
        let scan = begin(&fixture);
        scan.wait_started(WAIT_MS).await.unwrap();
        fixture.source.observed(completed(2)).await;
        for marker in 0..=bleng::lanes::MAX_SCAN_ADVERTISEMENTS {
            fixture
                .source
                .emit_and_observe(observed_ad(advertisement(1, marker as u8)))
                .await;
        }
        scan.detach();
        fixture.shutdown().await;
        let end = expect_ended(scan.next_observation(WAIT_MS).await);
        assert_eq!(end.reason, ForeignScanEndReason::Overflow);
    });
}

#[test]
fn retained_opaque_is_owner_scoped_and_keeps_no_central_or_native_owner_alive() {
    run(|| async {
        let mut peripherals = vec![];
        for _ in [1, 2] {
            let (mut source, backend) = Source::new([start(
                2,
                1,
                vec![
                    started(2, 1),
                    observed_ad(advertisement(1, 0)),
                    completed(2),
                ],
            )]);
            let central = Central::from_backend(Arc::new(backend));
            central.start().await.unwrap();
            let scan = Arc::clone(&central).begin_scan(scan_options()).unwrap();
            scan.wait_started(WAIT_MS).await.unwrap();
            source.observed(completed(2)).await;
            let ad = expect_advertisement(scan.next_observation(WAIT_MS).await);
            peripherals.push(ad.peripheral);
            let weak = Arc::downgrade(&central);
            drop(central);
            assert!(weak.upgrade().is_none());
            while source.backend.dispose_count() == 0 {
                tokio::task::yield_now().await;
                thread::sleep(Duration::from_millis(2));
            }
            source.assert_retired();
            let end = expect_ended(scan.next_observation(WAIT_MS).await);
            assert_eq!(end.reason, ForeignScanEndReason::OwnerClosed);
        }
        assert!(!peripherals[0].same_peripheral(Arc::clone(&peripherals[1])));
        let weak = Arc::downgrade(&peripherals[0]);
        drop(peripherals);
        assert!(
            weak.upgrade().is_none(),
            "there must be no permanent peripheral cache"
        );
    });
}

#[test]
fn projected_pull_uses_the_one_existing_reader_and_invalid_timeout_cannot_steal_it() {
    run(|| async {
        let mut fixture = Fixture::new([start(2, 1, vec![started(2, 1), completed(2)])]);
        fixture.central().start().await.unwrap();
        let scan = begin(&fixture);
        scan.wait_started(WAIT_MS).await.unwrap();
        fixture.source.observed(completed(2)).await;
        let mut pending = Box::pin(scan.next_observation(PENDING_PULL_MS));
        poll_pending(pending.as_mut()).await;
        await_pull_pending(&scan).await;
        for timeout in invalid_timeouts() {
            assert_ffi_failure(
                scan.next_observation(timeout).await,
                bleng_core::FailureDomain::Input,
                "invalid_timeout",
            );
            assert!(scan.observation_snapshot().pull_pending);
        }
        assert_ffi_failure(
            scan.next_observation(WAIT_MS).await,
            bleng_core::FailureDomain::Delivery,
            "delivery.pull_busy",
        );
        assert_ffi_failure(
            scan.next_observations(4, WAIT_MS).await,
            bleng_core::FailureDomain::Delivery,
            "delivery.pull_busy",
        );
        fixture
            .source
            .emit_and_observe(observed_ad(advertisement(1, 99)))
            .await;
        let _ = expect_advertisement(pending.await);
        assert_empty(&scan);
        fixture.shutdown().await;
    });
}

#[test]
fn projected_options_dispatch_only_the_canonical_scan_predicate() {
    run(|| async {
        let canonical = ScanOptions {
            android: None,
            service_uuids: vec![BluetoothUuid::canonicalize("180d").unwrap()],
            name_prefix: Some("é🦀".to_owned()),
            exact_name: None,
            company_id: Some(u16::MAX),
            min_rssi: None,
            manufacturer_data: None,
            allow_duplicates: true,
        };
        let mut fixture = Fixture::new([EventScenario::emit_before_return(
            RecordedCommand::StartScan(StartScanCommand {
                command_id: 2.into(),
                scan_session_id: 1.into(),
                options: canonical,
            }),
            vec![started(2, 1), completed(2)],
        )]);
        fixture.central().start().await.unwrap();
        let scan = Arc::clone(fixture.central())
            .begin_scan(ScanOptions {
                android: None,
                service_uuids: vec![BluetoothUuid {
                    value: "180d".to_owned(),
                }],
                name_prefix: Some("é🦀".to_owned()),
                exact_name: None,
                company_id: Some(u16::MAX),
                min_rssi: None,
                manufacturer_data: None,
                allow_duplicates: true,
            })
            .unwrap();
        scan.wait_started(WAIT_MS).await.unwrap();
        fixture.source.observed(completed(2)).await;
        fixture.shutdown().await;
    });
}

#[test]
fn adopt_parses_an_owner_scoped_key_and_rejects_anything_else() {
    run(|| async {
        let fixture = Fixture::new([]);
        // Unstarted central rejects adopt_peripheral consistently with other submissions.
        assert_ffi_failure(
            Arc::clone(fixture.central()).adopt_peripheral("42".to_owned()),
            bleng_core::FailureDomain::Lifecycle,
            "central.unavailable",
        );

        fixture.central().start().await.unwrap();
        for (input, expected) in [("0", "0"), ("42", "42")] {
            let adopted = Arc::clone(fixture.central())
                .adopt_peripheral(input.to_owned())
                .expect("valid peripheral key");
            assert_eq!(adopted.key(), expected);
        }

        for invalid in ["", "nope", "+1", "01", "00", " 42", "42 "] {
            let rejected = Arc::clone(fixture.central()).adopt_peripheral(invalid.to_owned());
            assert_ffi_failure(
                rejected,
                bleng_core::FailureDomain::Input,
                "invalid_peripheral_key",
            );
        }

        fixture.shutdown().await;
        assert_ffi_failure(
            Arc::clone(fixture.central()).adopt_peripheral("42".to_owned()),
            bleng_core::FailureDomain::Lifecycle,
            "central.unavailable",
        );
    });
}

#[test]
fn adopt_platform_and_query_devices_validate_inputs_synchronously() {
    run(|| async {
        let fixture = Fixture::new([]);
        fixture.central().start().await.unwrap();

        for blank in ["", "   ", "\t\n"] {
            let rejected = Arc::clone(fixture.central()).begin_adopt_platform(blank.to_owned());
            assert_ffi_failure(
                rejected,
                bleng_core::FailureDomain::Input,
                "invalid_platform_id",
            );
        }

        for invalid in ["", "not-a-uuid", "123", "zzzz"] {
            let rejected = fixture.central().begin_query_devices(
                bleng_core::DeviceQueryKind::Connected,
                vec![bleng_core::BluetoothUuid {
                    value: invalid.to_owned(),
                }],
            );
            assert_ffi_failure(rejected, bleng_core::FailureDomain::Input, "invalid_id");
        }

        let too_many: Vec<_> = (0..=bleng_core::MAX_SERVICE_UUIDS)
            .map(|_| bleng_core::BluetoothUuid {
                value: "0000180d-0000-1000-8000-00805f9b34fb".to_owned(),
            })
            .collect();
        let rejected = fixture
            .central()
            .begin_query_devices(bleng_core::DeviceQueryKind::Connected, too_many);
        assert_ffi_failure(rejected, bleng_core::FailureDomain::Input, "invalid_id");

        fixture.shutdown().await;
    });
}
