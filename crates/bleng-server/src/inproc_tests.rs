use std::time::Duration;

use crate::protocol::PROTOCOL_VERSION;
use bleng_protocol::{ClientRequest, ServerFrame};

use super::*;

/// The in-memory backend, injected the same way a foreign platform host injects its own.
fn fake() -> OwnerSource {
    OwnerSource::backend(
        std::sync::Arc::new(blehub_testkit::environment::FakeBackend::new()),
        "fake",
    )
}

/// The in-process carrier must be the *same* session the daemon runs, not a subset:
/// hello, scan, events and a clean resource-zero shutdown.
#[tokio::test]
async fn an_in_process_session_runs_the_daemons_dispatch() {
    let session = InProcessSession::start(
        fake(),
        ServeOptions {
            grace: Duration::from_millis(200),
            queue_capacity: 16,
            verbose: false,
        },
    )
    .await
    .expect("in-process session");
    let (requests, mut frames, guard) = session.split();

    requests
        .send(ClientRequest::Hello {
            protocol_version: PROTOCOL_VERSION,
            client_id: None,
        })
        .await
        .expect("hello");
    match frames.recv().await {
        Some(Ok(ServerFrame::Hello { platform, .. })) => assert_eq!(platform.to_string(), "test"),
        other => panic!("expected hello, got {other:?}"),
    }

    requests
        .send(ClientRequest::scan(Some(300)))
        .await
        .expect("scan_start");
    let mut saw_started = false;
    let mut saw_event = false;
    let mut saw_done = false;
    while !(saw_started && saw_event && saw_done) {
        match frames.recv().await {
            Some(Ok(ServerFrame::ScanStarted { .. })) => saw_started = true,
            Some(Ok(ServerFrame::Event { .. })) => saw_event = true,
            Some(Ok(ServerFrame::ScanDone { .. })) => saw_done = true,
            // Adapter state is unsolicited and reaches every connected lease.
            Some(Ok(ServerFrame::Adapter { .. })) => {}
            other => panic!("unexpected frame {other:?}"),
        }
    }

    let resources = guard.shutdown().await.expect("clean shutdown");
    assert_eq!(
        resources.get("callbacks"),
        Some(&0),
        "the owner must retire its native resources"
    );
}
