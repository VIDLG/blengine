import BleHubUniFfi
import Foundation
import XCTest
@testable import BleHubApple

final class AppleOperationCancellationTests: XCTestCase {
    func testLiveConnectIsNotCancellableButCompletedOrRetiredConnectIsNotFound() throws {
        for completes in [false, true] {
            let fixture = Fixture()
            let connection = try fixture.begin()
            fixture.assertAnswered(1, .notCancellable)
            fixture.assertAnswered(1, .notCancellable)
            fixture.assertAnswered(999, .notInFlight)
            XCTAssertEqual(fixture.connections.activeCount, 1)
            if completes {
                _ = fixture.connections.didConnect(peripheral: fixture.peripheral)
                fixture.assertAnswered(1, .notInFlight)
            }
            _ = try fixture.connections.beginDisconnect(command: DisconnectCommand(
                commandId: CommandId(value: 2), connectionId: connection.connectionId
            ))
            fixture.assertAnswered(1, completes ? .notInFlight : .notCancellable)
            XCTAssertNotNil(fixture.connections.didDisconnect(peripheral: fixture.peripheral))
            fixture.assertAnswered(1, .notInFlight)
            XCTAssertEqual(fixture.connections.activeCount, 0)
        }
        let failed = Fixture()
        _ = try failed.begin()
        XCTAssertNotNil(failed.connections.didFailToConnect(peripheral: failed.peripheral))
        failed.assertAnswered(1, .notInFlight)
    }

    func testLiveDiscoveryIsNotCancellableUntilCompletionFailureOrRetirement() throws {
        for ending in 0..<3 {
            let fixture = Fixture()
            let connection = try fixture.begin()
            _ = fixture.connections.didConnect(peripheral: fixture.peripheral)
            let command = DiscoverGattCommand(
                commandId: CommandId(value: 3), connectionId: connection.connectionId,
                gattSessionId: GattSessionId(value: 20)
            )
            _ = try fixture.gatt.begin(command: command, connection: connection)
            fixture.assertAnswered(3, .notCancellable)
            fixture.assertAnswered(3, .notCancellable)
            fixture.assertAnswered(1, .notInFlight)
            fixture.assertAnswered(999, .notInFlight)
            XCTAssertTrue(fixture.gatt.hasPendingDiscovery(connection: connection))
            XCTAssertEqual(fixture.gatt.pendingCount, 1)
            XCTAssertEqual(fixture.connections.activeCount, 1)
            switch ending {
            case 0:
                guard case .completed = try fixture.gatt.didDiscoverServices(
                    connection: connection, services: []
                ) else { return XCTFail("discovery did not complete") }
                XCTAssertNotNil(fixture.gatt.activeDatabase(connection: connection))
            case 1:
                XCTAssertEqual(fixture.gatt.failCurrent(connection: connection), command)
            default:
                XCTAssertEqual(fixture.gatt.retire(connection: connection), command)
            }
            fixture.assertAnswered(3, .notInFlight)
            XCTAssertFalse(fixture.gatt.hasPendingDiscovery(connection: connection))
            XCTAssertEqual(fixture.gatt.pendingCount, 0)
            XCTAssertEqual(fixture.connections.activeCount, 1)
        }
    }

    func testQueuedIoStillCancelsAndActiveIoIsRejectedWithoutRemovingHead() throws {
        let fixture = Fixture()
        let connection = try fixture.begin()
        _ = fixture.connections.didConnect(peripheral: fixture.peripheral)
        for id in [UInt64(4), 5] {
            try fixture.io.enqueueRssi(command: ReadRssiCommand(
                commandId: CommandId(value: id), connectionId: connection.connectionId
            ), connection: connection)
        }
        guard case .rssi = try fixture.io.nextAction(
            connection: connection, canSendWriteWithoutResponse: true,
            maximumWriteWithResponse: 512, maximumWriteWithoutResponse: 512
        ) else { return XCTFail("RSSI did not become active") }
        fixture.assertAnswered(4, .notCancellable)
        XCTAssertEqual(fixture.io.pendingCount, 2)
        guard case .requested(let cancelled) = fixture.cancel(5) else {
            return XCTFail("queued RSSI was not cancelled")
        }
        XCTAssertEqual(cancelled, connection)
        XCTAssertEqual(fixture.io.pendingCount, 1)
        fixture.assertAnswered(5, .notInFlight)
        fixture.assertAnswered(999, .notInFlight)
        fixture.assertAnswered(4, .notCancellable)
        XCTAssertEqual(fixture.io.pendingCount, 1)
        XCTAssertEqual(fixture.connections.activeCount, 1)
    }

    private final class Peripheral: ApplePeripheralObject {
        let identifier = UUID()
    }

    private final class Fixture {
        let connections = AppleConnectionController()
        let gatt = AppleGattController()
        let io = AppleGattIoController()
        let peripheral = Peripheral()

        func begin() throws -> AppleConnectionCorrelation {
            try connections.begin(command: ConnectCommand(
                commandId: CommandId(value: 1), connectionId: ConnectionId(value: 10),
                peripheralId: PeripheralId(value: 100), autoConnect: false
            ), peripheral: peripheral)
        }

        func cancel(_ id: UInt64) -> AppleOperationCancellation.Decision {
            AppleOperationCancellation.cancel(
                commandId: CommandId(value: id), connections: connections, gatt: gatt, io: io
            )
        }

        func assertAnswered(
            _ id: UInt64, _ expected: CancelOutcome, file: StaticString = #filePath,
            line: UInt = #line
        ) {
            switch cancel(id) {
            case .answered(let outcome):
                XCTAssertEqual(outcome, expected, "id=\(id)", file: file, line: line)
            case .requested:
                XCTFail("id=\(id) was cancelled; expected \(expected)", file: file, line: line)
            }
        }
    }
}
