import BleHubUniFfi

/// Resolves control on the backend queue using the existing operation owners.
///
/// The answer is the canonical `CancelOutcome`, never a thrown "not cancellable": a live connect or
/// discovery and an unknown/retired command are facts about the target, while a real dispatch fault
/// remains a thrown error at the `BleBackend` boundary.
internal enum AppleOperationCancellation {
    enum Decision {
        /// The queued operation was withdrawn; the caller still waits for its own terminal.
        case requested(AppleConnectionCorrelation)
        /// There was nothing to withdraw; the outcome says why.
        case answered(CancelOutcome)
    }

    static func cancel(
        commandId: CommandId,
        connections: AppleConnectionController,
        gatt: AppleGattController,
        io: AppleGattIoController
    ) -> Decision {
        switch io.cancel(commandId: commandId) {
        case .queued(let connection):
            return .requested(connection)
        case .active:
            return .answered(.notCancellable)
        case .notFound:
            if connections.hasPendingConnect(commandId: commandId)
                || gatt.hasPendingDiscovery(commandId: commandId) {
                return .answered(.notCancellable)
            }
            return .answered(.notInFlight)
        }
    }
}
