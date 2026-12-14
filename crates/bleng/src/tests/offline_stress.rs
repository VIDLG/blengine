//! Offline only. Sample real backend counters and actor records at stable barriers.
use crate::{Bleng, BlengError, CancelOutcome, ResourceScope};
use bleng_backend_in_memory::FakeBackend;
use bleng_core::{BleBackend, CommandId, ConnectionEndReason};
use std::{collections::BTreeMap, sync::Arc, time::Duration};

const OWNERS: usize = 32;
const LINKS: usize = 16;
const HELD: usize = 8;

fn resources(backend: &FakeBackend) -> BTreeMap<String, u64> {
    backend.active_resource_counts().into_iter().collect()
}

#[derive(Default)]
struct Peaks {
    native: BTreeMap<String, u64>,
    actor: [usize; 3],
}

impl Peaks {
    async fn checkpoint(
        &mut self,
        bleng: &Bleng,
        backend: &FakeBackend,
        through: CommandId,
        linked: bool,
        held: usize,
    ) {
        let native = resources(backend);
        assert_eq!(native["callbacks"], 1);
        assert_eq!(native["connections"], u64::from(linked));
        assert_eq!(native["pending_io"], held as u64);
        for (key, count) in native {
            let peak = self.native.entry(key).or_default();
            *peak = (*peak).max(count);
        }
        let live = bleng.owner.live_commands_through(through).await;
        // The connected root retains a route and progress but has no pending waiter.
        let commands = held + usize::from(linked);
        assert_eq!(live, [held, commands, commands], "through {through:?}");
        for (peak, count) in self.actor.iter_mut().zip(live) {
            *peak = (*peak).max(count);
        }
    }
}

async fn cycle(scope: &ResourceScope, peaks: &mut Peaks) {
    let backend = Arc::new(FakeBackend::new());
    let (bleng, _) = scope
        .open(backend.clone(), Duration::from_secs(2))
        .await
        .unwrap();
    let owner = Arc::downgrade(&bleng.owner);
    for round in 0..LINKS {
        let link = bleng.begin_connect_lane(1.into(), false).unwrap();
        let connection = link.operation.wait(2000).await.unwrap();
        let db = bleng
            .begin_discover_gatt(connection)
            .unwrap()
            .wait(2000)
            .await
            .unwrap();
        let attribute = db.services[0].characteristics[0].id;
        let mut reads = Vec::new();
        for n in 1..=HELD {
            backend.hold_next_read();
            reads.push(
                bleng
                    .begin_read_characteristic(connection, db.gatt_session_id, attribute)
                    .unwrap(),
            );
            // Do not arm the next one-shot hold until this dispatch reached the backend.
            tokio::time::timeout(Duration::from_secs(2), async {
                while resources(&backend)["pending_io"] < n as u64 {
                    tokio::task::yield_now().await;
                }
            })
            .await
            .expect("read never entered the backend");
        }
        let last = reads.last().unwrap().command_id();
        peaks.checkpoint(&bleng, &backend, last, true, HELD).await;
        for read in reads.drain(..HELD / 2) {
            assert_eq!(read.cancel().await.unwrap(), CancelOutcome::Requested);
            assert!(matches!(read.wait(2000).await, Err(BlengError::Cancelled)));
        }
        peaks
            .checkpoint(&bleng, &backend, last, true, HELD / 2)
            .await;
        let reason = if round + 1 == LINKS {
            let snapshot = bleng.shutdown().await.unwrap();
            assert_eq!(snapshot, resources(&backend));
            assert_eq!(snapshot.len(), peaks.native.len());
            assert!(snapshot.values().all(|count| *count == 0));
            assert_eq!(bleng.shutdown().await.unwrap(), snapshot);
            for read in reads {
                assert!(matches!(read.wait(2000).await, Err(BlengError::Closed)));
            }
            ConnectionEndReason::OwnerClosed
        } else {
            let disconnect = bleng.begin_disconnect(connection).unwrap();
            disconnect.wait(2000).await.unwrap();
            peaks
                .checkpoint(&bleng, &backend, disconnect.command_id(), false, 0)
                .await;
            ConnectionEndReason::Requested
        };
        assert_eq!(link.lane.next_end().await.unwrap().reason, reason);
        let lane = Arc::downgrade(&link.lane);
        drop(link);
        assert!(lane.upgrade().is_none());
    }
    drop(bleng);
    assert!(owner.upgrade().is_none());
    assert_eq!(Arc::strong_count(&backend), 1);
}

#[test]
#[ignore = "offline lifecycle high-water stress; run explicitly"]
fn offline_stress_owner_link_held_reads_return_to_zero() {
    tokio::runtime::Builder::new_current_thread().enable_time().build().unwrap().block_on(async {
        let scope = ResourceScope::default();
        let mut peaks = Peaks::default();
        for generation in 0..OWNERS {
            tokio::time::timeout(Duration::from_secs(15), cycle(&scope, &mut peaks))
                .await.unwrap_or_else(|_| panic!("owner {generation} stalled"));
        }
        assert_eq!(peaks.actor, [HELD, HELD + 1, HELD + 1]);
        println!("owners={OWNERS} links_per_owner={LINKS} held_per_link={HELD} backend_peaks={:?} actor_peaks(waiters,routes,progress)={:?}", peaks.native, peaks.actor);
    });
}
