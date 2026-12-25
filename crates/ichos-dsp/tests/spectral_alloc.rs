//! Spectral processing never allocates (or frees) on the audio thread.

// a counting allocator needs `unsafe impl GlobalAlloc`
#![allow(unsafe_code)]

use ichos_dsp::Spectral;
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

#[test]
fn spectral_processing_does_not_allocate() {
    let mut sp = Spectral::new(2048, 8).unwrap();
    let mut buf = vec![0.25f32; 1000];
    let before = CALLS.with(Cell::get);
    for i in 0..100 {
        let n = [1, 64, 1000, 333][i % 4];
        sp.process_block(&mut buf[..n], |bins| bins[10] *= 0.5);
    }
    sp.reset();
    assert_eq!(CALLS.with(Cell::get), before);
}
