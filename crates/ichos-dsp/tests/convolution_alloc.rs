//! Convolution never allocates (or frees) on the audio thread.

// a counting allocator needs `unsafe impl GlobalAlloc`
#![allow(unsafe_code)]

use ichos_dsp::{ConvolutionReverb, Convolver, Impulse};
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

fn ir(n: usize, seed: f32) -> Vec<f32> {
    (0..n)
        .map(|i| ((i as f32 * seed).sin()) * (-(i as f32) / 20_000.0).exp())
        .collect()
}

#[test]
fn processing_loading_and_retiring_do_not_allocate() {
    // long enough for all four stage sizes
    let (a, b) = (ir(150_000, 0.37), ir(150_000, 0.71));
    let mut conv = Convolver::new(&[&a, &b]).unwrap();
    let mut reverb = ConvolutionReverb::new(Impulse::new(&[&a, &b], 2).unwrap(), 48_000.0);
    let next = Impulse::new(&[&b, &a], 2).unwrap();
    let input = vec![0.1f32; 1000];
    let (mut o1, mut o2) = (vec![0.0f32; 1000], vec![0.0f32; 1000]);
    let (mut l, mut r) = (vec![0.0f32; 1000], vec![0.0f32; 1000]);

    let before = CALLS.with(Cell::get);
    let mut next = Some(next);
    let mut retired = None;
    for i in 0..200 {
        let n = [1, 64, 1000, 333][i % 4];
        conv.process(&input[..n], &mut [&mut o1[..n], &mut o2[..n]]);
        reverb.process(&mut [&mut l[..n], &mut r[..n]]);
        if i == 50 {
            reverb.load(next.take().unwrap()).unwrap();
        }
        if let Some(old) = reverb.take_retired() {
            retired = Some(old);
        }
    }
    conv.reset();
    reverb.reset();
    assert_eq!(CALLS.with(Cell::get), before);
    assert!(
        retired.is_some(),
        "the crossfade finished and handed the old impulse back"
    );
}
