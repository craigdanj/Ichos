//! Warped wavetable oscillators and their minBLEP edges never allocate (or
//! free) on the audio thread.

// a counting allocator needs `unsafe impl GlobalAlloc`
#![allow(unsafe_code)]

use ichos_dsp::{MinBlep, Warp, Wavetable, WavetableOscillator};
use std::alloc::{GlobalAlloc, Layout, System};
use std::cell::Cell;
use std::sync::Arc;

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
fn warps_and_edges_do_not_allocate() {
    let mut osc = WavetableOscillator::new(Arc::new(Wavetable::classic(2048)));
    let mut blep = MinBlep::new();
    let mut buf = vec![0.0f32; 1000];
    let before = CALLS.with(Cell::get);
    for i in 0..300 {
        let n = [1, 64, 1000, 333][i % 4];
        osc.set_warp(
            [
                Warp::Sync(2.3),
                Warp::Mirror,
                Warp::Sync(11.7),
                Warp::Bend(0.5),
            ][i % 4],
        );
        osc.set_frequency([55.0, 2000.0, 9000.0][i % 3], 48_000.0);
        osc.set_position((i % 7) as f32 / 6.0);
        osc.render(&mut buf[..n]);
        for (j, s) in buf[..n].iter_mut().enumerate() {
            if j % 37 == 0 {
                blep.add(0.3, [1.0, 0.1, 0.01, 0.001]);
            }
            *s += blep.next_sample();
        }
    }
    blep.reset();
    assert_eq!(CALLS.with(Cell::get), before);
}
