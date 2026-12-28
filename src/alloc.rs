//! Tracks heap usage per thread.

use std::alloc::{GlobalAlloc, Layout, System};
use std::cell::Cell;

thread_local! {
    static CURRENT: Cell<usize> = const { Cell::new(0) };
    static PEAK: Cell<usize> = const { Cell::new(0) };
    static BASELINE: Cell<usize> = const { Cell::new(0) };
    static SUPPRESSED: Cell<bool> = const { Cell::new(false) };
}

struct TrackingAllocator;

unsafe impl GlobalAlloc for TrackingAllocator {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        let ptr = unsafe { System.alloc(layout) };
        if !ptr.is_null() {
            track(layout.size() as isize);
        }
        ptr
    }

    unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
        unsafe { System.dealloc(ptr, layout) };
        track(-(layout.size() as isize));
    }

    unsafe fn realloc(&self, ptr: *mut u8, layout: Layout, new_size: usize) -> *mut u8 {
        let new_ptr = unsafe { System.realloc(ptr, layout, new_size) };
        if !new_ptr.is_null() {
            track(new_size as isize - layout.size() as isize);
        }
        new_ptr
    }
}

fn track(delta: isize) {
    if SUPPRESSED.with(Cell::get) {
        return;
    }
    CURRENT.with(|current| {
        let bytes = current.get().saturating_add_signed(delta);
        current.set(bytes);
        PEAK.with(|peak| peak.set(peak.get().max(bytes)));
    });
}

#[global_allocator]
static ALLOCATOR: TrackingAllocator = TrackingAllocator;

/// Starts a new peak measurement on this thread.
pub fn reset_peak() {
    CURRENT.with(|current| {
        BASELINE.with(|baseline| baseline.set(current.get()));
        PEAK.with(|peak| peak.set(current.get()));
    });
}

/// The most this thread's heap grew since the last `reset_peak`, in bytes.
pub fn peak_bytes() -> usize {
    PEAK.with(Cell::get)
        .saturating_sub(BASELINE.with(Cell::get))
}

/// Adds a peak measured on another thread to this thread's peak.
pub fn add_external_peak(bytes: usize) {
    CURRENT.with(|current| {
        let total = current.get().saturating_add(bytes);
        PEAK.with(|peak| peak.set(peak.get().max(total)));
    });
}

/// Runs `f` without counting its allocations.
pub fn without_tracking<T>(f: impl FnOnce() -> T) -> T {
    let was_suppressed = SUPPRESSED.with(|s| s.replace(true));
    let result = f();
    SUPPRESSED.with(|s| s.set(was_suppressed));
    result
}
