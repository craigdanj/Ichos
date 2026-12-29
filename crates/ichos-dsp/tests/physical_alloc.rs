//! The physical models never allocate (or free) on the audio thread, starting
//! notes and changing settings included.

// a counting allocator needs `unsafe impl GlobalAlloc`
#![allow(unsafe_code)]

use ichos_dsp::physical::{
    BodySettings, Jet, ModalBody, ModelString, Reed, Shape, StringSettings, Tube, TubeMouth,
    TubeSettings, guitar_body,
};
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

#[test]
fn tubes() {
    let mut clarinet = Tube::new(48_000.0, TubeMouth::Closed, 40.0);
    let mut flute = Tube::new(48_000.0, TubeMouth::Open, 40.0);
    let mut reed = Reed::new(48_000.0);
    let mut jet = Jet::new(48_000.0, 40.0);
    check(|n| {
        let hz = 41.0 * (n + 1) as f32;
        let settings = TubeSettings {
            bell_hz: 1_000.0 + 100.0 * n as f32,
            ..Default::default()
        };
        reed.set_opening(n as f32 * 0.02);
        clarinet.set(hz, settings);
        clarinet.set_answer_delay(reed.delay());
        flute.set(hz, settings);
        jet.set_frequency(hz);
        jet.set_aim(n as f32 * 0.02);
        for _ in 0..500 {
            clarinet.process(|back| reed.play(0.6, back));
            flute.process(|back| jet.play(0.6, back));
        }
        if n == 30 {
            clarinet.reset();
            flute.reset();
            reed.reset();
            jet.reset();
        }
    });
}

#[test]
fn bodies() {
    let mut body = ModalBody::new(48_000.0, 16);
    check(|n| {
        body.set(
            Shape::Drumhead,
            41.0 * (n + 1) as f32,
            BodySettings::default(),
        );
        body.strike(0.8, n as f32 * 0.02);
        for _ in 0..500 {
            body.process(0.1);
        }
        body.damp(0.1);
        body.set_modes(&guitar_body());
        if n == 30 {
            body.reset();
        }
    });
}
