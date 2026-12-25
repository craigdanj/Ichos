//! Moving an EQ band never allocates (or frees), so it can follow
//! automation on the audio thread.

// a counting allocator needs `unsafe impl GlobalAlloc`
#![allow(unsafe_code)]

use ichos_dsp::{EqBand, EqShape};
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
fn setting_a_band_does_not_allocate() {
    let shapes = [
        EqShape::Bell,
        EqShape::LowShelf,
        EqShape::HighShelf,
        EqShape::LowPass,
        EqShape::HighPass,
        EqShape::BandPass,
        EqShape::Notch,
    ];
    let mut band = EqBand::new();
    let mut buf = [0.1f32; 64];
    let before = CALLS.with(Cell::get);
    for shape in shapes {
        for i in 0..40 {
            let hz = 20.0 * 1.19f32.powi(i);
            band.set(shape, hz, 0.7, i as f32 - 20.0, 48_000.0);
            band.process_block(&mut buf);
        }
    }
    assert_eq!(CALLS.with(Cell::get), before);
}
