use bleng_core::{
    ConnectionId, GattCharacteristicId, GattSessionId, NotificationAction, NotificationModeRequest,
    SetNotificationsCommand, SubscriptionId,
};

use super::{BlengActor, CommandRoute, OperationSpec};
use crate::{
    NotificationSubscription, runtime::shared::OperationSubmission, waiter::WaiterSuccess,
};

pub(crate) struct BeginEnableNotifications {
    pub(crate) submission: OperationSubmission<SubscriptionId>,
    pub(crate) connection: ConnectionId,
    pub(crate) session: GattSessionId,
    pub(crate) characteristic: GattCharacteristicId,
    pub(crate) mode: NotificationModeRequest,
}

pub(crate) struct BeginDisableNotifications {
    pub(crate) submission: OperationSubmission,
    pub(crate) connection: ConnectionId,
    pub(crate) session: GattSessionId,
    pub(crate) subscription: SubscriptionId,
}

impl OperationSpec for BeginEnableNotifications {
    type Resource = SubscriptionId;
    type Output = NotificationSubscription;
    type Correlation = (ConnectionId, GattSessionId, GattCharacteristicId);

    fn admission_scope(&self) -> Option<ConnectionId> {
        Some(self.connection)
    }

    fn correlation(&self) -> Self::Correlation {
        (self.connection, self.session, self.characteristic)
    }

    fn decode_success(
        (connection, session, characteristic): Self::Correlation,
        subscription: SubscriptionId,
        success: WaiterSuccess,
    ) -> Option<Self::Output> {
        match success {
            WaiterSuccess::NotificationsEnabled {
                connection_id,
                gatt_session_id,
                subscription_id,
                characteristic_id,
                actual_mode,
            } if connection_id == connection
                && gatt_session_id == session
                && subscription_id == subscription
                && characteristic_id == characteristic =>
            {
                Some(NotificationSubscription {
                    subscription: subscription_id,
                    actual_mode,
                })
            }
            _ => None,
        }
    }

    fn handle_begin(self, actor: &mut BlengActor) {
        actor.admit_operation(self.submission.clone(), |actor| {
            actor.require_initialized()?;
            let peripheral_id = actor.validate_notification_enable(
                self.connection,
                self.session,
                self.characteristic,
            )?;
            let subscription: SubscriptionId = actor.allocate_resource_id()?.into();
            let command_id = actor.register_operation_waiter(
                &self.submission,
                CommandRoute::Connection {
                    connection_id: self.connection,
                },
            )?;
            actor.dispatch_command(
                &self.submission,
                command_id,
                |reservations| {
                    reservations.reserve_notification_enable(
                        peripheral_id,
                        command_id,
                        subscription,
                        self.session,
                        self.characteristic,
                        self.mode,
                    );
                },
                SetNotificationsCommand {
                    command_id,
                    connection_id: self.connection,
                    gatt_session_id: self.session,
                    subscription_id: subscription,
                    characteristic_id: self.characteristic,
                    action: NotificationAction::Enable { mode: self.mode },
                },
            )?;
            Ok(subscription)
        });
    }
}

impl OperationSpec for BeginDisableNotifications {
    type Resource = ();
    type Output = ();
    type Correlation = (ConnectionId, GattSessionId, SubscriptionId);

    fn admission_scope(&self) -> Option<ConnectionId> {
        Some(self.connection)
    }

    fn correlation(&self) -> Self::Correlation {
        (self.connection, self.session, self.subscription)
    }

    fn decode_success(
        (connection, session, subscription): Self::Correlation,
        _resource: (),
        success: WaiterSuccess,
    ) -> Option<()> {
        match success {
            WaiterSuccess::NotificationsDisabled(
                connection_id,
                gatt_session_id,
                subscription_id,
                _,
            ) if connection_id == connection
                && gatt_session_id == session
                && subscription_id == subscription =>
            {
                Some(())
            }
            _ => None,
        }
    }

    fn handle_begin(self, actor: &mut BlengActor) {
        actor.admit_operation(self.submission.clone(), |actor| {
            actor.require_initialized()?;
            let (peripheral_id, characteristic) = actor.validate_notification_disable(
                self.connection,
                self.session,
                self.subscription,
            )?;
            let command_id = actor.register_teardown_waiter(
                &self.submission,
                CommandRoute::Connection {
                    connection_id: self.connection,
                },
                true,
            )?;
            actor.dispatch_command(
                &self.submission,
                command_id,
                |reservations| {
                    reservations.reserve_notification_disable(
                        peripheral_id,
                        command_id,
                        self.subscription,
                    );
                },
                SetNotificationsCommand {
                    command_id,
                    connection_id: self.connection,
                    gatt_session_id: self.session,
                    subscription_id: self.subscription,
                    characteristic_id: characteristic,
                    action: NotificationAction::Disable,
                },
            )
        });
    }
}
