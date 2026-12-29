//! The effects never allocate (or free) on the audio thread, settings
//! included.

// a counting allocator needs `unsafe impl GlobalAlloc`
#![allow(unsafe_code)]

use ichos_dsp::{
    Bitcrusher, DeEsser, DynamicBand, DynamicEq, Expander, Flanger, MultibandCompressor,
    RingModulator, Tape, TapeSpeed, TransientShaper, Tremolo, TremoloShape, Waveform,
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

/// Calls `block` with stereo sound and the block's number, counting.
fn check(mut block: impl FnMut(usize, &mut [&mut [f32]; 2])) {
    let (mut left, mut right) = (vec![0.0f32; 500], vec![0.0f32; 500]);
    let before = CALLS.with(Cell::get);
    for n in 0..40 {
        for (i, (l, r)) in left.iter_mut().zip(&mut right).enumerate() {
            *l = (i as f32 * 0.3).sin();
            *r = *l * 0.5;
        }
        block(n, &mut [&mut left, &mut right]);
    }
    assert_eq!(CALLS.with(Cell::get), before);
}

#[test]
fn flanger() {
    let mut fx = Flanger::default();
    fx.prepare(48_000.0, 2);
    check(|n, sound| {
        fx.set(1.0, n as f32 * 0.2, 0.5).unwrap();
        fx.set_through_zero(n > 20);
        fx.process(sound);
        if n == 30 {
            fx.reset();
        }
    });
}

#[test]
fn tremolo() {
    let mut fx = Tremolo::default();
    fx.prepare(48_000.0, 2);
    check(|n, sound| {
        fx.set(1.0 + n as f32 * 0.2, 0.7).unwrap();
        fx.set_shape(TremoloShape::Square);
        fx.set_harmonic(n > 20);
        fx.set_position(n as f64 * 0.1);
        fx.process(sound);
        if n == 30 {
            fx.reset();
        }
    });
}

#[test]
fn ring_modulator() {
    let mut fx = RingModulator::default();
    fx.prepare(48_000.0, 2);
    check(|n, sound| {
        fx.set(100.0 + n as f32 * 20.0, 0.7).unwrap();
        fx.set_carrier(Waveform::Square);
        fx.process(sound);
        if n == 30 {
            fx.reset();
        }
    });
}

#[test]
fn bitcrusher() {
    let mut fx = Bitcrusher::default();
    fx.prepare(48_000.0, 2);
    check(|n, sound| {
        fx.set(1.0 + n as f32 * 0.5, 1_000.0 * (n + 1) as f32, 0.7)
            .unwrap();
        fx.process(sound);
        if n == 30 {
            fx.reset();
        }
    });
}

#[test]
fn multiband_compressor() {
    let mut fx = MultibandCompressor::new(48_000.0, 2, &[200.0, 3_000.0], 2.0);
    check(|n, [left, right]| {
        fx.set_crossover(0, 100.0 + n as f32 * 10.0);
        fx.set_solo(1, n % 4 == 0);
        fx.bands_mut()[0].set_threshold_db(-(n as f32));
        fx.process_stereo(left, right);
        if n == 30 {
            fx.reset();
        }
    });
}

#[test]
fn dynamic_eq() {
    let mut fx = DynamicEq::new(48_000.0, 2, 3);
    check(|n, [left, right]| {
        fx.set_band(
            n % 3,
            DynamicBand {
                hz: 100.0 * (n + 1) as f32,
                ..Default::default()
            },
        );
        fx.set_listen((n % 7 == 0).then_some(1));
        fx.process_stereo(left, right);
        if n == 30 {
            fx.reset();
        }
    });
}

#[test]
fn expander() {
    let mut fx = Expander::new(48_000.0, 2, 2.0);
    check(|n, [left, right]| {
        fx.set_threshold_db(-(n as f32));
        fx.set_release_ms(n as f32);
        fx.process_stereo(left, right);
        if n == 30 {
            fx.reset();
        }
    });
}

#[test]
fn transient_shaper() {
    let mut fx = TransientShaper::new(48_000.0);
    check(|n, [left, right]| {
        fx.set_attack_db(n as f32 - 20.0);
        fx.set_sustain_db(20.0 - n as f32);
        fx.process_stereo(left, right);
        if n == 30 {
            fx.reset();
        }
    });
}

#[test]
fn deesser() {
    let mut fx = DeEsser::new(48_000.0, 2);
    check(|n, [left, right]| {
        fx.set_frequency(2_000.0 + n as f32 * 200.0);
        fx.set_range_db(n as f32);
        fx.set_listen(n % 7 == 0);
        fx.process_stereo(left, right);
        if n == 30 {
            fx.reset();
        }
    });
}

#[test]
fn tape() {
    let mut fx = Tape::default();
    fx.prepare(48_000.0, 2);
    check(|n, sound| {
        let v = n as f32 / 40.0;
        fx.set(v, 1.0 - v, v).unwrap();
        fx.set_speed(if n % 2 == 0 {
            TapeSpeed::Home
        } else {
            TapeSpeed::Cassette
        });
        fx.process(sound);
        if n == 30 {
            fx.reset();
        }
    });
}
