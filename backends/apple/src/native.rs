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
use objc2::rc::{Retained, Weak};
use objc2_core_bluetooth::CBCharacteristic;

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

/// Weak keys never keep the old CoreBluetooth database alive. The address only indexes the
/// lookup. A zeroed reference cannot match an unrelated object allocated at that address.
#[derive(Default)]
pub(crate) struct NotificationSources(std::collections::HashMap<usize, Weak<CBCharacteristic>>);

impl NotificationSources {
    pub(crate) fn remember(&mut self, object: &CBCharacteristic) {
        if self.0.len() >= crate::model::MAXIMUM_DISCOVERED_CHARACTERISTICS {
            self.prune();
        }
        self.0
            .insert(std::ptr::from_ref(object).addr(), Weak::new(object));
    }

    pub(crate) fn contains(&self, object: &CBCharacteristic) -> bool {
        self.0
            .get(&std::ptr::from_ref(object).addr())
            .and_then(Weak::load)
            .is_some_and(|live| std::ptr::eq(&*live, object))
    }

    pub(crate) fn prune(&mut self) {
        self.0.retain(|_, weak| weak.load().is_some());
    }

    pub(crate) fn live_count(&self) -> usize {
        self.0.values().filter(|weak| weak.load().is_some()).count()
    }

    pub(crate) fn len(&self) -> usize {
        self.0.len()
    }
}

// SAFETY: The Objective-C runtime synchronizes weak loads and destruction. This set never
// exposes a loaded object or sends it messages. All access is under the backend state lock.
unsafe impl Send for NotificationSources {}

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
