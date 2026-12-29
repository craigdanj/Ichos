//! The physical models never allocate (or free) on the audio thread, starting
//! notes and changing settings included.

// a counting allocator needs `unsafe impl GlobalAlloc`
#![allow(unsafe_code)]

use ichos_dsp::physical::{ModelString, StringSettings};
use std::alloc::{GlobalAlloc, Layout, System};
use std::cell::Cell;

struct Counting;

thread_local! {
    /// This thread's only: the test harness has its own running.
    static CALLS: Cell<usize> = const { Cell::new(0) };
}

unsafe impl GlobalAlloc for Counting {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        CALLS.with(|c| c.set(c.get() + 1));
        unsafe { System.alloc(layout) }
    }

    unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
        CALLS.with(|c| c.set(c.get() + 1));
        unsafe { System.dealloc(ptr, layout) }
    }
}

#[global_allocator]
static GLOBAL: Counting = Counting;

/// Calls `block` with the block's number, counting.
fn check(mut block: impl FnMut(usize)) {
    let before = CALLS.with(Cell::get);
    (0..40).for_each(&mut block);
    assert_eq!(CALLS.with(Cell::get), before);
}

#[test]
fn string() {
    let mut string = ModelString::new(48_000.0, 40.0);
    check(|n| {
        let hz = 41.0 * (n + 1) as f32;
        string.set(
            hz,
            StringSettings {
                stiffness: n as f32 * 1e-4,
                pickup: (n % 2 == 0).then_some(0.1),
                ..Default::default()
            },
        );
        string.pluck(0.8, 0.5);
        for i in 0..500 {
            string.set_frequency(hz + i as f32 * 0.01);
            string.process(0.0);
        }
        string.damp(0.1);
        string.strike(0.8, 0.5);
        for _ in 0..500 {
            string.process(0.1);
        }
        if n == 30 {
            string.reset();
        }
    });
}
