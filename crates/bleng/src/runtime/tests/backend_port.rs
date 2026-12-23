use bleng_core::{
    AdvertisementObservation, BleEvent, CommandId, ConnectionId, GattCharacteristicId,
    GattSessionId, PeripheralId, ScanSessionId, SubscriptionId,
};

use super::*;

fn port(control: usize, data: usize) -> (BackendPort, mpsc::UnboundedReceiver<InboxItem>) {
    let (inbox_tx, inbox_rx) = mpsc::unbounded_channel();
    let port = BackendPort::new(
        inbox_tx,
        IngressPermits::new(control, data),
        Arc::new(RuntimeLifecycle::new()),
        Arc::new(ObservationRouter::new()),
        Arc::new(OnceLock::new()),
    );
    (port, inbox_rx)
}

fn notification_for(connection: u64, subscription: u64) -> BleEvent {
    BleEvent::NotificationReceived {
        connection_id: ConnectionId { value: connection },
        gatt_session_id: GattSessionId { value: 2 },
        subscription_id: SubscriptionId {
            value: subscription,
        },
        characteristic_id: GattCharacteristicId { value: 4 },
        value: vec![0xaa],
    }
}

fn notification() -> BleEvent {
    notification_for(1, 3)
}

fn advertisement() -> BleEvent {
    BleEvent::AdvertisementObserved {
        advertisement: AdvertisementObservation {
            scan_session_id: ScanSessionId { value: 1 },
            peripheral_id: PeripheralId { value: 9 },
            local_name: None,
            advertised_services: Vec::new(),
            manufacturer_data: Vec::new(),
            service_data: Vec::new(),
            rssi: None,
            connectable: None,
        },
    }
}

fn terminal(command: u64) -> BleEvent {
    BleEvent::CommandCompleted {
        command_id: CommandId { value: command },
        error: None,
    }
}

#[test]
fn exhausted_data_budget_drops_data_without_faulting_the_runtime() {
    let (port, _inbox) = port(4, 1);
    assert!(port.on_event(notification()).is_ok());
    assert!(port.on_event(notification()).is_ok());
    assert!(port.on_event(advertisement()).is_ok());
    assert!(port.on_event(advertisement()).is_ok());
    assert!(port.lifecycle.is_open());
    assert!(port.on_event(terminal(1)).is_ok());
    assert_eq!(port.dropped_notifications.load(Ordering::Relaxed), 1);
    assert_eq!(port.dropped_advertisements.load(Ordering::Relaxed), 1);
}

#[test]
fn noisy_scan_advertisements_cannot_starve_notification_subscription() {
    let (port, _inbox) = port(4, 1);
    // Exhaust advertisement ingress completely.
    assert!(port.on_event(advertisement()).is_ok());
    assert!(port.on_event(advertisement()).is_ok());
    assert_eq!(port.dropped_advertisements.load(Ordering::Relaxed), 1);
    // Unrelated notification subscription still has its own untouched budget.
    assert!(port.on_event(notification()).is_ok());
    assert_eq!(port.dropped_notifications.load(Ordering::Relaxed), 0);
}

#[test]
fn flooding_subscription_cannot_starve_sibling_subscription() {
    let (port, mut inbox) = port(4, 1);
    assert!(port.on_event(notification_for(1, 10)).is_ok());
    assert!(port.on_event(notification_for(1, 10)).is_ok());
    assert_eq!(port.dropped_notifications.load(Ordering::Relaxed), 1);
    // Sibling subscription on another link is unaffected.
    assert!(port.on_event(notification_for(2, 20)).is_ok());
    assert_eq!(port.dropped_notifications.load(Ordering::Relaxed), 1);
    // Draining permits releases the per-subscription semaphore cleanly.
    while inbox.try_recv().is_ok() {}
    assert!(port.on_event(notification_for(1, 10)).is_ok());
    assert_eq!(port.dropped_notifications.load(Ordering::Relaxed), 1);
}

#[test]
fn exhausted_control_budget_faults_the_runtime() {
    let (port, _inbox) = port(1, 4);
    assert!(port.on_event(terminal(1)).is_ok());
    assert!(port.on_event(terminal(2)).is_err());
    assert!(!port.lifecycle.is_open());
}
