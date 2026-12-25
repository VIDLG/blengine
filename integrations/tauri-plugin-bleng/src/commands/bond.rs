use super::*;

fn bond(
    state: &HostState,
    generation: u64,
    owner_webview: Option<&str>,
    reservation: SubmissionReservation<'_>,
    handoff: BondHandoff,
) -> CommandResult<OperationView> {
    let operation = reservation.commit(Submitted::plain(handoff.operation))?;
    state.put_bond_lane_for_webview(generation, operation, owner_webview, handoff.lane)?;
    Ok(OperationView { operation })
}

pub(crate) async fn begin_bond_for_webview(
    state: &Arc<HostState>,
    owner_webview: Option<&str>,
    connection: String,
    pin: Option<String>,
) -> CommandResult<OperationView> {
    let connection = id_arg(&connection, "connection")?;
    state.ask_permission();
    let (generation, bleng) = state.owner_with_generation()?;
    let reservation = state.reserve_submission_for_webview(&bleng, owner_webview)?;
    let handoff = bleng
        .begin_create_bond_lane(ConnectionId { value: connection }, pin)
        .map_err(Failure::host)?;
    bond(state, generation, owner_webview, reservation, handoff)
}

#[cfg(test)]
pub async fn begin_bond(
    state: State<'_, Arc<HostState>>,
    connection: String,
    pin: Option<String>,
) -> CommandResult<OperationView> {
    begin_bond_for_webview(&state, None, connection, pin).await
}

pub(crate) async fn begin_remove_bond_for_webview(
    state: &Arc<HostState>,
    owner_webview: Option<&str>,
    connection: String,
) -> CommandResult<OperationView> {
    let connection = id_arg(&connection, "connection")?;
    state.ask_permission();
    let (generation, bleng) = state.owner_with_generation()?;
    let reservation = state.reserve_submission_for_webview(&bleng, owner_webview)?;
    let handoff = bleng
        .begin_remove_bond_lane(ConnectionId { value: connection })
        .map_err(Failure::host)?;
    bond(state, generation, owner_webview, reservation, handoff)
}

#[cfg(test)]
pub async fn begin_remove_bond(
    state: State<'_, Arc<HostState>>,
    connection: String,
) -> CommandResult<OperationView> {
    begin_remove_bond_for_webview(&state, None, connection).await
}

/// The next bond progress step.
///
/// Progress is observation only: the terminal receipt stays on [`wait_operation`], so `ended` here
/// never replaces it. A terminal step retires the lane; a lane that ended or failed projects
/// through `bleng::failure` so error category and platform details stay consistent with RN.
pub(crate) async fn bond_next_for_webview(
    state: &Arc<HostState>,
    owner_webview: Option<&str>,
    operation: u64,
    timeout_ms: Option<u64>,
) -> CommandResult<BondProgressView> {
    if state.is_retired() {
        return Err(Failure::shutting_down());
    }
    let lane = state
        .bond_lane_for_webview(operation, owner_webview)
        .ok_or_else(|| {
            Failure::operation(
                "wrong_operation",
                format!("operation {operation} has no bond progress lane"),
            )
        })?;
    let budget = timeout_of(timeout_ms)?;
    let step = match tokio::time::timeout(Duration::from_millis(budget), lane.next_state()).await {
        Err(_) => return Err(Failure::lane_timeout("bond", budget)),
        Ok(Ok(step)) => step,
        Ok(Err(error)) => {
            if !matches!(error, bleng::lanes::RetainedLaneError::Pending) {
                state.retire_bond_lane(operation);
            }
            return Err(bond_progress_failure(error));
        }
    };
    match step {
        BondProgressStep::State { state: bond, ended } => {
            if ended {
                state.retire_bond_lane(operation);
            }
            Ok(BondProgressView::State { state: bond, ended })
        }
        BondProgressStep::End(end) => {
            state.retire_bond_lane(operation);
            match bleng::failure::bond_progress_end_failure(end) {
                Some(failure) => Err(failure),
                None => Ok(BondProgressView::Ended),
            }
        }
        BondProgressStep::Failed(error) => {
            state.retire_bond_lane(operation);
            Err(bleng::failure::ble_failure(
                bleng_core::FailureDomain::Operation,
                "ble",
                error,
            ))
        }
    }
}

#[cfg(test)]
pub async fn bond_next(
    state: State<'_, Arc<HostState>>,
    operation: u64,
    timeout_ms: Option<u64>,
) -> CommandResult<BondProgressView> {
    bond_next_for_webview(&state, None, operation, timeout_ms).await
}
