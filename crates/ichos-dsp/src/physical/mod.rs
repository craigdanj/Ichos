//! Physical modelling: strings, tubes, and ringing bars and bodies.
//!
//! A sampler plays back what an instrument did. A physical model works out what
//! it would do: it has a string or a column of air, you pluck it or blow it,
//! and the sound follows. So every note answers to how it's played, and one
//! small model covers the whole keyboard.
//!
//! These are the parts, to put together into an instrument:
//!
//! | Part | What it is | Good for |
//! |---|---|---|
//! | [`ModelString`] | a string to pluck, strike or feed | guitar, harp, bass, clavinet |
//! | [`Tube`] | a column of air | the body of a wind instrument, a drain pipe |
//! | [`Reed`] | what blows a tube shut at one end | clarinet |
//! | [`Jet`] | what blows a tube open at both | flute, recorder, organ pipe |
//! | [`ModalBody`] | anything solid that rings, in one of seven [`Shape`]s or your own | marimba, bells, drums, a guitar's body |
//!
//! How strings and tubes work: a wave runs along, bounces off the end and
//! comes back. A delay line as long as the round trip does the same thing, and
//! a small filter in the loop takes away what each trip loses. This is
//! called a digital waveguide.
//!
//! Solid things don't need that. A bar or a bell shakes in a few ways at once,
//! each a pure tone that dies away by itself, so [`ModalBody`] simply adds up
//! those tones. This is called modal synthesis.
//!
//! Every part allocates in `new` only, and stays in tune: the filters in a loop
//! hold the wave up a little, and that time is taken off the delay line.

mod modal;
mod string;
mod tube;

pub use modal::{BodySettings, MAX_SHAPE_MODES, ModalBody, Mode, Shape, guitar_body};
pub use string::{ModelString, StringSettings};
pub use tube::{Jet, Reed, Tube, TubeMouth, TubeSettings};

use crate::DelayLine;
use std::f64::consts::TAU;

/// The frequency at which the "high" fade times are given, in Hz.
const HIGH_HZ: f64 = 5_000.0;

/// The most a loop may give back of what goes in. At 1 it would ring for ever,
/// and a constant offset inside it would never leave.
const MOST_GAIN: f64 = 0.999_99;

/// What a wave loses on each trip round a loop: a one-pole low-pass filter,
/// since real strings and tubes lose their highs first.
#[derive(Debug, Clone, Copy, Default)]
struct LoopLoss {
    /// How much of the input comes through at once, gain included.
    direct: f32,
    /// How much of the last output is kept: 0 loses all frequencies alike.
    keep: f32,
    last: f32,
}

impl LoopLoss {
    /// Sets the filter for a loop that goes round `loops_per_second` times, so
    /// that a sound at that frequency fades by 60 dB in `low_s` seconds and one
    /// at [`HIGH_HZ`] in `high_s`.
    fn set_fade(&mut self, loops_per_second: f64, low_s: f64, high_s: f64, sample_rate: f64) {
        // the high point must sit well above the note to tell the two apart
        let high_hz = HIGH_HZ.max(2.0 * loops_per_second).min(0.45 * sample_rate);
        // -60 dB is a factor of a thousand, shared out over all the trips
        let per_trip = |seconds: f64| 10f64.powf(-3.0 / (loops_per_second * seconds));
        let low = per_trip(low_s);
        // how much more is lost up there: 1 is no more than below
        let ratio = (per_trip(high_s) / low).min(1.0);
        // Solve |H(high)| / |H(0)| = ratio for the filter's pole, where
        // |H(w)|² = (1 - a)² / (1 - 2a·cos w + a²). It's a quadratic in a.
        let r2 = ratio * ratio;
        let (p, q) = (1.0 - r2 * (TAU * high_hz / sample_rate).cos(), 1.0 - r2);
        let a = if q < 1e-9 {
            0.0
        } else {
            (p - (p * p - q * q).max(0.0).sqrt()) / q
        };
        // the filter already takes a trace off the note itself: give it back
        let cos = (TAU * loops_per_second / sample_rate).cos();
        let at_note = (1.0 - a) / (1.0 - 2.0 * a * cos + a * a).sqrt();
        let gain = (low / at_note).min(MOST_GAIN);
        self.keep = a as f32;
        self.direct = (gain * (1.0 - a)) as f32;
    }

    /// How long it holds up a wave of `w` radians per sample, in samples.
    fn delay(&self, w: f64) -> f64 {
        let a = f64::from(self.keep);
        (a * w.sin()).atan2(1.0 - a * w.cos()) / w
    }

    #[inline]
    fn process(&mut self, x: f32) -> f32 {
        self.last = crate::fx::flush(self.direct * x + self.keep * self.last);
        self.last
    }
}

/// Samples used to read between samples.
const TAPS: usize = 8;

/// Reads a delay line between its samples.
///
/// Inside a loop the reading is repeated hundreds of times a second, so a
/// simple interpolator, which dulls the sound a little each time, would make
/// some notes much duller than their neighbours. This one uses eight samples
/// (a seventh-order Lagrange polynomial through them) and loses a twentieth of
/// a dB at 10 kHz. It keeps no history, so the delay can move without clicks.
#[derive(Debug, Clone, Copy, Default)]
struct LoopTap {
    first: usize,
    weights: [f32; TAPS],
}

/// The shortest delay [`LoopTap`] reads, in samples.
const SHORTEST: f64 = (TAPS / 2) as f64;

impl LoopTap {
    /// Sets how old the sample to read is when the next one is written.
    fn set_delay(&mut self, samples: f64) {
        let samples = samples.max(SHORTEST);
        // the four samples on each side of the point are the most accurate
        let whole = samples.floor();
        self.first = whole as usize - TAPS / 2;
        // where the point lies, counted from the first of the eight
        let d = (TAPS / 2 - 1) as f64 + samples - whole;
        for (k, weight) in self.weights.iter_mut().enumerate() {
            let mut w = 1.0;
            for j in (0..TAPS).filter(|&j| j != k) {
                w *= (d - j as f64) / (k as f64 - j as f64);
            }
            *weight = w as f32;
        }
    }

    #[inline]
    fn read(&self, line: &DelayLine) -> f32 {
        self.weights
            .iter()
            .enumerate()
            .map(|(k, w)| w * line.tap(self.first + k))
            .sum()
    }
}

/// How long a finger, pick or hammer touches: 3 ms for the softest to 0.05 ms
/// for the hardest. The shorter the touch, the more highs it sets off.
fn contact_samples(hardness: f32, sample_rate: f64) -> f64 {
    let hardness = f64::from(within(hardness, 0.0, 1.0));
    (0.003 * (0.05f64 / 3.0).powf(hardness) * sample_rate).max(2.0)
}

/// Brings a setting into its range. Something that isn't a number becomes the
/// lowest.
fn within(x: f32, lowest: f32, highest: f32) -> f32 {
    if x.is_nan() {
        lowest
    } else {
        x.clamp(lowest, highest)
    }
}

/// Follows how loud something still rings, to know when it has fallen silent.
///
/// It looks for the peak in stretches of one wave of the lowest note, so a quiet
/// moment in the middle of a wave doesn't count as silence.
#[derive(Debug, Clone, Copy)]
struct Ringing {
    /// The peak of this stretch so far, and that of the last one.
    peak: f32,
    last: f32,
    stretch: u32,
    left: u32,
}

impl Ringing {
    fn new(sample_rate: f64, lowest_hz: f64) -> Self {
        let stretch = (sample_rate / lowest_hz) as u32 + 1;
        Self {
            peak: 0.0,
            last: 0.0,
            stretch,
            left: stretch,
        }
    }

    #[inline]
    fn follow(&mut self, x: f32) {
        self.peak = self.peak.max(x.abs());
        self.left -= 1;
        if self.left == 0 {
            self.left = self.stretch;
            self.last = self.peak;
            self.peak = 0.0;
        }
    }

    /// Still above -100 dBFS.
    fn is_active(&self) -> bool {
        self.peak.max(self.last) > 1e-5
    }

    fn reset(&mut self) {
        self.peak = 0.0;
        self.last = 0.0;
        self.left = self.stretch;
    }
}
