//! Pitch shifting and time stretching never allocate (or free) on the
//! audio thread.

// a counting allocator needs `unsafe impl GlobalAlloc`
#![allow(unsafe_code)]

use ichos_dsp::{PitchShifter, TimeStretch};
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
fn pitch_and_stretch_do_not_allocate() {
    let mut shifter = PitchShifter::new(2048).unwrap();
    let mut stretch = TimeStretch::new(2048).unwrap();
    let mut buf = vec![0.0f32; 1000];
    let mut phase = 0.0f32;
    let before = CALLS.with(Cell::get);
    for i in 0..300 {
        let n = [1, 64, 1000, 333][i % 4];
        shifter.set_ratio([0.25, 1.5, 4.0][i % 3]);
        stretch.set_stretch([0.25, 2.0, 8.0][i % 3]);
        for s in &mut buf[..n] {
            phase += 0.05;
            *s = phase.sin();
        }
        shifter.process_block(&mut buf[..n]);
        stretch.render(&mut buf[..n], || {
            phase += 0.05;
            phase.sin()
        });
    }
    shifter.reset();
    stretch.reset();
    assert_eq!(CALLS.with(Cell::get), before);
}
