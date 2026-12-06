//! Native handles that cross the crate's thread boundary.
//!
//! CoreBluetooth and libdispatch objects are not marked `Send`/`Sync` by `objc2`, because the
//! frameworks expose some state that is only safe from one queue. This backend sends every message
//! to a CoreBluetooth object while holding the one backend state mutex (the rule is stated in full
//! in the crate documentation, `# Threading`), so whichever thread holds the lock — a command
//! caller, the delegate queue or the watchdog thread — is the only one using the object at that
//! moment. The wrappers below make that serialization visible to the type system instead of hiding
//! it in a global.

use dispatch2::{DispatchQueue, DispatchQueueAttr, DispatchRetained};
use objc2::Message;
use objc2::rc::Retained;

/// One retained Objective-C object whose access is serialized by the backend state lock.
pub(crate) struct NativeRetained<T: Message>(pub(crate) Retained<T>);

impl<T: Message> NativeRetained<T> {
    pub(crate) fn as_ref(&self) -> &T {
        &self.0
    }
}

impl<T: Message> Clone for NativeRetained<T> {
    fn clone(&self) -> Self {
        Self(Retained::clone(&self.0))
    }
}

// SAFETY: see the module documentation. A `NativeRetained` may be moved, cloned (retain) and
// dropped (release) on any thread — Objective-C reference counting is atomic — but every message
// sent through `as_ref` happens with the backend state mutex held: by commands and delegate
// callbacks inside `Shared::act`, by the watchdog inside `shared::expire`'s lock section, and by
// `dispose` inside the section that retires the state.
unsafe impl<T: Message> Send for NativeRetained<T> {}
unsafe impl<T: Message> Sync for NativeRetained<T> {}

/// A serial dispatch queue retained for the lifetime of the backend.
pub(crate) struct NativeQueue(pub(crate) DispatchRetained<DispatchQueue>);

// SAFETY: `DispatchQueue` is a thread-safe handle; the wrapper exists only because dispatch2's
// retained handle is not automatically `Send`/`Sync` on every target this crate can be built for.
unsafe impl Send for NativeQueue {}
unsafe impl Sync for NativeQueue {}

/// The queue CoreBluetooth delivers delegate callbacks on.
///
/// It is serial, so delegate callbacks cannot overlap each other, and it is not the main queue, so
/// a host whose main thread is blocked (a daemon, a CLI) still receives them.
pub(crate) fn serial_queue(label: &str) -> NativeQueue {
    NativeQueue(DispatchQueue::new(label, DispatchQueueAttr::SERIAL))
}
