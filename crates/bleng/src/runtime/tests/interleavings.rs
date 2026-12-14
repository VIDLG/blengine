//! Enumerate actor-visible orders. Only delivery is scheduled here: real dispatch and
//! cancellation tasks produce their own replies, and the actor owns all BLE state.
use super::{drain, fixture, ready_connection, terminal};
use crate::{
    runtime::{
        BackendPort, BeginRssi, IngressPermits, OperationSpec, OperationSubmission,
        messages::InboxItem, reservations::CancellationStart,
    },
    waiter::{WaiterError, WaiterSender, WaiterSuccess},
};
use bleng_core::{
    BleErrorCategory, BleEvent, BleEventError, CancelOutcome, CommandDispatchError, CommandId,
    ReadRssiCommand,
};
use bleng_testkit::{CancellationPolicy, EventScenario, RecordedCommand, ScenarioBackend};
use std::{sync::Arc, time::Duration};
use tokio::sync::{mpsc, oneshot};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Step {
    Dispatch,
    Cancel,
    Reply,
    Value,
    Terminal,
    Late,
}
use Step::*;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Case {
    Success,
    Failure,
    Rejected,
}

#[path = "gatt_model.rs"]
mod gatt_model;

fn permutations<T: Copy>(steps: &mut [T], at: usize, orders: &mut Vec<Vec<T>>) {
    if at == steps.len() {
        orders.push(steps.to_vec());
        return;
    }
    for i in at..steps.len() {
        steps.swap(at, i);
        permutations(steps, at + 1, orders);
        steps.swap(at, i);
    }
}

// A terminal becomes authoritative only once dispatch is accepted. A later cancel
// is answered locally. Otherwise insert the native reply at every causal position.
fn schedules(case: Case) -> Vec<(Vec<Step>, bool)> {
    let mut steps = vec![Dispatch, Cancel, Late];
    if case != Case::Rejected {
        steps.push(Terminal);
    }
    if case == Case::Success {
        steps.push(Value);
    }
    let mut orders = Vec::new();
    permutations(&mut steps, 0, &mut orders);
    let mut schedules = Vec::new();
    for order in orders {
        let index = |step| order.iter().position(|s| *s == step).unwrap();
        let cancel = index(Cancel);
        let dispatch = index(Dispatch);
        if case == Case::Rejected || cancel > dispatch.max(index(Terminal)) {
            schedules.push((order, false));
            continue;
        }
        for at in cancel.max(dispatch) + 1..=order.len() {
            for accepted in [false, true] {
                let mut trace = order.clone();
                trace.insert(at, Reply);
                schedules.push((trace, accepted));
            }
        }
    }
    schedules
}

fn value(id: CommandId, rssi: i16) -> BleEvent {
    BleEvent::RssiRead {
        command_id: id,
        connection_id: 10.into(),
        rssi,
    }
}

async fn run(case: Case, trace: &[Step], accepted: bool) {
    let (mut actor, mut events, lifecycle) = fixture();
    actor.assume_initialized_for_test();
    ready_connection(&mut actor);
    drain(&mut events);
    let (tx, mut inbox) = mpsc::unbounded_channel();
    actor.inbox_tx = tx.clone();
    let port = Arc::new(BackendPort::new(
        tx,
        IngressPermits::new(16, 16),
        Arc::clone(&lifecycle),
        Arc::clone(&actor.observations),
        Arc::default(),
    ));
    let old = CommandId::from(2);
    let id = CommandId::from(3);
    let command = |command_id| {
        RecordedCommand::ReadRssi(ReadRssiCommand {
            command_id,
            connection_id: 10.into(),
        })
    };
    let rejection = CommandDispatchError::InvalidState {
        detail: "rejected".into(),
    };
    let failure = BleEventError {
        category: BleErrorCategory::Connection,
        message: "read failed".into(),
        platform_details: None,
    };
    let (backend, handle) = ScenarioBackend::scripted_with_cancellation(
        [
            EventScenario::accept(command(old)),
            if case == Case::Rejected {
                EventScenario::reject(command(id), rejection.clone())
            } else {
                EventScenario::accept(command(id))
            },
        ],
        if accepted {
            CancellationPolicy::Accept
        } else {
            CancellationPolicy::Reject
        },
    );
    port.assemble_backend(Arc::new(backend)).unwrap();
    let begin = |actor: &mut super::BlengActor, command_id| {
        let (tx, rx) = WaiterSender::new();
        BeginRssi {
            submission: OperationSubmission::new(command_id, tx, true),
            connection: 10.into(),
        }
        .handle_begin(actor);
        rx
    };
    let mut first = begin(&mut actor, old);
    actor.handle_inbox_item(inbox.recv().await.unwrap()).await;
    actor.handle_ingress_event(value(old, -90));
    actor.handle_ingress_event(terminal(old));
    assert_eq!(
        first.try_recv(),
        Ok(Ok(WaiterSuccess::RssiRead(10.into(), -90)))
    );
    drain(&mut events);

    let mut result = begin(&mut actor, id);
    let mut receipt = None;
    let mut delivered = false;
    let mut published = Vec::new();
    for (i, step) in trace.iter().enumerate() {
        let prefix = &trace[..=i];
        let seen = |step| prefix.contains(&step);
        let context = format!("{case:?} accepted={accepted} {trace:?} through {i}");
        match step {
            Dispatch | Reply => {
                let item = inbox.recv().await.unwrap();
                assert!(matches!(item, InboxItem::Internal(_)), "{context}");
                actor.handle_inbox_item(item).await;
            }
            Cancel => {
                let answer = actor.request_operation_cancellation(id).unwrap();
                if trace.contains(&Reply) || (case == Case::Rejected && !seen(Dispatch)) {
                    let CancellationStart::Pending(rx) = answer else {
                        panic!("{context}")
                    };
                    receipt = Some(rx);
                } else {
                    let expected = if case == Case::Success && !seen(Value) {
                        CancelOutcome::AlreadyTerminal
                    } else {
                        CancelOutcome::NotInFlight
                    };
                    assert!(
                        matches!(answer, CancellationStart::Answered(outcome) if outcome == expected),
                        "{context}"
                    );
                }
            }
            Value => actor.handle_ingress_event(value(id, -42)),
            Terminal => actor.handle_ingress_event(BleEvent::CommandCompleted {
                command_id: id,
                error: (case == Case::Failure).then(|| failure.clone()),
            }),
            Late => {
                actor.handle_ingress_event(value(old, -99));
                actor.handle_ingress_event(terminal(old));
            }
        }
        // Prefix predicates use only input facts, never production progress or waiter state.
        let resolved = seen(Reply) || (case == Case::Rejected && seen(Dispatch));
        if let Some(rx) = &receipt {
            let expected = if case == Case::Rejected {
                CancelOutcome::AlreadyTerminal
            } else if accepted {
                CancelOutcome::Requested
            } else {
                CancelOutcome::NotCancellable
            };
            assert_eq!(*rx.borrow(), resolved.then_some(Ok(expected)), "{context}");
        }
        let pending = seen(Cancel) && trace.contains(&Reply) && !resolved;
        let complete = seen(Dispatch)
            && !pending
            && match case {
                Case::Success => seen(Value) && seen(Terminal),
                Case::Failure => seen(Terminal),
                Case::Rejected => true,
            };
        let cancelled = accepted && seen(Reply);
        let settled = complete || cancelled;
        if !delivered && settled {
            let expected = match case {
                _ if cancelled => Err(WaiterError::Cancelled),
                Case::Success => Ok(WaiterSuccess::RssiRead(10.into(), -42)),
                Case::Failure => Err(WaiterError::Operation(failure.clone())),
                Case::Rejected => Err(WaiterError::DispatchRejected(rejection.clone())),
            };
            assert_eq!(result.try_recv(), Ok(expected), "{context}");
            delivered = true;
        } else if !delivered {
            assert_eq!(
                result.try_recv(),
                Err(oneshot::error::TryRecvError::Empty),
                "{context}"
            );
        }
        assert_eq!(actor.waiters.contains(id), !settled, "{context}");
        assert_eq!(
            actor.reservations.command_completion(id).is_some(),
            !complete,
            "{context}"
        );
        assert_eq!(
            actor.reservations.completion_observer(id).is_some(),
            !complete,
            "{context}"
        );
        assert!(lifecycle.is_open(), "{context}");
        published.extend(
            drain(&mut events)
                .into_iter()
                .filter(|event| event.command_id() == Some(id)),
        );
        if !seen(Dispatch) {
            assert!(published.is_empty(), "{context}");
        }
    }
    // Cancellation cannot retract a value already published before the request.
    let before_cancel = trace.split(|s| *s == Cancel).next().unwrap();
    let visible =
        !accepted || (before_cancel.contains(&Value) && before_cancel.contains(&Dispatch));
    let expected: Vec<_> = trace
        .iter()
        .filter_map(|step| match step {
            Value if visible => Some(value(id, -42)),
            Terminal => Some(BleEvent::CommandCompleted {
                command_id: id,
                error: (case == Case::Failure).then(|| failure.clone()),
            }),
            _ => None,
        })
        .collect();
    assert_eq!(
        published, expected,
        "{case:?} {trace:?} accepted={accepted}"
    );
    assert!(delivered && inbox.is_empty());
    assert_eq!(handle.commands(), [command(old), command(id)]);
    lifecycle.request_close();
    lifecycle.wait_for_cleanup().await.unwrap();
    assert_eq!(handle.dispose_count(), 1);
}

#[test]
fn enumerated_rssi_cancellation_dispatch_and_late_callbacks() {
    tokio::runtime::Builder::new_current_thread()
        .enable_time()
        .build()
        .unwrap()
        .block_on(async {
            for (case, count) in [
                (Case::Success, 400),
                (Case::Failure, 68),
                (Case::Rejected, 6),
            ] {
                let traces = schedules(case);
                assert_eq!(traces.len(), count);
                for (trace, accepted) in traces {
                    tokio::time::timeout(Duration::from_secs(2), run(case, &trace, accepted))
                        .await
                        .unwrap_or_else(|_| {
                            panic!("stalled: {case:?} {trace:?} accepted={accepted}")
                        });
                }
            }
        });
}
