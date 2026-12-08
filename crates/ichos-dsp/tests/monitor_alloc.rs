//! The audio thread's side of meters and taps never allocates.

// a counting allocator needs `unsafe impl GlobalAlloc`
#![allow(unsafe_code)]

use ichos_dsp::{LevelMeter, audio_tap};
use std::alloc::{GlobalAlloc, Layout, System};
use std::cell::Cell;

struct Counting;

thread_local! {
    static TRACKING: Cell<bool> = const { Cell::new(false) };
    static CALLS: Cell<usize> = const { Cell::new(0) };
}

unsafe impl GlobalAlloc for Counting {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        if TRACKING.with(Cell::get) {
            CALLS.with(|c| c.set(c.get() + 1));
        }
        unsafe { System.alloc(layout) }
    }
    unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
        unsafe { System.dealloc(ptr, layout) }
    }
}

#[global_allocator]
static GLOBAL: Counting = Counting;

#[test]
fn writing_levels_and_samples_does_not_allocate() {
    let meter = LevelMeter::new(2);
    let (mut tap, mut reader) = audio_tap(2, 1024);
    let (l, r) = (vec![0.3f32; 512], vec![-0.6f32; 512]);
    TRACKING.with(|t| t.set(true));
    for _ in 0..10 {
        meter.write(&[&l, &r]);
        tap.write(&[&l, &r]); // overflows after two blocks: dropped, not grown
    }
    TRACKING.with(|t| t.set(false));
    assert_eq!(CALLS.with(Cell::get), 0);
    let mut frames = 0;
    reader.drain(|_| frames += 1);
    assert_eq!(frames, 1024);
    assert_eq!(reader.dropped_frames(), 8 * 512);
}
