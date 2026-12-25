//! The oversamplers never allocate after construction.

// a counting allocator needs `unsafe impl GlobalAlloc`
#![allow(unsafe_code)]

use ichos_dsp::{Downsampler, Oversampler, Phase, Upsampler};
use std::alloc::{GlobalAlloc, Layout, System};
use std::cell::Cell;

struct Counting;

thread_local! {
    /// This thread's only: the test harness has its own running.
    static ALLOCS: Cell<usize> = const { Cell::new(0) };
}

unsafe impl GlobalAlloc for Counting {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        ALLOCS.with(|c| c.set(c.get() + 1));
        unsafe { System.alloc(layout) }
    }

    unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
        unsafe { System.dealloc(ptr, layout) }
    }
}

#[global_allocator]
static GLOBAL: Counting = Counting;

#[test]
fn processing_and_switching_factor_do_not_allocate() {
    for phase in [Phase::Linear, Phase::Minimum] {
        let mut os = Oversampler::new(2, 16, phase);
        let mut up = Upsampler::new(4, 16, phase);
        let mut down = Downsampler::new(4, 16, phase);
        let mut frame = [0.0f32; 16];
        let before = ALLOCS.with(Cell::get);
        for factor in [1, 2, 4, 8, 16] {
            os.set_factor(factor);
            up.set_factor(factor);
            down.set_factor(factor);
            for i in 0..512 {
                let x = (i as f32 * 0.05).sin();
                let _ = os.process(x, |s| s.tanh());
                up.process(x, &mut frame);
                let _ = down.process(&frame);
            }
            os.reset();
        }
        assert_eq!(ALLOCS.with(Cell::get), before, "{phase:?}");
    }
}
