//! Actor boundary models: inputs are callbacks and control replies, observations are
//! waiter results, real lane pulls, and admission of subsequent work.
use super::super::{
    BlengActor, ResultReceiver, cancel, control, fixture, ready_connection, terminal,
};
use super::{Case, permutations};
use crate::{
    lanes::GattSessionValidity,
    runtime::{CommandRoute, reservations::GattAccess},
    waiter::{WaiterError, WaiterSuccess},
};
use bleng_core::{
    BleErrorCategory, BleEvent, BleEventError, CommandDispatchError, CommandId, GattDatabase,
};
use tokio::sync::oneshot::error::TryRecvError;

#[path = "multi_link_model.rs"]
mod multi_link_model;
#[path = "subscription_model.rs"]
mod subscription_model;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Input {
    Dispatch,
    Domain,
    Terminal,
    Invalidate,
    Late,
    Reply,
}
use Input::*;

fn orders(mut inputs: Vec<Input>) -> Vec<Vec<Input>> {
    let mut traces = Vec::new();
    permutations(&mut inputs, 0, &mut traces);
    traces
}

fn database(session: u64) -> GattDatabase {
    let mut db = bleng_testkit::duplicate_gatt_database_fixture();
    db.connection_id = 10.into();
    db.gatt_session_id = session.into();
    db.services[0].characteristics[0].id = 40.into();
    db
}

fn invalidated(session: u64) -> BleEvent {
    BleEvent::GattInvalidated {
        connection_id: 10.into(),
        gatt_session_id: session.into(),
    }
}

fn discovered(id: CommandId, session: u64) -> BleEvent {
    BleEvent::GattDiscovered {
        command_id: id,
        database: database(session),
    }
}

fn reserve_discovery(
    actor: &mut BlengActor,
    session: u64,
) -> (CommandId, ResultReceiver, GattSessionValidity) {
    assert_eq!(actor.validate_gatt_discovery(10.into()), Ok(20.into()));
    let (id, rx) = actor
        .register_waiter(CommandRoute::Connection {
            connection_id: 10.into(),
        })
        .unwrap();
    let (validity, guard) = GattSessionValidity::pair();
    actor
        .reservations
        .reserve_gatt_discovery(20.into(), id, session.into(), Some(guard));
    actor.reservations.attach_completion_observer(id);
    (id, rx, validity)
}

fn ready_gatt(actor: &mut BlengActor) -> (CommandId, GattSessionValidity) {
    ready_connection(actor);
    let (id, mut rx, validity) = reserve_discovery(actor, 30);
    actor.handle_dispatch_result(id, Ok(()));
    actor.handle_ingress_event(discovered(id, 30));
    actor.handle_ingress_event(terminal(id));
    assert_eq!(
        rx.try_recv(),
        Ok(Ok(WaiterSuccess::GattDiscovered(database(30))))
    );
    assert!(!validity.is_invalidated());
    (id, validity)
}

fn assert_session(
    actor: &BlengActor,
    session: u64,
    validity: GattSessionValidity,
    usable: bool,
    trace: &[Input],
) {
    assert_eq!(
        !validity.is_invalidated(),
        usable,
        "retained validity of session {session} {trace:?}"
    );
    assert_access(actor, session, usable, trace);
}

fn assert_access(actor: &BlengActor, session: u64, usable: bool, trace: &[Input]) {
    let expected = if usable {
        Ok(20.into())
    } else {
        Err(WaiterError::GattNotReady)
    };
    assert_eq!(
        actor.validate_gatt_access(
            10.into(),
            session.into(),
            40.into(),
            GattAccess::Read(bleng_core::ValueCallbackMode::Exclusive)
        ),
        expected,
        "session={session} {trace:?}"
    );
}

fn failure() -> BleEventError {
    BleEventError {
        category: BleErrorCategory::Gatt,
        message: "GATT failed".into(),
        platform_details: None,
    }
}

#[test]
fn enumerated_rediscovery_preserves_only_the_last_valid_session() {
    let mut count = 0;
    for case in [Case::Success, Case::Failure, Case::Rejected] {
        for invalidate_old in [false, true] {
            let mut inputs = vec![Dispatch, Late];
            if invalidate_old {
                inputs.push(Invalidate);
            }
            if case != Case::Rejected {
                inputs.extend([Domain, Terminal]);
            }
            for trace in orders(inputs) {
                count += 1;
                let (mut actor, _events, lifecycle) = fixture();
                let (old, prior) = ready_gatt(&mut actor);
                let (id, mut rx, candidate) = reserve_discovery(&mut actor, 31);
                let rejected = CommandDispatchError::InvalidState {
                    detail: "rejected".into(),
                };
                let mut delivered = false;
                for (i, input) in trace.iter().enumerate() {
                    match input {
                        Dispatch => actor.handle_dispatch_result(
                            id,
                            if case == Case::Rejected {
                                Err(rejected.clone())
                            } else {
                                Ok(())
                            },
                        ),
                        Domain => actor.handle_ingress_event(discovered(id, 31)),
                        Terminal => actor.handle_ingress_event(BleEvent::CommandCompleted {
                            command_id: id,
                            error: (case == Case::Failure).then(failure),
                        }),
                        Invalidate => actor.handle_ingress_event(invalidated(30)),
                        Late => {
                            actor.handle_ingress_event(discovered(old, 30));
                            actor.handle_ingress_event(terminal(old));
                        }
                        Reply => unreachable!(),
                    }
                    let prefix = &trace[..=i];
                    let done = prefix.contains(&Dispatch)
                        && match case {
                            Case::Success => prefix.contains(&Domain) && prefix.contains(&Terminal),
                            Case::Failure => prefix.contains(&Terminal),
                            Case::Rejected => true,
                        };
                    assert_eq!(actor.waiters.contains(id), !done, "{case:?} {prefix:?}");
                    assert_eq!(actor.reservations.completion_observer(id).is_some(), !done);
                    if !done {
                        assert_eq!(rx.try_recv(), Err(TryRecvError::Empty));
                    } else if !delivered {
                        let expected = match case {
                            Case::Success => Ok(WaiterSuccess::GattDiscovered(database(31))),
                            Case::Failure => Err(WaiterError::Operation(failure())),
                            Case::Rejected => Err(WaiterError::DispatchRejected(rejected.clone())),
                        };
                        assert_eq!(rx.try_recv(), Ok(expected), "{case:?} {prefix:?}");
                        delivered = true;
                    }
                }
                assert!(delivered && lifecycle.is_open());
                assert_session(
                    &actor,
                    30,
                    prior,
                    case != Case::Success && !invalidate_old,
                    &trace,
                );
                assert_session(&actor, 31, candidate, case == Case::Success, &trace);
            }
        }
    }
    assert_eq!(count, 296);
}

#[test]
fn enumerated_gatt_invalidation_during_pending_cancel_never_resurrects_the_draft() {
    let mut count = 0;
    for trace in orders(vec![Domain, Terminal, Invalidate, Reply, Late]) {
        // Only a committed native session can be invalidated. The engine may still
        // be holding both pieces of evidence pending an AlreadyTerminal receipt.
        let before = trace.split(|s| *s == Invalidate).next().unwrap();
        if !before.contains(&Domain) || !before.contains(&Terminal) {
            continue;
        }
        count += 1;
        let (mut actor, _events, lifecycle) = fixture();
        let (old, prior) = ready_gatt(&mut actor);
        let (id, mut rx, candidate) = reserve_discovery(&mut actor, 31);
        actor.handle_dispatch_result(id, Ok(()));
        let receipt = cancel(&mut actor, id);
        for (i, input) in trace.iter().enumerate() {
            match input {
                Domain => actor.handle_ingress_event(discovered(id, 31)),
                Terminal => actor.handle_ingress_event(terminal(id)),
                Invalidate => actor.handle_ingress_event(invalidated(31)),
                Reply => actor.handle_cancellation_result(id, control(id, false)),
                Late => actor.handle_ingress_event(discovered(old, 30)),
                Dispatch => unreachable!(),
            }
            let prefix = &trace[..=i];
            let done = [Domain, Terminal, Reply].iter().all(|s| prefix.contains(s));
            assert_eq!(actor.waiters.contains(id), !done, "{prefix:?}");
            assert_eq!(actor.reservations.completion_observer(id).is_some(), !done);
        }
        assert_eq!(*receipt.borrow(), Some(control(id, false)));
        assert_eq!(
            rx.try_recv(),
            Ok(Ok(WaiterSuccess::GattDiscovered(database(31))))
        );
        assert_session(&actor, 30, prior, false, &trace);
        assert_session(&actor, 31, candidate, false, &trace);
        assert_eq!(actor.validate_gatt_discovery(10.into()), Ok(20.into()));
        assert!(lifecycle.is_open());
    }
    assert_eq!(count, 40);
}
