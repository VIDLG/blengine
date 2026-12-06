//! The connection-end lane, driven through the fixture's real single event reader.
//!
//! Every assertion here is about what a central can actually know. An end that this capability did
//! not request is `Unrequested` even when the platform also reported an error, because "the peer
//! dropped it" is not something a central observes directly. A connect failure is not an end: no
//! link was established, and the original connect result already carries that fact.

use super::*;
use crate::CentralConnection;
use bleng_core::ConnectionEndReason;

const CONNECTION: u64 = 2;

fn disconnected(command: Option<u64>, connection: u64) -> BleEvent {
    BleEvent::ConnectionStateChanged {
        command_id: command.map(Into::into),
        connection_id: connection.into(),
        result: ConnectionStateResult::Ok {
            state: ConnectionState::Disconnected,
        },
    }
}

fn link_failure(command: Option<u64>, connection: u64) -> BleEvent {
    BleEvent::ConnectionStateChanged {
        command_id: command.map(Into::into),
        connection_id: connection.into(),
        result: ConnectionStateResult::Err {
            error: BleEventError {
                category: BleErrorCategory::Connection,
                message: "peer closed the link".to_owned(),
                platform_details: None,
            },
        },
    }
}

async fn connection(fixture: &mut Fixture) -> Arc<CentralConnection> {
    let peripheral = {
        let scan = Arc::clone(fixture.central())
            .begin_scan(scan_options())
            .expect("scan submission");
        scan.wait_started(WAIT_MS).await.unwrap();
        fixture.source.observed(completed(2)).await;
        let ForeignScanObservation::Advertisement { advertisement } =
            scan.next_observation(WAIT_MS).await.expect("advertisement")
        else {
            panic!("expected advertisement");
        };
        advertisement.peripheral
    };
    peripheral
        .begin_connect(false)
        .expect("connect submission")
        .wait(WAIT_MS)
        .await
        .expect("connection capability")
}

/// The advertisements of one scan, one per peer, each with its own peripheral identity.
fn advertisement_from(scan: u64, peripheral: u64, marker: u8) -> BleEvent {
    let mut observation = advertisement(scan, marker);
    observation.peripheral_id = peripheral.into();
    BleEvent::AdvertisementObserved {
        advertisement: observation,
    }
}

/// Every peripheral one scan observed, oldest first.
async fn peripherals(fixture: &mut Fixture, expected: usize) -> Vec<Arc<CentralPeripheral>> {
    let scan = Arc::clone(fixture.central())
        .begin_scan(scan_options())
        .expect("scan submission");
    scan.wait_started(WAIT_MS).await.unwrap();
    fixture.source.observed(completed(2)).await;
    let mut observed = Vec::new();
    for _ in 0..expected {
        let ForeignScanObservation::Advertisement { advertisement } =
            scan.next_observation(WAIT_MS).await.expect("advertisement")
        else {
            panic!("expected advertisement");
        };
        observed.push(advertisement.peripheral);
    }
    observed
}

#[test]
fn an_unrequested_end_is_retained_and_never_claims_the_operator_asked() {
    run(|| async {
        let mut fixture = Fixture::new(advertised());
        fixture.central().start().await.unwrap();
        let connection = connection(&mut fixture).await;

        fixture
            .source
            .emit_and_observe(disconnected(None, CONNECTION))
            .await;
        let ended = connection.await_end(WAIT_MS).await.expect("retained end");
        assert_eq!(ended.reason, ConnectionEndReason::Unrequested);
        assert!(ended.failure.is_none(), "{:?}", ended.failure);

        // A retained fact, not a consumable receipt: a second call still reports it.
        let again = connection.await_end(WAIT_MS).await.expect("retained end");
        assert_eq!(again.reason, ended.reason);
        fixture.shutdown().await;
    });
}

#[test]
fn a_platform_reported_link_failure_is_carried_without_becoming_a_request() {
    run(|| async {
        let mut fixture = Fixture::new(advertised());
        fixture.central().start().await.unwrap();
        let connection = connection(&mut fixture).await;

        fixture
            .source
            .emit_and_observe(link_failure(None, CONNECTION))
            .await;
        let ended = connection.await_end(WAIT_MS).await.expect("retained end");
        assert_eq!(ended.reason, ConnectionEndReason::Unrequested);
        let failure = ended.failure.expect("the platform's own report");
        assert_eq!(failure.domain, bleng_core::FailureDomain::Operation);
        assert_eq!(failure.code, "ble.connection");
        assert_eq!(failure.message, "peer closed the link");
        fixture.shutdown().await;
    });
}

#[test]
fn the_operators_own_disconnect_is_the_only_operator_attributed_end() {
    run(|| async {
        let mut fixture =
            Fixture::new(
                advertised()
                    .into_iter()
                    .chain([EventScenario::emit_before_return(
                        RecordedCommand::Disconnect(DisconnectCommand {
                            command_id: 4.into(),
                            connection_id: CONNECTION.into(),
                        }),
                        vec![disconnected(Some(4), CONNECTION), completed(4)],
                    )]),
            );
        fixture.central().start().await.unwrap();
        let connection = connection(&mut fixture).await;

        let disconnect = connection
            .begin_disconnect()
            .expect("disconnect submission");
        disconnect.wait(WAIT_MS).await.unwrap();
        // The result resolves from the actor's waiter; the lane sees the same fact only when the
        // owner's single event reader consumes it, which is what this scene demands next.
        fixture
            .source
            .observed(disconnected(Some(4), CONNECTION))
            .await;

        let ended = connection.await_end(WAIT_MS).await.expect("retained end");
        assert_eq!(ended.reason, ConnectionEndReason::Requested);
        assert!(ended.failure.is_none(), "{:?}", ended.failure);
        fixture.source.observed(completed(4)).await;
        fixture.shutdown().await;
    });
}

#[test]
fn a_connect_failure_is_a_result_and_not_a_link_end() {
    run(|| async {
        let mut fixture = Fixture::new(advertised().into_iter().take(1).chain([connect(
            3,
            CONNECTION,
            17,
            vec![
                BleEvent::ConnectionStateChanged {
                    command_id: Some(3.into()),
                    connection_id: CONNECTION.into(),
                    result: ConnectionStateResult::Err {
                        error: BleEventError {
                            category: BleErrorCategory::Connection,
                            message: "connect timed out".to_owned(),
                            platform_details: None,
                        },
                    },
                },
                completed(3),
            ],
        )]));
        fixture.central().start().await.unwrap();
        let peripheral = {
            let scan = Arc::clone(fixture.central())
                .begin_scan(scan_options())
                .expect("scan submission");
            scan.wait_started(WAIT_MS).await.unwrap();
            fixture.source.observed(completed(2)).await;
            let ForeignScanObservation::Advertisement { advertisement } =
                scan.next_observation(WAIT_MS).await.expect("advertisement")
            else {
                panic!("expected advertisement");
            };
            advertisement.peripheral
        };
        let connect = peripheral.begin_connect(false).expect("connect submission");
        // The connect's own result is the only surface that reports this failure.
        let BlengFfiError::Operation { failure } = connect
            .wait(WAIT_MS)
            .await
            .err()
            .expect("reported connect failure");
        assert_eq!(failure.message, "connect timed out");
        fixture.shutdown().await;
    });
}

#[test]
fn owner_retirement_ends_observation_without_claiming_the_link_is_down() {
    run(|| async {
        let mut fixture = Fixture::new(advertised());
        fixture.central().start().await.unwrap();
        let connection = connection(&mut fixture).await;
        fixture.shutdown().await;

        let ended = connection.await_end(WAIT_MS).await.expect("retained end");
        assert_eq!(ended.reason, ConnectionEndReason::OwnerClosed);
        assert!(ended.failure.is_none(), "{:?}", ended.failure);
        // The owner index is where a retired owner's lanes stay: no re-binding to a later owner.
        assert_eq!(
            connection.await_end(WAIT_MS).await.unwrap().reason,
            ConnectionEndReason::OwnerClosed
        );
    });
}

#[test]
fn two_connections_of_one_owner_end_independently() {
    // The product lane keeps one end lane per connection, so a link ending must not be
    // reported on a sibling — and the sibling must stay usable afterwards.
    run(|| async {
        let mut fixture = Fixture::new([
            start(
                2,
                1,
                vec![
                    started(2, 1),
                    advertisement_from(1, 17, 0),
                    advertisement_from(1, 18, 1),
                    completed(2),
                ],
            ),
            connect(3, 2, 17, vec![connected(3, 2), completed(3)]),
            connect(4, 3, 18, vec![connected(4, 3), completed(4)]),
        ]);
        fixture.central().start().await.unwrap();
        let observed = peripherals(&mut fixture, 2).await;
        let first = observed[0]
            .begin_connect(false)
            .expect("first connect")
            .wait(WAIT_MS)
            .await
            .expect("first connection");
        let second = observed[1]
            .begin_connect(false)
            .expect("second connect")
            .wait(WAIT_MS)
            .await
            .expect("second connection");

        // Only the first peer goes away.
        fixture
            .source
            .emit_and_observe(disconnected(None, CONNECTION))
            .await;
        assert_eq!(
            first.await_end(WAIT_MS).await.unwrap().reason,
            ConnectionEndReason::Unrequested
        );
        // The sibling has nothing to report, and its lane is still open.
        assert_ffi_failure(
            second.await_end(5).await,
            bleng_core::FailureDomain::Observation,
            "bleng.timeout",
        );
        // The engine still admits work on the surviving link.
        assert!(second.begin_read_rssi().is_ok());

        // Its own end arrives independently, and is attributed the same way.
        fixture
            .source
            .emit_and_observe(disconnected(None, CONNECTION + 1))
            .await;
        assert_eq!(
            second.await_end(WAIT_MS).await.unwrap().reason,
            ConnectionEndReason::Unrequested
        );
        fixture.shutdown().await;
    });
}

#[test]
fn another_connections_end_does_not_end_this_lane() {
    run(|| async {
        let mut fixture = Fixture::new(advertised());
        fixture.central().start().await.unwrap();
        let connection = connection(&mut fixture).await;

        fixture
            .source
            .emit_and_observe(disconnected(None, CONNECTION + 7))
            .await;
        // A deadline is the caller's bound, not a fact about the link.
        assert_ffi_failure(
            connection.await_end(5).await,
            bleng_core::FailureDomain::Observation,
            "bleng.timeout",
        );

        fixture
            .source
            .emit_and_observe(disconnected(None, CONNECTION))
            .await;
        assert_eq!(
            connection.await_end(WAIT_MS).await.unwrap().reason,
            ConnectionEndReason::Unrequested
        );
        fixture.shutdown().await;
    });
}
