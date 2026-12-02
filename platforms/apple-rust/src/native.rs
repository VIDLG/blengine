//! Native handles that cross the crate's thread boundary.
//!
//! CoreBluetooth and libdispatch objects are not marked `Send`/`Sync` by `objc2`, because the
//! frameworks expose some state that is only safe from one queue. This backend keeps every native
//! object inside one `Mutex`-guarded state and only touches it while that mutex is held, so the
//! worker that took the lock is the only one using the object at that moment. The wrappers below
//! make that serialization visible to the type system instead of hiding it in a global.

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

// SAFETY: see the module documentation. No `NativeRetained` is read or written without the state
// mutex, and the delegate queue takes that same mutex before touching any native object.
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
