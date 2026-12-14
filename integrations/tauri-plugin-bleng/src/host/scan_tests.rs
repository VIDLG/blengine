use super::*;

#[test]
fn bounded_scan_wait_timeout_keeps_the_start_receipt() {
    tauri::async_runtime::block_on(async {
        let (release, ready) = oneshot::channel();
        let (send, receipt) = oneshot::channel();
        let session = ScanSessionId { value: 7 };
        let timer = ScanTimer {
            receipt: AsyncMutex::new(receipt),
            task: tauri::async_runtime::spawn(async move {
                ready.await.unwrap();
                send.send(Ok(session)).unwrap();
            }),
        };
        assert!(matches!(
            timer.wait_started(1).await,
            Err(BlengError::Timeout)
        ));
        release.send(()).unwrap();
        assert_eq!(timer.wait_started(1_000).await.unwrap(), session);
    });
}
