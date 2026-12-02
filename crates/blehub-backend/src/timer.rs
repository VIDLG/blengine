//! One timer thread for every link watchdog of one backend.
//!
//! Neither Android nor CoreBluetooth reports time, so a lost callback would leave a caller waiting
//! forever. A backend arms one deadline per in-flight native operation here and expires it through
//! its own state lock, with the same shape on both platforms: the active operation reports a
//! timeout, queued work reports an abort, and the link retires fail-closed so a late callback cannot
//! complete the next operation.
//!
//! Two rules are implemented once, here, because each of them has already been broken once:
//!
//! * **Expiry runs on the timer thread**, never on a callback thread, so a platform that delivers
//!   its own callback late cannot also delay its watchdog.
//! * **Shutdown cannot hang.** The thread stops on an explicit sentinel, so a [`TimerHandle`] clone
//!   left behind in backend state cannot keep the channel connected and turn a join into an
//!   hour-long wait — which is exactly how an Android scene once looked like it never started.

use std::cmp::Reverse;
use std::collections::BinaryHeap;
use std::sync::Mutex;
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

/// One scheduled deadline: when, which connection, which armed token.
pub type Deadline = (Instant, u64, u64);

/// What an idle thread waits for; a stop wakes it immediately, this only bounds a lost one.
const IDLE_WAIT: Duration = Duration::from_secs(3_600);

/// Sends deadlines to the timer thread. Cloneable, and cheap to keep in backend state.
#[derive(Clone)]
pub struct TimerHandle {
    sender: Sender<Option<Deadline>>,
}

impl TimerHandle {
    /// Schedules one deadline. `false` when the timer thread is already gone.
    pub fn arm(&self, deadline: Instant, connection: u64, token: u64) -> bool {
        self.sender
            .send(Some((deadline, connection, token)))
            .is_ok()
    }

    /// Asks the thread to stop. Best effort: a stopped thread needs no second request.
    pub fn stop(&self) {
        let _ = self.sender.send(None);
    }
}

/// Owns the timer thread and the sender every backend clones from.
pub struct TimerService {
    handle: TimerHandle,
    thread: Mutex<Option<JoinHandle<()>>>,
}

impl TimerService {
    /// Starts the thread. `expire` runs on it when a deadline passes.
    pub fn start(expire: impl Fn(u64, u64) + Send + 'static) -> std::io::Result<Self> {
        let (sender, receiver) = mpsc::channel();
        let thread = thread::Builder::new()
            .name("blehub-watchdogs".to_owned())
            .spawn(move || run(receiver, expire))?;
        Ok(Self {
            handle: TimerHandle { sender },
            thread: Mutex::new(Some(thread)),
        })
    }

    /// The sender a backend keeps in its own state to arm deadlines later.
    pub fn handle(&self) -> TimerHandle {
        self.handle.clone()
    }

    /// Stops the thread and waits for it: bounded by the sentinel, never by a deadline.
    pub fn shutdown(&self) {
        self.handle.stop();
        if let Ok(mut slot) = self.thread.lock()
            && let Some(thread) = slot.take()
        {
            let _ = thread.join();
        }
    }
}

impl Drop for TimerService {
    fn drop(&mut self) {
        self.shutdown();
    }
}

fn run(receiver: Receiver<Option<Deadline>>, expire: impl Fn(u64, u64)) {
    let mut deadlines: BinaryHeap<Reverse<Deadline>> = BinaryHeap::new();
    loop {
        let wait = match deadlines.peek() {
            Some(Reverse((deadline, _, _))) => deadline.saturating_duration_since(Instant::now()),
            None => IDLE_WAIT,
        };
        match receiver.recv_timeout(wait) {
            Ok(Some(deadline)) => deadlines.push(Reverse(deadline)),
            Ok(None) => break,
            Err(RecvTimeoutError::Timeout) => {
                let now = Instant::now();
                while deadlines
                    .peek()
                    .is_some_and(|Reverse((deadline, _, _))| *deadline <= now)
                {
                    if let Some(Reverse((_, connection, token))) = deadlines.pop() {
                        expire(connection, token);
                    }
                }
            }
            Err(RecvTimeoutError::Disconnected) => break,
        }
    }
}

#[cfg(test)]
#[path = "timer_tests.rs"]
mod tests;
