//! Tracks heap usage per OS thread, so a `spawn_blocking` planning task (which
//! gets its own dedicated thread for its lifetime) can report the peak memory
//! its own request needed, uncontaminated by concurrent requests running on
//! other threads.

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

/// Resets this thread's peak tracker against its current live-byte count, so
/// `peak_bytes` reports growth caused by the work done since, rather than an
/// absolute figure that includes whatever happened to already be live on
/// this (possibly reused) thread.
pub fn reset_peak() {
    CURRENT.with(|current| {
        BASELINE.with(|baseline| baseline.set(current.get()));
        PEAK.with(|peak| peak.set(current.get()));
    });
}

/// How far this thread's live allocations grew, from the last `reset_peak`
/// to their high-water mark since.
pub fn peak_bytes() -> usize {
    PEAK.with(Cell::get)
        .saturating_sub(BASELINE.with(Cell::get))
}

/// Folds `bytes` into this thread's own peak tracker, as if that many bytes
/// had been live here. For work done on a different thread (e.g. one scoped
/// thread per route leg) whose own peak was measured there with
/// `reset_peak`/`peak_bytes` and needs to be reflected in the orchestrating
/// thread's total. Does not touch `CURRENT` — this only affects what
/// `peak_bytes` reports, not future dealloc accounting on this thread.
pub fn add_external_peak(bytes: usize) {
    CURRENT.with(|current| {
        let total = current.get().saturating_add(bytes);
        PEAK.with(|peak| peak.set(peak.get().max(total)));
    });
}

/// Runs `f` without counting its allocations toward the peak tracker. For
/// bookkeeping work (e.g. building debug geometry to return alongside a
/// request) whose own footprint would otherwise swamp the thing being
/// measured.
pub fn without_tracking<T>(f: impl FnOnce() -> T) -> T {
    let was_suppressed = SUPPRESSED.with(|s| s.replace(true));
    let result = f();
    SUPPRESSED.with(|s| s.set(was_suppressed));
    result
}
