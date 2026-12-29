//! Modulation and space effects: [`Chorus`], [`Flanger`], [`Phaser`],
//! [`Tremolo`], [`RingModulator`], [`Bitcrusher`], [`Tape`], [`StereoDelay`],
//! [`Reverb`] and [`ConvolutionReverb`], a [`Vocoder`], and a speaker cabinet
//! ([`CabinetStage`]).
//!
//! Every effect:
//! * allocates in `prepare` and never on the audio thread;
//! * smooths its settings internally, so they can change every block (or
//!   every frame) without zipper noise;
//! * processes one frame at a time ([`Chorus::process_frame`]) or planar
//!   channel slices ([`Chorus::process`]) with identical results
//!   ([`ConvolutionReverb`] and [`CabinetStage`] work in blocks, so they have
//!   only `process`);
//! * is stereo-aware: the ones that sweep or echo turn mono in into a wider
//!   stereo out when the frame has two channels.

mod bitcrusher;
mod cabinet;
mod chorus;
mod convolution;
mod delay;
mod flanger;
mod phaser;
mod reverb;
mod ring_mod;
mod stereo_delay;
mod tape;
mod tremolo;
mod vocoder;

pub use bitcrusher::Bitcrusher;
pub use cabinet::{CabinetIr, CabinetStage, IrLevel, IrOptions, ir_response};
pub use chorus::Chorus;
pub use convolution::{ConvolutionReverb, Impulse, ImpulseError};
pub use delay::DelayLine;
pub use flanger::Flanger;
pub use phaser::Phaser;
pub use reverb::Reverb;
pub use ring_mod::RingModulator;
pub use stereo_delay::{DelaySettings, StereoDelay};
pub use tape::{Tape, TapeSpeed};
pub use tremolo::{Tremolo, TremoloShape};
pub use vocoder::Vocoder;

use std::fmt;

/// Most channels an effect processes. Extra channels pass through.
pub const MAX_FX_CHANNELS: usize = 8;

/// A setting outside its documented range. The effect keeps its old settings.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct OutOfRange;

impl fmt::Display for OutOfRange {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("effect setting out of range")
    }
}

impl std::error::Error for OutOfRange {}

fn in_ranges(values: &[f32], ranges: &[(f32, f32)]) -> Result<(), OutOfRange> {
    if values
        .iter()
        .zip(ranges)
        .all(|(v, (lo, hi))| v.is_finite() && (*lo..=*hi).contains(v))
    {
        Ok(())
    } else {
        Err(OutOfRange)
    }
}

/// Zero for NaN, infinities and denormal-range values.
#[inline]
pub(crate) fn flush(x: f32) -> f32 {
    if x.is_finite() && x.abs() > 1e-20 {
        x
    } else {
        0.0
    }
}

/// A sine LFO kept as a phase in turns (0..1). In double precision: at 0.01 Hz
/// a sample moves it so little that `f32` steps ran up to 8% off speed.
#[derive(Debug, Clone, Copy, Default)]
pub(crate) struct Lfo {
    phase: f64,
}

impl Lfo {
    #[inline]
    fn at(&self, offset_turns: f32) -> f32 {
        ((self.phase as f32 + offset_turns) * std::f32::consts::TAU).sin()
    }
    #[inline]
    fn advance(&mut self, hz: f32, sr: f32) {
        self.phase += f64::from(hz) / f64::from(sr);
        self.phase -= self.phase.floor();
    }
}

/// Runs `frame` over planar channel slices, one frame at a time.
fn for_each_frame<C: AsMut<[f32]>>(channels: &mut [C], mut frame: impl FnMut(&mut [f32])) {
    let count = channels.len().min(MAX_FX_CHANNELS);
    if count == 0 {
        return;
    }
    let frames = channels[..count]
        .iter_mut()
        .map(|c| c.as_mut().len())
        .min()
        .unwrap_or(0);
    let mut f = [0.0f32; MAX_FX_CHANNELS];
    for i in 0..frames {
        for (c, ch) in channels[..count].iter_mut().enumerate() {
            f[c] = ch.as_mut()[i];
        }
        frame(&mut f[..count]);
        for (c, ch) in channels[..count].iter_mut().enumerate() {
            ch.as_mut()[i] = f[c];
        }
    }
}

/// A test tone at 48 kHz.
#[cfg(test)]
pub(crate) fn sine(n: usize, hz: f32, amplitude: f32) -> Vec<f32> {
    let step = std::f64::consts::TAU * f64::from(hz) / 48_000.0;
    (0..n)
        .map(|i| amplitude * (step * i as f64).sin() as f32)
        .collect()
}

/// How much of `x` (at 48 kHz) is at `hz`. Give it whole cycles.
#[cfg(test)]
pub(crate) fn amplitude_at(x: &[f32], hz: f32) -> f32 {
    let step = std::f64::consts::TAU * f64::from(hz) / 48_000.0;
    let (mut re, mut im) = (0.0, 0.0);
    for (i, &v) in x.iter().enumerate() {
        re += f64::from(v) * (step * i as f64).cos();
        im += f64::from(v) * (step * i as f64).sin();
    }
    (2.0 * re.hypot(im) / x.len() as f64) as f32
}

#[cfg(test)]
pub(crate) fn noise(n: usize, seed: u32) -> Vec<f32> {
    let mut s = seed;
    (0..n)
        .map(|_| {
            s = s.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            (s >> 8) as f32 / (1u32 << 23) as f32 - 1.0
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn slow_lfos_keep_time() {
        for sr in [48_000.0f32, 192_000.0] {
            let mut lfo = Lfo::default();
            // three quarters of a turn at 0.01 Hz takes 75 s
            for _ in 0..(75.0 * sr) as usize {
                lfo.advance(0.01, sr);
            }
            assert!((lfo.phase - 0.75).abs() < 1e-5, "{sr}: {}", lfo.phase);
        }
    }
}
