//! `act` runs the mutation under the lock, hands the action a fresh event buffer, and returns the
//! action's own value — with or without a sink attached.

use bleng_core::{BackendEventIngressHandle, BleEvent};

use super::*;

struct State {
    value: u32,
}

impl EventSink for State {
    fn ingress(&self) -> Option<Arc<BackendEventIngressHandle>> {
        // This double has no real ingress; the rule under test is the one that holds when there is
        // nothing to deliver to, plus the buffer and lock discipline around it.
        None
    }
}

fn state() -> State {
    State { value: 0 }
}

fn completed(command: u64) -> BleEvent {
    BleEvent::CommandCompleted {
        command_id: bleng_core::CommandId { value: command },
        error: None,
    }
}

#[test]
fn act_returns_the_actions_value_and_keeps_its_mutations() {
    let shared = Shared::new(state());
    let returned = shared.act(|state, _events| {
        state.value = 7;
        "done"
    });
    assert_eq!(returned, "done");
    assert_eq!(shared.lock().value, 7);
}

#[test]
fn every_act_gets_its_own_event_buffer() {
    let shared = Shared::new(state());
    // An action that leaves an event behind must not hand it to the next action.
    shared.act(|_, events| events.push(completed(1)));
    assert_eq!(shared.act(|_, events| events.len()), 0);
}

#[test]
fn a_panicking_action_does_not_poison_the_next_one() {
    let shared = Arc::new(Shared::new(state()));
    let inside = shared.clone();
    let panicked = std::thread::spawn(move || {
        inside.act(|state, _events| {
            state.value = 1;
            panic!("a simulated callback panics");
        });
    })
    .join();
    assert!(panicked.is_err());
    // The state is still readable and mutable: one bad callback is not a dead backend.
    assert_eq!(shared.lock().value, 1);
    shared.act(|state, _events| state.value = 2);
    assert_eq!(shared.lock().value, 2);
}

#[test]
fn a_mutation_still_collects_its_events_when_there_is_no_sink() {
    let shared = Shared::new(state());
    let produced = shared.act(|_, events| {
        events.push(completed(2));
        events.len()
    });
    assert_eq!(produced, 1);
    deliver(None, Vec::new());
}

#[test]
fn concurrent_and_reentrant_act_preserve_causal_state_lock_order() {
    struct ReentrantSink {
        shared: Arc<Shared<ReentrantState>>,
        delivered: Mutex<Vec<u64>>,
    }
    impl bleng_core::BleEventSink for ReentrantSink {
        fn on_event(&self, event: BleEvent) -> Result<(), bleng_core::EventSinkError> {
            let BleEvent::CommandCompleted { command_id, .. } = event else {
                return Ok(());
            };
            self.delivered.lock().unwrap().push(command_id.value);
            if command_id.value == 1 {
                // Re-enter Shared::act from inside the sink without deadlocking.
                self.shared.act(|state, events| {
                    state.seq += 1;
                    events.push(completed(state.seq));
                });
            }
            Ok(())
        }
    }

    let shared = Arc::new(Shared::new(ReentrantState {
        ingress: None,
        seq: 0,
    }));
    let sink = Arc::new(ReentrantSink {
        shared: shared.clone(),
        delivered: Mutex::new(Vec::new()),
    });
    let gate = bleng_core::BackendGate::new(
        Arc::new(NoopBackend {
            shared: shared.clone(),
        }),
        sink.clone(),
    )
    .unwrap();

    shared.act(|state, events| {
        state.seq += 1;
        events.push(completed(state.seq));
    });

    assert_eq!(*sink.delivered.lock().unwrap(), vec![1, 2]);
    gate.dispose().unwrap();
}

/// Every event an `act` produced is delivered by the time the last `act` returns, however the
/// producers interleave. A drainer that gave up its role after unlocking (instead of under the lock
/// that saw the queue empty) let a concurrent producer see a stale `draining == true` and strand its
/// batch until some unrelated later `act`.
#[test]
fn concurrent_producers_never_strand_a_batch() {
    struct CountingSink {
        delivered: std::sync::atomic::AtomicU64,
    }
    impl bleng_core::BleEventSink for CountingSink {
        fn on_event(&self, _: BleEvent) -> Result<(), bleng_core::EventSinkError> {
            self.delivered
                .fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            std::thread::yield_now();
            Ok(())
        }
    }

    const THREADS: u64 = 8;
    const PER_THREAD: u64 = 2_000;
    let shared = Arc::new(Shared::new(ReentrantState {
        ingress: None,
        seq: 0,
    }));
    let sink = Arc::new(CountingSink {
        delivered: std::sync::atomic::AtomicU64::new(0),
    });
    let gate = bleng_core::BackendGate::new(
        Arc::new(NoopBackend {
            shared: shared.clone(),
        }),
        sink.clone(),
    )
    .unwrap();

    let producers: Vec<_> = (0..THREADS)
        .map(|_| {
            let shared = shared.clone();
            std::thread::spawn(move || {
                for _ in 0..PER_THREAD {
                    shared.act(|state, events| {
                        state.seq += 1;
                        events.push(completed(state.seq));
                    });
                }
            })
        })
        .collect();
    for producer in producers {
        producer.join().unwrap();
    }

    assert_eq!(
        sink.delivered.load(std::sync::atomic::Ordering::SeqCst),
        THREADS * PER_THREAD
    );
    assert!(!shared.delivery_queue.lock().unwrap().draining);
    gate.dispose().unwrap();
}

#[derive(Default)]
struct RecordingSink(Mutex<Vec<u64>>);

impl bleng_core::BleEventSink for RecordingSink {
    fn on_event(&self, event: BleEvent) -> Result<(), bleng_core::EventSinkError> {
        if let BleEvent::CommandCompleted { command_id, .. } = event {
            self.0.lock().unwrap().push(command_id.value);
        }
        Ok(())
    }
}

fn recording_backend() -> (
    Arc<Shared<ReentrantState>>,
    Arc<RecordingSink>,
    Arc<bleng_core::BackendGate>,
) {
    let shared = Arc::new(Shared::new(ReentrantState {
        ingress: None,
        seq: 0,
    }));
    let sink = Arc::new(RecordingSink::default());
    let gate = bleng_core::BackendGate::new(
        Arc::new(NoopBackend {
            shared: Arc::clone(&shared),
        }),
        sink.clone(),
    )
    .unwrap();
    (shared, sink, gate)
}

#[test]
fn empty_deferred_action_cannot_steal_the_drainer_role() {
    let (shared, sink, _gate) = recording_backend();
    let (_, first) = shared.act_deferred(|_, events| events.push(completed(7)));
    drop(shared.act_deferred(|_, _| ()).1);
    shared.act(|_, events| events.push(completed(8)));
    assert!(sink.0.lock().unwrap().is_empty());
    first.flush();
    assert_eq!(*sink.0.lock().unwrap(), [7, 8]);
}

#[test]
fn deferred_batches_need_their_own_release_in_either_order() {
    for reverse in [false, true] {
        let (shared, sink, _gate) = recording_backend();
        let (_, first) = shared.act_deferred(|_, events| events.push(completed(9)));
        let (_, later) = shared.act_deferred(|_, events| events.push(completed(10)));
        shared.act(|_, events| events.push(completed(11)));
        assert!(sink.0.lock().unwrap().is_empty());
        if reverse {
            later.flush();
            assert!(sink.0.lock().unwrap().is_empty());
            first.flush();
        } else {
            first.flush();
            assert_eq!(*sink.0.lock().unwrap(), [9]);
            later.flush();
        }
        assert_eq!(*sink.0.lock().unwrap(), [9, 10, 11]);
    }
}

struct ReentrantState {
    ingress: Option<Arc<BackendEventIngressHandle>>,
    seq: u64,
}
impl EventSink for ReentrantState {
    fn ingress(&self) -> Option<Arc<BackendEventIngressHandle>> {
        self.ingress.clone()
    }
}

struct NoopBackend {
    shared: Arc<Shared<ReentrantState>>,
}
impl bleng_core::BleBackend for NoopBackend {
    fn capabilities(&self) -> Result<bleng_core::BackendCapabilities, bleng_core::BackendError> {
        Ok(bleng_core::BackendCapabilities::new(
            bleng_core::Platform::Test,
        ))
    }
    fn bind_event_ingress(
        &self,
        ingress: Arc<BackendEventIngressHandle>,
    ) -> Result<(), bleng_core::BackendError> {
        self.shared.lock().ingress = Some(ingress);
        Ok(())
    }
    fn dispatch(&self, _: bleng_core::BleCommand) -> Result<(), bleng_core::CommandDispatchError> {
        Ok(())
    }
    fn cancel_operation(
        &self,
        _: bleng_core::CancelOperationRequest,
    ) -> Result<bleng_core::CancelOutcome, bleng_core::CommandDispatchError> {
        Ok(bleng_core::CancelOutcome::NotInFlight)
    }
    fn dispose(&self) -> Result<(), bleng_core::BackendError> {
        self.shared.lock().ingress = None;
        Ok(())
    }
}

#[test]
fn observe_emitted_runs_only_when_ingress_is_present() {
    struct ObservingState {
        ingress: Option<Arc<BackendEventIngressHandle>>,
        observed: CompletedHistory,
    }
    impl EventSink for ObservingState {
        fn ingress(&self) -> Option<Arc<BackendEventIngressHandle>> {
            self.ingress.clone()
        }
        fn observe_emitted(&mut self, events: &[BleEvent]) {
            self.observed.observe_events(events);
        }
    }
    struct ObservingBackend {
        shared: Arc<Shared<ObservingState>>,
    }
    impl bleng_core::BleBackend for ObservingBackend {
        fn capabilities(
            &self,
        ) -> Result<bleng_core::BackendCapabilities, bleng_core::BackendError> {
            Ok(bleng_core::BackendCapabilities::new(
                bleng_core::Platform::Test,
            ))
        }
        fn bind_event_ingress(
            &self,
            ingress: Arc<BackendEventIngressHandle>,
        ) -> Result<(), bleng_core::BackendError> {
            self.shared.lock().ingress = Some(ingress);
            Ok(())
        }
        fn dispatch(
            &self,
            _: bleng_core::BleCommand,
        ) -> Result<(), bleng_core::CommandDispatchError> {
            Ok(())
        }
        fn cancel_operation(
            &self,
            _: bleng_core::CancelOperationRequest,
        ) -> Result<bleng_core::CancelOutcome, bleng_core::CommandDispatchError> {
            Ok(bleng_core::CancelOutcome::NotInFlight)
        }
        fn dispose(&self) -> Result<(), bleng_core::BackendError> {
            self.shared.lock().ingress = None;
            Ok(())
        }
    }
    struct DiscardSink;
    impl bleng_core::BleEventSink for DiscardSink {
        fn on_event(&self, _: BleEvent) -> Result<(), bleng_core::EventSinkError> {
            Ok(())
        }
    }

    let shared = Arc::new(Shared::new(ObservingState {
        ingress: None,
        observed: CompletedHistory::new(),
    }));
    // Without an attached ingress, events are not delivered and must not be recorded as emitted.
    shared.act(|_, events| events.push(completed(10)));
    assert!(!shared.lock().observed.contains(10.into()));

    let gate = bleng_core::BackendGate::new(
        Arc::new(ObservingBackend {
            shared: shared.clone(),
        }),
        Arc::new(DiscardSink),
    )
    .unwrap();
    shared.act(|_, events| events.push(completed(11)));
    assert!(shared.lock().observed.contains(11.into()));
    gate.dispose().unwrap();
}
