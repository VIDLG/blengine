//! Process-wide requested allocation volume, only linked into this standalone bench.

use std::alloc::{GlobalAlloc, Layout, System};
use std::sync::atomic::{AtomicIsize, AtomicU8, AtomicU64, Ordering::Relaxed};

const OFF: u8 = 0;
const PREPARE: u8 = 1;
const DELIVERY: u8 = 2;
static PHASE: AtomicU8 = AtomicU8::new(OFF);
static CALLS: AtomicU64 = AtomicU64::new(0);
static BYTES: AtomicU64 = AtomicU64::new(0);
static LIVE: AtomicIsize = AtomicIsize::new(0);
static PEAK: AtomicIsize = AtomicIsize::new(0);

pub fn prepare() {
    LIVE.store(0, Relaxed);
    PHASE.store(PREPARE, Relaxed);
}
pub fn begin_delivery() {
    PHASE.store(DELIVERY, Relaxed);
}
pub fn finish() {
    PHASE.store(OFF, Relaxed);
}
pub fn reset() {
    CALLS.store(0, Relaxed);
    BYTES.store(0, Relaxed);
    PEAK.store(0, Relaxed);
}
pub fn totals() -> (u64, u64, isize) {
    (CALLS.load(Relaxed), BYTES.load(Relaxed), PEAK.load(Relaxed))
}

fn record(old: usize, new: usize) {
    let phase = PHASE.load(Relaxed);
    if phase == OFF {
        return;
    }
    // Peak includes input because the receiver frees the source buffers. Use a signed
    // delta: process-wide deallocations may belong to work from an earlier burst.
    let delta = (new as isize).wrapping_sub(old as isize);
    let live = LIVE.fetch_add(delta, Relaxed).wrapping_add(delta);
    PEAK.fetch_max(live, Relaxed);
    if phase == DELIVERY && new != 0 {
        CALLS.fetch_add(1, Relaxed);
        BYTES.fetch_add(new as u64, Relaxed);
    }
}

struct Meter;
#[global_allocator]
static ALLOCATOR: Meter = Meter;

// SAFETY: Forward every operation unchanged to System, including zeroed allocations
// and reallocations. The counters use only non-allocating atomic operations.
unsafe impl GlobalAlloc for Meter {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        record(0, layout.size());
        unsafe { System.alloc(layout) }
    }
    unsafe fn alloc_zeroed(&self, layout: Layout) -> *mut u8 {
        record(0, layout.size());
        unsafe { System.alloc_zeroed(layout) }
    }
    unsafe fn realloc(&self, ptr: *mut u8, layout: Layout, size: usize) -> *mut u8 {
        record(layout.size(), size);
        unsafe { System.realloc(ptr, layout, size) }
    }
    unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
        record(layout.size(), 0);
        unsafe { System.dealloc(ptr, layout) }
    }
}
