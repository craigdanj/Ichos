//! The mastering tools and the vocoder never allocate (or free) on the audio
//! thread, settings included.

// a counting allocator needs `unsafe impl GlobalAlloc`
#![allow(unsafe_code)]

use ichos_dsp::{EqBand, Limiter, LinearPhaseEq, LoudnessMeter, RateConverter, Vocoder};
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
fn mastering_tools_do_not_allocate() {
    let mut eq = LinearPhaseEq::new(1024, 2, 8_000.0).unwrap();
    let mut limiter = Limiter::true_peak(8_000.0, 2, 3.0);
    let mut meter = LoudnessMeter::new(8_000.0, 2);
    let mut vocoder = Vocoder::new(8_000.0, 16);
    let mut rate = RateConverter::new(8_000.0, 11_025.0);
    let bands = [EqBand::new(), EqBand::new()];
    let (mut left, mut right) = (vec![0.0f32; 1000], vec![0.0f32; 1000]);
    let before = CALLS.with(Cell::get);
    for block in 0..40 {
        for (i, (l, r)) in left.iter_mut().zip(&mut right).enumerate() {
            *l = (i as f32 * 0.3).sin();
            *r = *l * 2.0;
        }
        if block % 3 == 0 {
            eq.set_bands(&bands);
            vocoder.set_formant(block as f32 * 0.1);
        }
        vocoder.process_block(&right, &mut left);
        eq.process_stereo(&mut left, &mut right);
        limiter.process_stereo(&mut left, &mut right);
        meter.process(&[&left, &right]);
        for x in &left {
            rate.push(*x);
            while rate.pull().is_some() {}
        }
    }
    eq.reset();
    limiter.reset();
    meter.reset();
    vocoder.reset();
    rate.reset();
    assert_eq!(CALLS.with(Cell::get), before);
}
