//! The gate, cabinet stage and stereo delay never allocate (or free) on the
//! audio thread, even while cabinets are being replaced.

// a counting allocator needs `unsafe impl GlobalAlloc`
#![allow(unsafe_code)]

use ichos_dsp::Gate;
use ichos_dsp::fx::{CabinetIr, CabinetStage, DelaySettings, IrOptions, StereoDelay};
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

fn ir(len: usize) -> CabinetIr {
    let ir: Vec<f32> = (0..len).map(|i| (-(i as f32) / 300.0).exp()).collect();
    CabinetIr::new(&[ir], 48_000.0, &IrOptions::default()).unwrap()
}

#[test]
fn amp_blocks_do_not_allocate() {
    let mut gate = Gate::new(48_000.0);
    let mut cabinet = CabinetStage::new(vec![Some(ir(2_000)), Some(ir(900)), None], 48_000.0);
    let mut delay = StereoDelay::default();
    delay.prepare(48_000.0, 1.0);
    let mut arriving: Vec<CabinetIr> = (1..12).map(|i| ir(i * 700)).collect();
    let mut leaving: Vec<CabinetIr> = Vec::with_capacity(32);
    let (mut l, mut r) = (vec![0.0f32; 1_000], vec![0.0f32; 1_000]);

    let before = CALLS.with(Cell::get);
    for i in 0..600 {
        let n = [1, 64, 1_000, 333][i % 4];
        l[..n].iter_mut().for_each(|x| *x += 0.1);
        gate.set_threshold_db(-(i as f32) / 10.0);
        gate.process_mono(&mut l[..n]);
        cabinet.select(i / 40 % 3);
        if i % 50 == 0
            && let Some(ir) = arriving.pop()
        {
            leaving.extend(cabinet.load(2, ir));
        }
        cabinet.process(&mut l[..n]);
        leaving.extend(cabinet.take_retired());
        r[..n].copy_from_slice(&l[..n]);
        let settings = DelaySettings {
            time_ms: 10.0 + i as f32,
            ..Default::default()
        };
        delay.set(&settings.with_ping_pong(i % 100 < 50)).unwrap();
        delay.process(&mut [&mut l[..n], &mut r[..n]]);
        if i % 200 == 199 {
            cabinet.reset();
            delay.reset();
            gate.reset();
        }
    }
    assert_eq!(CALLS.with(Cell::get), before);
    assert!(leaving.len() >= 9, "they were replaced: {}", leaving.len());
}
