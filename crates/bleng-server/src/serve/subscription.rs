//! A subscription is owned by the lease before its first value can be forwarded.

use super::*;
use bleng_core::NotificationModeRequest;

impl SessionContext<'_> {
    pub(super) async fn subscribe(
        &self,
        target: Attribute,
        mode: NotificationModeRequest,
    ) -> Result<Control, RequestError> {
        let daemon = self.daemon;
        let owner = self.current.as_str();
        let lease_id = *self.lease_id;
        let (link, session, characteristic) = target.ids();
        let handoff =
            daemon
                .bleng
                .begin_enable_notifications_lane(link, session, characteristic, mode)?;
        let enabled = daemon
            .wait_operation_with_reaper(
                self.slot,
                handoff.operation,
                None,
                OPERATION_TIMEOUT_MS,
                move |daemon, receipt| async move {
                    daemon.reap_subscription(target, receipt.subscription.value);
                },
            )
            .await?;
        let id = enabled.subscription.value;
        let frame = ServerFrame::Subscribed {
            connection: target.connection.to_string(),
            session: target.session.to_string(),
            characteristic: target.characteristic.to_string(),
            subscription: id.to_string(),
            actual_mode: enabled.actual_mode,
        };
        let entry = LeaseSubscription {
            target,
            delivery: Arc::clone(&handoff.delivery),
        };
        match daemon.record_subscription_and_send(owner, lease_id, id, entry, frame) {
            SubscriptionRecord::Recorded(LeaseSend::Sent | LeaseSend::Unavailable) => {
                daemon.spawn_notification_pump(
                    owner.to_owned(),
                    lease_id,
                    target,
                    id,
                    handoff.delivery,
                );
                Ok(Control::Continue)
            }
            SubscriptionRecord::ConnectionClosed => {
                daemon.reap_subscription(target, id);
                Err(format!("connection {} ended while subscribing", target.connection).into())
            }
            SubscriptionRecord::Recorded(LeaseSend::Overflowed) => {
                Ok(daemon.close_overflowed(owner, lease_id))
            }
            SubscriptionRecord::Recorded(LeaseSend::Gone) => {
                daemon.reap_subscription(target, id);
                Ok(Control::Close)
            }
        }
    }

    pub(super) async fn unsubscribe(
        &self,
        connection: &str,
        session: &str,
        subscription: &str,
    ) -> Result<ServerFrame, RequestError> {
        let owner = self.current.as_str();
        let lease_id = *self.lease_id;
        let daemon = self.daemon;
        let id = parse_id("subscription", subscription)?;
        if !daemon.owns_subscription(owner, lease_id, id) {
            return Err(format!("subscription {id} is not owned by this lease").into());
        }
        let link = self.connection(connection)?;
        let session = GattSessionId {
            value: parse_id("session", session)?,
        };
        self.wait(daemon.bleng.begin_disable_notifications(
            link,
            session,
            SubscriptionId { value: id },
        ))
        .await?;
        daemon.drop_subscription(owner, lease_id, id);
        Ok(ServerFrame::Unsubscribed {
            subscription: id.to_string(),
        })
    }
}

impl Daemon {
    fn reap_subscription(self: &Arc<Self>, target: Attribute, id: u64) {
        self.spawn_teardown(Teardown {
            subscriptions: vec![(id, target.connection, target.session)],
            ..Default::default()
        });
    }

    /// Forwards one subscription's values to its owning lease. Values are delivered
    /// only to that lease (a subscription is per-client), unlike scan's fan-out.
    pub(super) fn spawn_notification_pump(
        self: &Arc<Self>,
        owner: String,
        lease_id: u64,
        target: Attribute,
        subscription: u64,
        delivery: Arc<NotificationDelivery>,
    ) {
        let daemon = Arc::clone(self);
        self.spawn_tracked(async move {
            loop {
                match delivery.next_event().await {
                    Ok(NotificationEvent::Value { value }) => {
                        let frame = ServerFrame::Notification {
                            subscription: subscription.to_string(),
                            connection: target.connection.to_string(),
                            session: target.session.to_string(),
                            characteristic: target.characteristic.to_string(),
                            value: base64_encode(&value),
                        };
                        match daemon.send_to_lease(&owner, lease_id, frame) {
                            LeaseSend::Sent | LeaseSend::Unavailable => {}
                            LeaseSend::Overflowed => {
                                daemon
                                    .handle_overflow(vec![(owner.clone(), lease_id)])
                                    .await;
                                return;
                            }
                            LeaseSend::Gone => return,
                        }
                    }
                    Ok(NotificationEvent::Ended(end)) => {
                        daemon.drop_subscription(&owner, lease_id, subscription);
                        let frame = ServerFrame::NotificationEnded {
                            subscription: subscription.to_string(),
                            reason: end.reason,
                        };
                        if matches!(
                            daemon.send_to_lease(&owner, lease_id, frame),
                            LeaseSend::Overflowed
                        ) {
                            daemon
                                .handle_overflow(vec![(owner.clone(), lease_id)])
                                .await;
                        }
                        return;
                    }
                    Err(_) => {
                        // Local delivery failure is not a native disable. Eviction owns cleanup.
                        daemon
                            .handle_overflow(vec![(owner.clone(), lease_id)])
                            .await;
                        return;
                    }
                }
            }
        });
    }
}
