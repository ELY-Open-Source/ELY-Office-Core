#![allow(dead_code)]

use std::alloc::{GlobalAlloc, Layout, System};
use std::cell::Cell;
use std::sync::atomic::{AtomicUsize, Ordering::Relaxed};

#[derive(Clone, Copy, Debug, Default)]
pub struct Usage {
    pub allocated: usize,
    pub blocks: usize,
    pub peak: usize,
    pub retained: usize,
}

#[derive(Clone, Copy)]
struct Counter {
    allocated: usize,
    blocks: usize,
    live: isize,
    peak: isize,
}

const ZERO: Counter = Counter {
    allocated: 0,
    blocks: 0,
    live: 0,
    peak: 0,
};

thread_local! {
    static COUNTER: Cell<Counter> = const { Cell::new(ZERO) };
}

struct Counting;

#[global_allocator]
static HEAP: Counting = Counting;

static LIVE: AtomicUsize = AtomicUsize::new(0);
static PEAK: AtomicUsize = AtomicUsize::new(0);

fn change(added: usize, removed: usize) {
    let live = LIVE.fetch_add(added, Relaxed) + added;
    LIVE.fetch_sub(removed, Relaxed);
    PEAK.fetch_max(live - removed, Relaxed);
    // The const-initialized Cell has no destructor and never allocates.
    let _ = COUNTER.try_with(|cell| {
        let mut counter = cell.get();
        counter.allocated += added;
        counter.blocks += usize::from(added > 0);
        counter.live += added as isize - removed as isize;
        counter.peak = counter.peak.max(counter.live);
        cell.set(counter);
    });
}

// SAFETY: Every call forwards its unchanged pointer and layout to System, which upholds the contract on any thread. Counting touches only a thread-local Cell.
unsafe impl GlobalAlloc for Counting {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        change(layout.size(), 0);
        // SAFETY: The caller supplies a nonzero layout, passed on unchanged.
        unsafe { System.alloc(layout) }
    }

    unsafe fn alloc_zeroed(&self, layout: Layout) -> *mut u8 {
        change(layout.size(), 0);
        // SAFETY: The caller supplies a nonzero layout, passed on unchanged.
        unsafe { System.alloc_zeroed(layout) }
    }

    unsafe fn dealloc(&self, block: *mut u8, layout: Layout) {
        change(0, layout.size());
        // SAFETY: The block came from System through this allocator with the same layout.
        unsafe { System.dealloc(block, layout) }
    }

    unsafe fn realloc(&self, block: *mut u8, layout: Layout, size: usize) -> *mut u8 {
        change(size, layout.size());
        // SAFETY: The block came from System with this layout, and the caller checked the new size.
        unsafe { System.realloc(block, layout, size) }
    }
}

/// Heap use of the calling thread only.
pub fn measure<T>(run: impl FnOnce() -> T) -> (T, Usage) {
    let outer = COUNTER.replace(ZERO);
    let value = run();
    let counter = COUNTER.replace(outer);
    let usage = Usage {
        allocated: counter.allocated,
        blocks: counter.blocks,
        peak: counter.peak.max(0) as usize,
        retained: counter.live.max(0) as usize,
    };
    (value, usage)
}

/// Live heap bytes of every thread, and the most there have been since the last call.
pub fn process() -> (usize, usize) {
    let live = LIVE.load(Relaxed);
    (live, PEAK.swap(live, Relaxed).max(live))
}
