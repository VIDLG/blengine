use super::*;

/// Submits an enable-subscription. The confirmed mode is [`wait_subscription_enabled`]; values and
/// the subscription's end are pulled with [`subscription_next`].
pub(crate) async fn begin_subscription_for_webview(
    state: &Arc<HostState>,
    owner_webview: Option<&str>,
    connection: String,
    session: String,
    characteristic: String,
    mode: NotificationModeRequest,
) -> CommandResult<OperationView> {
    state.ask_permission();
    let connection_id = id_arg(&connection, "connection")?;
    let session_id = id_arg(&session, "session")?;
    let characteristic_id = id_arg(&characteristic, "characteristic")?;
    let bleng = state.owner()?;
    let reservation = state.reserve_submission_for_webview(&bleng, owner_webview)?;
    let handoff = bleng
        .begin_enable_notifications_lane(
            ConnectionId {
                value: connection_id,
            },
            GattSessionId { value: session_id },
            GattCharacteristicId {
                value: characteristic_id,
            },
            mode,
        )
        .map_err(Failure::host)?;
    let operation = reservation.commit(Submitted::EnableSubscription {
        command: handoff.operation,
        delivery: handoff.delivery,
        target: SubscriptionTarget {
            connection: connection_id,
            session: session_id,
            characteristic: characteristic_id,
        },
    })?;
    Ok(OperationView { operation })
}

#[cfg(test)]
pub async fn begin_subscription(
    state: State<'_, Arc<HostState>>,
    connection: String,
    session: String,
    characteristic: String,
    mode: NotificationModeRequest,
) -> CommandResult<OperationView> {
    begin_subscription_for_webview(&state, None, connection, session, characteristic, mode).await
}

/// Consumes an enable-subscription: the platform's mode, plus the lane registered with the
/// submission, so a value the peer sent while this wait was pending is already readable.
pub(crate) async fn wait_subscription_enabled_for_webview(
    state: &Arc<HostState>,
    owner_webview: Option<&str>,
    operation: u64,
    timeout_ms: Option<u64>,
) -> CommandResult<SubscriptionView> {
    if state.is_retired() {
        return Err(Failure::shutting_down());
    }
    let budget = timeout_of(timeout_ms)?;
    let (
        wait_guard,
        SubscriptionEnable {
            command,
            delivery,
            target,
        },
    ) = state.begin_wait_matching_for_webview(
        operation,
        owner_webview,
        "wait_subscription_enabled",
        Submitted::into_enable_subscription,
    )?;
    wait_guard
        .wait_and_install(command, budget, move |state, subscription| {
            let id = subscription.subscription.value;
            let view = subscription.into_view();
            state.install_subscription(
                id,
                SubscriptionEntry {
                    actual_mode: view.actual_mode,
                    delivery,
                    target,
                    detached: false,
                    draining_since: None,
                },
            );
            view
        })
        .await
}

#[cfg(test)]
pub async fn wait_subscription_enabled(
    state: State<'_, Arc<HostState>>,
    operation: u64,
    timeout_ms: Option<u64>,
) -> CommandResult<SubscriptionView> {
    wait_subscription_enabled_for_webview(&state, None, operation, timeout_ms).await
}

pub(crate) fn subscription_pull_failure(
    state: &HostState,
    subscription: u64,
    error: bleng::lanes::NotificationDeliveryError,
) -> Failure {
    use bleng::lanes::NotificationDeliveryError::{Detached, PullBusy};
    if !matches!(error, PullBusy | Detached) {
        // Overflow ends observation, not the remote CCCD. Keep the disable route.
        state.detach_subscription(subscription);
    }
    notification_delivery_failure(error)
}

/// The next item on one subscription's lane: a value or the subscription's end.
#[tauri::command]
pub async fn subscription_next(
    state: State<'_, Arc<HostState>>,
    subscription: String,
    timeout_ms: Option<u64>,
) -> CommandResult<NotificationView> {
    // A successful batch contains at least one item and never exceeds its limit.
    let mut items = subscription_next_batch(state, subscription, Some(1), timeout_ms).await?;
    Ok(items.pop().expect("nonempty subscription batch"))
}

/// Drains up to `max_values` items on one subscription's lane in a single IPC crossing.
#[tauri::command]
pub async fn subscription_next_batch(
    state: State<'_, Arc<HostState>>,
    subscription: String,
    max_values: Option<u32>,
    timeout_ms: Option<u64>,
) -> CommandResult<Vec<NotificationView>> {
    if state.is_retired() {
        return Err(Failure::shutting_down());
    }
    let subscription = id_arg(&subscription, "subscription")?;
    let limit = batch_limit_of(max_values, "maxValues")?;
    let entry = state
        .subscription(subscription)
        .ok_or_else(|| Failure::no_subscription(subscription))?;
    let target = entry.target;
    let budget = timeout_of(timeout_ms)?;
    let events = match tokio::time::timeout(
        Duration::from_millis(budget),
        entry.delivery.next_events(limit),
    )
    .await
    {
        Err(_) => return Err(Failure::lane_timeout("subscription", budget)),
        Ok(Ok(events)) => events,
        Ok(Err(error)) => return Err(subscription_pull_failure(&state, subscription, error)),
    };
    let mut views = Vec::with_capacity(events.len());
    let mut ended = false;
    for event in events {
        match event {
            NotificationEvent::Value { value } => views.push(NotificationView::Value {
                connection: target.connection.to_string(),
                session: target.session.to_string(),
                subscription: subscription.to_string(),
                characteristic: target.characteristic.to_string(),
                value: base64_encode(&value),
            }),
            NotificationEvent::Ended(end) => {
                ended = true;
                if end.reason == bleng_core::NotificationEndReason::GattInvalidated {
                    state.gatt_invalidated(target.connection, target.session);
                }
                views.push(NotificationView::Ended {
                    connection: target.connection.to_string(),
                    session: target.session.to_string(),
                    subscription: subscription.to_string(),
                    reason: end.reason,
                });
            }
        }
    }
    if ended {
        state.retire_subscription(subscription);
    }
    Ok(views)
}

/// Detaches the window's local subscription observation lane without disabling remote CCCD.
#[tauri::command]
pub async fn detach_subscription(
    state: State<'_, Arc<HostState>>,
    subscription: String,
) -> CommandResult<()> {
    let subscription = id_arg(&subscription, "subscription")?;
    state.detach_subscription(subscription);
    Ok(())
}

/// Submits a disable for a subscription this window opened.
pub(crate) async fn begin_disable_subscription_for_webview(
    state: &Arc<HostState>,
    owner_webview: Option<&str>,
    subscription: String,
) -> CommandResult<OperationView> {
    let bleng = state.owner()?;
    let subscription = id_arg(&subscription, "subscription")?;
    let entry = state
        .subscription(subscription)
        .ok_or_else(|| Failure::no_subscription(subscription))?;
    let target = entry.target;
    let reservation = state.reserve_submission_for_webview(&bleng, owner_webview)?;
    let command = match bleng.begin_disable_notifications(
        ConnectionId {
            value: target.connection,
        },
        GattSessionId {
            value: target.session,
        },
        SubscriptionId {
            value: subscription,
        },
    ) {
        Ok(command) => command,
        Err(error) => {
            state.retire_subscription_if_draining(subscription);
            return Err(Failure::host(error));
        }
    };
    let operation = reservation.commit(Submitted::DisableSubscription {
        command,
        subscription,
    })?;
    Ok(OperationView { operation })
}

#[cfg(test)]
pub async fn begin_disable_subscription(
    state: State<'_, Arc<HostState>>,
    subscription: String,
) -> CommandResult<OperationView> {
    begin_disable_subscription_for_webview(&state, None, subscription).await
}
