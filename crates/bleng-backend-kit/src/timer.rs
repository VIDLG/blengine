//! One timer thread for every link watchdog of one backend.
//!
//! Neither Android nor CoreBluetooth reports time, so a lost callback would leave a caller waiting
//! forever. A backend arms one deadline per in-flight native operation here and expires it through
//! its own state lock, with the same shape on both platforms: the active operation reports a
//! timeout, queued work reports an abort, and the link retires fail-closed so a late callback cannot
//! complete the next operation.
//!
//! Three rules are implemented once, here:
//!
//! * **Expiry runs on the timer thread**, never on a callback thread, so a platform that delivers
//!   its own callback late cannot also delay its watchdog.
//! * **Disarm truly removes the deadline** (`BTreeSet` + `HashMap` in `O(log N)`), so completed
//!   operations never cause phantom wakeups 30 seconds later.
//! * **Shutdown cannot hang.** The thread stops on an explicit sentinel, so a [`TimerHandle`] clone
//!   left behind in backend state cannot keep the channel connected and turn a join into an
//!   hour-long wait.

use std::collections::{BTreeSet, HashMap};
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::Mutex;
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use bleng_core::BackendError;

/// Upper bound for custom backend watchdog budgets (24 hours, matching `bleng` timeouts),
/// preventing `Instant::now() + timeout` arithmetic overflow.
pub const MAX_IO_TIMEOUT: Duration = Duration::from_secs(86_400);

/// Validates a custom backend watchdog budget.
pub fn validate_io_timeout(io_timeout: Duration) -> Result<(), BackendError> {
    if io_timeout.is_zero() {
        return Err(BackendError::InvalidConfiguration {
            field: "io_timeout".to_owned(),
            detail: "the GATT watchdog must be positive".to_owned(),
        });
    }
    if io_timeout > MAX_IO_TIMEOUT {
        return Err(BackendError::InvalidConfiguration {
            field: "io_timeout".to_owned(),
            detail: "the GATT watchdog must not exceed 24 hours".to_owned(),
        });
    }
    Ok(())
}

/// One scheduled deadline: when, which connection, which armed token.
pub type Deadline = (Instant, u64, u64);

/// What an idle thread waits for; a stop wakes it immediately, this only bounds a lost one.
const IDLE_WAIT: Duration = Duration::from_secs(3_600);

enum TimerMessage {
    Arm(Deadline),
    Disarm { connection: u64, token: u64 },
    Stop,
}

/// Sends deadlines to the timer thread. Cloneable, and cheap to keep in backend state.
#[derive(Clone)]
pub struct TimerHandle {
    sender: Sender<TimerMessage>,
}

impl TimerHandle {
    /// Schedules one deadline. `false` when the timer thread is already gone.
    pub fn arm(&self, deadline: Instant, connection: u64, token: u64) -> bool {
        self.sender
            .send(TimerMessage::Arm((deadline, connection, token)))
            .is_ok()
    }

    /// Cancels a previously armed `(connection, token)` deadline before it fires.
    pub fn disarm(&self, connection: u64, token: u64) {
        let _ = self.sender.send(TimerMessage::Disarm { connection, token });
    }

    /// Asks the thread to stop. Best effort: a stopped thread needs no second request.
    pub fn stop(&self) {
        let _ = self.sender.send(TimerMessage::Stop);
    }
}

/// Per-link watchdog slot that automatically disarms the prior deadline on replace or clear.
#[derive(Debug, Default)]
pub struct WatchdogSlot<K: Copy> {
    armed: Option<(u64, K)>,
}

impl<K: Copy> WatchdogSlot<K> {
    pub fn new() -> Self {
        Self { armed: None }
    }

    /// Arms a fresh token for `kind`, disarming any previous deadline on `connection`.
    pub fn arm(
        &mut self,
        timers: Option<&TimerHandle>,
        connection: u64,
        kind: K,
        timeout: Duration,
        next_token: &mut u64,
    ) -> u64 {
        self.disarm(timers, connection);
        *next_token = next_token.wrapping_add(1).max(1);
        let token = *next_token;
        self.armed = Some((token, kind));
        if let Some(timers) = timers {
            let _ = timers.arm(Instant::now() + timeout, connection, token);
        }
        token
    }

    /// Disarms any currently armed deadline on `connection`.
    pub fn disarm(&mut self, timers: Option<&TimerHandle>, connection: u64) {
        if let Some((token, _)) = self.armed.take()
            && let Some(timers) = timers
        {
            timers.disarm(connection, token);
        }
    }

    /// Clears and returns the armed kind if `token` matches the currently armed entry.
    pub fn take_if_matching(&mut self, token: u64) -> Option<K> {
        match self.armed {
            Some((armed_token, kind)) if armed_token == token => {
                self.armed = None;
                Some(kind)
            }
            _ => None,
        }
    }

    /// Returns the currently armed `(token, kind)`, if any.
    pub fn active(&self) -> Option<(u64, K)> {
        self.armed
    }
}

/// Owns the timer thread and the sender every backend clones from.
pub struct TimerService {
    handle: TimerHandle,
    thread_id: thread::ThreadId,
    thread: Mutex<Option<JoinHandle<()>>>,
}

impl TimerService {
    /// Starts the thread. `expire` runs on it when a deadline passes.
    pub fn start(expire: impl Fn(u64, u64) + Send + 'static) -> std::io::Result<Self> {
        let (sender, receiver) = mpsc::channel();
        let thread = thread::Builder::new()
            .name("bleng-watchdogs".to_owned())
            .spawn(move || run(receiver, expire))?;
        let thread_id = thread.thread().id();
        Ok(Self {
            handle: TimerHandle { sender },
            thread_id,
            thread: Mutex::new(Some(thread)),
        })
    }

    /// The sender a backend keeps in its own state to arm deadlines later.
    pub fn handle(&self) -> TimerHandle {
        self.handle.clone()
    }

    /// Whether the caller is executing on this service's own watchdog thread.
    pub fn is_current_thread(&self) -> bool {
        thread::current().id() == self.thread_id
    }

    /// Stops the thread and waits for it: bounded by the sentinel, never by a deadline.
    ///
    /// Called from the timer thread itself (an expiry whose delivery re-enters disposal), it only
    /// sends the sentinel: joining your own thread is `EDEADLK`, and the loop exits on the sentinel
    /// as soon as the current expiry returns.
    pub fn shutdown(&self) {
        self.handle.stop();
        // Called from the timer thread itself: signal stop without removing `JoinHandle`, so a
        // concurrent external `shutdown()` or `Drop` still joins until this expiry returns.
        if self.is_current_thread() {
            return;
        }
        // Hold `self.thread` across `join()` so a concurrent second external `shutdown()` waits
        // until the watchdog thread has actually finished any in-flight `expire()` callback.
        // Re-entrancy from the timer thread itself already returned via `is_current_thread()` above.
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

fn expire_due(
    deadlines: &mut BTreeSet<Deadline>,
    by_key: &mut HashMap<(u64, u64), Instant>,
    now: Instant,
    expire: &impl Fn(u64, u64),
) {
    while let Some(&entry @ (deadline, connection, token)) = deadlines.first() {
        if deadline > now {
            break;
        }
        deadlines.remove(&entry);
        by_key.remove(&(connection, token));
        // One expiry panicking must not silently kill the only watchdog thread and turn every
        // later deadline into a no-op. Contain it and continue with the remaining entries.
        if let Err(payload) = catch_unwind(AssertUnwindSafe(|| expire(connection, token))) {
            std::mem::forget(payload);
            tracing::error!(
                target: "bleng_backend_kit::timer",
                connection,
                token,
                "a watchdog expiry panicked; the timer thread stayed alive"
            );
        }
    }
}

fn run(receiver: Receiver<TimerMessage>, expire: impl Fn(u64, u64)) {
    let mut deadlines: BTreeSet<Deadline> = BTreeSet::new();
    let mut by_key: HashMap<(u64, u64), Instant> = HashMap::new();
    loop {
        expire_due(&mut deadlines, &mut by_key, Instant::now(), &expire);
        let wait = match deadlines.first() {
            Some((deadline, _, _)) => deadline.saturating_duration_since(Instant::now()),
            None => IDLE_WAIT,
        };
        match receiver.recv_timeout(wait) {
            Ok(TimerMessage::Arm((deadline, connection, token))) => {
                if let Some(previous) = by_key.insert((connection, token), deadline) {
                    deadlines.remove(&(previous, connection, token));
                }
                deadlines.insert((deadline, connection, token));
            }
            Ok(TimerMessage::Disarm { connection, token }) => {
                if let Some(previous) = by_key.remove(&(connection, token)) {
                    deadlines.remove(&(previous, connection, token));
                }
            }
            Ok(TimerMessage::Stop) | Err(RecvTimeoutError::Disconnected) => break,
            Err(RecvTimeoutError::Timeout) => {}
        }
    }
}

#[cfg(test)]
#[path = "timer_tests.rs"]
mod tests;
