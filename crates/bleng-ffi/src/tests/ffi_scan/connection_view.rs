//! Connect/disconnect projection over the same fixture as the scan view: one supervisor, one
//! owner, one fake backend.

use super::*;

fn disconnect(command: u64, connection: u64, events: Vec<BleEvent>) -> EventScenario {
    EventScenario::emit_before_return(
        RecordedCommand::Disconnect(DisconnectCommand {
            command_id: command.into(),
            connection_id: connection.into(),
        }),
        events,
    )
}

const CONNECTION: u64 = 2;

fn disconnected(command: u64, connection: u64) -> BleEvent {
    BleEvent::ConnectionStateChanged {
        command_id: Some(command.into()),
        connection_id: connection.into(),
        result: ConnectionStateResult::Ok {
            state: ConnectionState::Disconnected,
        },
    }
}

/// One observed advertisement's peripheral capability, from the fixture's started supervisor.
async fn begin_peripheral(fixture: &mut Fixture) -> Arc<CentralPeripheral> {
    let scan = Arc::clone(fixture.central())
        .begin_scan(scan_options())
        .expect("scan submission");
    scan.wait_started(WAIT_MS).await.unwrap();
    fixture.source.observed(completed(2)).await;
    let ForeignScanObservation::Advertisement { advertisement } =
        scan.next_observation(WAIT_MS).await.expect("advertisement")
    else {
        panic!("expected advertisement observation");
    };
    advertisement.peripheral
}

#[test]
fn connect_and_disconnect_are_owner_scoped_capabilities_with_typed_receipts() {
    run(|| async {
        let mut fixture = Fixture::new(advertised().into_iter().chain([disconnect(
            4,
            CONNECTION,
            vec![disconnected(4, CONNECTION), completed(4)],
        )]));
        fixture.central().start().await.unwrap();
        let peripheral = begin_peripheral(&mut fixture).await;

        let connect = peripheral
            .begin_connect(false)
            .expect("bounded connect submission");
        // A projected timeout is an input failure and allocates no further command.
        let dispatched = fixture.source.backend.commands().len();
        assert_ffi_failure(
            connect.wait(0).await,
            bleng_core::FailureDomain::Input,
            "invalid_timeout",
        );
        assert_eq!(fixture.source.backend.commands().len(), dispatched);

        let connection = connect
            .wait(WAIT_MS)
            .await
            .expect("owner-bound connection capability");
        assert!(connection.same_connection(Arc::clone(&connection)));

        let disconnect = connection
            .begin_disconnect()
            .expect("bounded disconnect submission");
        assert_ffi_failure(
            disconnect.wait(0).await,
            bleng_core::FailureDomain::Input,
            "invalid_timeout",
        );
        disconnect.wait(WAIT_MS).await.unwrap();
        assert_eq!(
            disconnect.cancel().await,
            Ok(CancelOutcome::AlreadyTerminal),
            "a completed operation must answer with a typed outcome, not a failure"
        );
        assert_ffi_failure(
            disconnect.wait(WAIT_MS).await,
            bleng_core::FailureDomain::Operation,
            "bleng.operation_result_consumed",
        );
        fixture.shutdown().await;
    });
}

#[test]
fn shutdown_leaves_projected_capabilities_closed_instead_of_rebinding() {
    run(|| async {
        let mut fixture = Fixture::new(advertised());
        fixture.central().start().await.unwrap();
        let peripheral = begin_peripheral(&mut fixture).await;
        let connection = peripheral
            .begin_connect(false)
            .expect("connect")
            .wait(WAIT_MS)
            .await
            .expect("connection");
        fixture.shutdown().await;
        assert_ffi_failure(
            peripheral.begin_connect(false),
            bleng_core::FailureDomain::Lifecycle,
            "central.unavailable",
        );
        assert_ffi_failure(
            connection.begin_disconnect(),
            bleng_core::FailureDomain::Lifecycle,
            "central.unavailable",
        );
    });
}
