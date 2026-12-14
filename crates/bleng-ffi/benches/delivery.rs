//! Ingress to Rust FFI views, including scheduling. No radio or foreign runtime.

use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

use bleng_backend_in_memory::FakeBackend;
use bleng_ffi::*;

#[path = "support/allocations.rs"]
mod allocations;

const WAIT: u32 = 2000;
const BURST: usize = 64;
const SAMPLES: usize = 128;

// Capture the actual identities assigned by the engine, not a parallel ID sequence.
#[derive(Default)]
struct Source {
    backend: FakeBackend,
    ingress: OnceLock<Arc<BackendEventIngressHandle>>,
    scan: OnceLock<ScanSessionId>,
    last: Mutex<Option<SetNotificationsCommand>>,
}

impl BleBackend for Source {
    fn capabilities(&self) -> Result<BackendCapabilities, BackendError> {
        self.backend.capabilities()
    }

    fn bind_event_ingress(
        &self,
        ingress: Arc<BackendEventIngressHandle>,
    ) -> Result<(), BackendError> {
        self.backend.bind_event_ingress(Arc::clone(&ingress))?;
        assert!(self.ingress.set(ingress).is_ok());
        Ok(())
    }

    fn dispatch(&self, command: BleCommand) -> Result<(), CommandDispatchError> {
        match &command {
            BleCommand::StartScan(scan) => self.scan.set(scan.scan_session_id).unwrap(),
            BleCommand::SetNotifications(enable) => *self.last.lock().unwrap() = Some(*enable),
            _ => {}
        }
        self.backend.dispatch(command)
    }

    fn cancel_operation(
        &self,
        request: CancelOperationRequest,
    ) -> Result<CancelOutcome, CommandDispatchError> {
        self.backend.cancel_operation(request)
    }

    fn dispose(&self) -> Result<(), BackendError> {
        self.backend.dispose()
    }

    fn active_resource_counts(&self) -> Vec<(String, u64)> {
        self.backend.active_resource_counts()
    }
}

enum Stream {
    Scan(Arc<CentralScan>, ScanSessionId),
    Notify(Arc<CentralNotifications>, SetNotificationsCommand),
}

impl Stream {
    fn event(&self, seq: u8, round: u32) -> BleEvent {
        match self {
            Self::Scan(_, id) => BleEvent::AdvertisementObserved {
                advertisement: AdvertisementObservation {
                    scan_session_id: *id,
                    peripheral_id: 1.into(),
                    local_name: Some("BenchPeripheral".into()),
                    advertised_services: vec![BluetoothUuid::canonicalize("fff0").unwrap()],
                    manufacturer_data: vec![ManufacturerData {
                        company_id: 76,
                        payload: payload(seq, round, id.value, 64),
                    }],
                    service_data: vec![ServiceData {
                        service_uuid: BluetoothUuid::canonicalize("fff1").unwrap(),
                        payload: vec![seq; 32],
                    }],
                    rssi: Some(-50),
                    connectable: Some(true),
                },
            },
            Self::Notify(_, target) => BleEvent::NotificationReceived {
                connection_id: target.connection_id,
                gatt_session_id: target.gatt_session_id,
                subscription_id: target.subscription_id,
                characteristic_id: target.characteristic_id,
                value: payload(seq, round, target.subscription_id.value, 244),
            },
        }
    }

    async fn pull(&self, max: u32, offset: usize, round: u32) -> usize {
        match self {
            Self::Scan(scan, id) => {
                let batch = scan.next_observations(max, WAIT).await.unwrap();
                assert!(batch.ended.is_none());
                for (i, item) in batch.advertisements.iter().enumerate() {
                    check(
                        &item.manufacturer_data[0].payload,
                        offset + i,
                        round,
                        id.value,
                    );
                }
                batch.advertisements.len()
            }
            Self::Notify(lane, target) => {
                let batch = lane.next_observations(max, WAIT).await.unwrap();
                assert!(batch.ended.is_none());
                for (i, value) in batch.values.iter().enumerate() {
                    assert_eq!(value.len(), 244);
                    check(value, offset + i, round, target.subscription_id.value);
                }
                batch.values.len()
            }
        }
    }
}

fn payload(seq: u8, round: u32, source: u64, size: usize) -> Vec<u8> {
    let mut bytes = vec![seq; size];
    bytes[1..5].copy_from_slice(&round.to_le_bytes());
    bytes[5..13].copy_from_slice(&source.to_le_bytes());
    bytes
}

fn check(bytes: &[u8], seq: usize, round: u32, source: u64) {
    assert_eq!(bytes[0] as usize, seq);
    assert_eq!(bytes[1..5], round.to_le_bytes());
    assert_eq!(bytes[5..13], source.to_le_bytes());
}

async fn burst(
    stream: &Stream,
    ingress: &BackendEventIngressHandle,
    max: u32,
    round: u32,
    meter: bool,
) -> (Duration, usize) {
    // Build input outside the measured region. Drain the same burst even for short pulls.
    if meter {
        allocations::prepare();
    }
    let events: Vec<_> = (0..BURST).map(|i| stream.event(i as u8, round)).collect();
    if meter {
        allocations::begin_delivery();
    }
    let start = Instant::now();
    for event in events {
        assert_eq!(ingress.push(event), EventIngressStatus::Delivered);
    }
    let mut offset = 0;
    let mut pulls = 0;
    while offset < BURST {
        let count = stream.pull(max, offset, round).await;
        assert!((1..=max as usize).contains(&count));
        offset += count;
        pulls += 1;
    }
    assert_eq!(offset, BURST);
    let elapsed = start.elapsed();
    if meter {
        allocations::finish();
    }
    (elapsed, pulls)
}

async fn measure(source: &Source, streams: &[Stream], max: u32) {
    let ingress = source.ingress.get().unwrap();
    let mut times = Vec::with_capacity(SAMPLES);
    let mut pulls = 0;
    let warmup = 32.max(streams.len());
    for i in 0..warmup {
        burst(&streams[i % streams.len()], ingress, max, i as u32, false).await;
    }
    for i in 0..SAMPLES {
        let (time, count) = burst(
            &streams[i % streams.len()],
            ingress,
            max,
            (warmup + i) as u32,
            false,
        )
        .await;
        times.push(time);
        pulls += count;
    }
    times.sort_unstable();
    let elapsed: Duration = times.iter().sum();
    let events = (SAMPLES * BURST) as f64;
    allocations::reset();
    for i in 0..SAMPLES {
        burst(
            &streams[i % streams.len()],
            ingress,
            max,
            (warmup + SAMPLES + i) as u32,
            true,
        )
        .await;
    }
    let (calls, bytes, peak) = allocations::totals();
    let kind = if matches!(streams[0], Stream::Scan(..)) {
        "scan"
    } else {
        "notify"
    };
    let percentile = |p: usize| times[(SAMPLES * p).div_ceil(100) - 1].as_micros();
    println!(
        "{kind},{},{max},{:.0},{},{},{},{:.2},{:.2},{:.1},{peak}",
        streams.len(),
        events / elapsed.as_secs_f64(),
        percentile(50),
        percentile(95),
        percentile(99),
        pulls as f64 / SAMPLES as f64,
        calls as f64 / events,
        bytes as f64 / events
    );
}

async fn run() {
    let source = Arc::new(Source::default());
    let central = Central::from_backend(source.clone());
    central.start().await.unwrap();
    let scan = central.clone().begin_scan(ScanOptions::default()).unwrap();
    scan.wait_started(WAIT).await.unwrap();
    scan.next_observation(WAIT).await.unwrap(); // fake backend startup advertisement
    let scans = [Stream::Scan(scan.clone(), *source.scan.get().unwrap())];
    println!(
        "kind,streams,max_pull,events_s,burst_p50_us,burst_p95_us,burst_p99_us,pulls_per_burst,allocs_per_event,allocated_bytes_per_event,peak_burst_bytes"
    );
    for max in [1, 64] {
        measure(&source, &scans, max).await;
    }
    scan.begin_stop().unwrap().wait(WAIT).await.unwrap();
    let mut streams = Vec::new();
    for id in 1..=64 {
        let peer = central.clone().adopt_peripheral(id.to_string()).unwrap();
        let link = peer.begin_connect(false).unwrap().wait(WAIT).await.unwrap();
        let session = link
            .begin_discover_gatt()
            .unwrap()
            .wait(WAIT)
            .await
            .unwrap();
        let attr = session.services()[0].characteristics[0].id;
        let lane = session
            .begin_enable_notifications(attr, NotificationModeRequest::PlatformDefault)
            .unwrap();
        lane.wait(WAIT).await.unwrap();
        lane.next_observation(WAIT).await.unwrap(); // fake backend startup value
        streams.push(Stream::Notify(lane, source.last.lock().unwrap().unwrap()));
        if id == 1 {
            measure(&source, &streams, 1).await;
        }
        if matches!(id, 1 | 4 | 16 | 64) {
            measure(&source, &streams, 64).await;
        }
    }
    let resources = central.shutdown().await.unwrap();
    assert!(resources.iter().all(|row| row.count == 0));
}

fn main() {
    if std::env::args().any(|arg| arg == "--bench") {
        tokio::runtime::Builder::new_current_thread()
            .enable_time()
            .build()
            .unwrap()
            .block_on(run());
    }
}
