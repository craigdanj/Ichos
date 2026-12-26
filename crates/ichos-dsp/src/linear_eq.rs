//! An EQ that changes levels and nothing else: every frequency is delayed by
//! the same time, so waves keep their shape and layers of a mix stay aligned.
//!
//! The price is latency, and a faint echo *before* sharp sounds when bands are
//! narrow and deep. Ordinary EQs ([`EqBand`]) have neither: this one is for
//! mastering, parallel processing and splitting into bands.
//!
//! ```
//! use ichos_dsp::{EqBand, EqShape, LinearPhaseEq};
//!
//! let rate = 48_000.0;
//! let mut air = EqBand::new();
//! air.set(EqShape::HighShelf, 10_000.0, 0.7, 3.0, rate);
//! let mut eq = LinearPhaseEq::new(4096, 2, rate)?;
//! eq.set_bands(&[air]);
//! let (mut left, mut right) = (vec![0.0f32; 512], vec![0.0f32; 512]);
//! eq.process(&mut [&mut left, &mut right]);
//! // report eq.latency() to the host
//! # Ok::<(), ichos_dsp::FftError>(())
//! ```

use crate::{Complex32, EqBand, FftError};
use realfft::{ComplexToReal, RealFftPlanner, RealToComplex};
use std::f32::consts::PI;
use std::sync::Arc;

/// An EQ with a delay that's the same for all frequencies.
///
/// Changing the curve is real-time safe and glides, so knobs can move while it
/// plays.
#[derive(Clone)]
pub struct LinearPhaseEq {
    size: usize,
    sample_rate: f64,
    forward: Arc<dyn RealToComplex<f32>>,
    inverse: Arc<dyn ComplexToReal<f32>>,
    /// The curve in use, and the one to change to.
    now: Vec<Complex32>,
    next: Vec<Complex32>,
    changing: bool,
    /// By channel: the last `size` samples in, and half as many to go out.
    input: Vec<Vec<f32>>,
    output: Vec<Vec<f32>>,
    fill: usize,
    window: Vec<f32>,
    spectrum: Vec<Complex32>,
    work: Vec<Complex32>,
    time: Vec<f32>,
    faded: Vec<f32>,
    scratch: Vec<Complex32>,
}

impl std::fmt::Debug for LinearPhaseEq {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("LinearPhaseEq")
            .field("size", &self.size)
            .field("channels", &self.input.len())
            .finish_non_exhaustive()
    }
}

impl LinearPhaseEq {
    /// `size`, a power of two from 64 to 32768, sets how fine the curve can be
    /// in the lows, and the latency, three quarters of it: 4096 (64 ms at
    /// 48 kHz) follows curves down to about 100 Hz, 16384 down to 25 Hz. Starts
    /// flat. Allocates.
    pub fn new(size: usize, channels: usize, sample_rate: f64) -> Result<Self, FftError> {
        if !size.is_power_of_two() || !(64..=32_768).contains(&size) {
            return Err(FftError::InvalidSize(size));
        }
        let mut planner = RealFftPlanner::<f32>::new();
        let forward = planner.plan_fft_forward(size);
        let inverse = planner.plan_fft_inverse(size);
        let scratch = forward.get_scratch_len().max(inverse.get_scratch_len());
        let (half, bins) = (size / 2, size / 2 + 1);
        let channels = channels.max(1);
        let mut eq = Self {
            size,
            sample_rate,
            now: vec![Complex32::default(); bins],
            next: vec![Complex32::default(); bins],
            changing: false,
            input: vec![vec![0.0; size]; channels],
            output: vec![vec![0.0; half]; channels],
            fill: 0,
            // the kernel is half as long as a transform, so results don't wrap
            window: (0..=half)
                .map(|i| 0.5 - 0.5 * (2.0 * PI * i as f32 / half as f32).cos())
                .collect(),
            spectrum: vec![Complex32::default(); bins],
            work: vec![Complex32::default(); bins],
            time: vec![0.0; size],
            faded: vec![0.0; size],
            scratch: vec![Complex32::default(); scratch],
            forward,
            inverse,
        };
        eq.set_curve(|_| 0.0);
        eq.now.clone_from(&eq.next);
        eq.changing = false;
        Ok(eq)
    }

    /// Samples the output is late: report it to the host.
    pub fn latency(&self) -> usize {
        self.size / 2 + self.size / 4
    }

    /// Sets the curve: `db` gives the level for a frequency in Hz. Takes a
    /// transform's time and a call for each of `size / 2` frequencies, so call
    /// it when something changed, at most once a block. Real-time safe if `db`
    /// is.
    pub fn set_curve(&mut self, db: impl Fn(f32) -> f32) {
        let (size, half) = (self.size, self.size / 2);
        let step = self.sample_rate as f32 / size as f32;
        for (k, c) in self.next.iter_mut().enumerate() {
            let gain = crate::db_to_gain(db(k as f32 * step).min(60.0));
            // delayed to the middle of the kernel, a quarter of the way round
            let turn = -PI / 2.0 * (k % 4) as f32;
            let gain = if gain.is_finite() { gain } else { 1.0 };
            *c = Complex32::new(turn.cos().round() * gain, turn.sin().round() * gain);
        }
        self.next[0].im = 0.0;
        self.next[half].im = 0.0;
        // lengths match by construction, so these can't fail
        let _ =
            self.inverse
                .process_with_scratch(&mut self.next, &mut self.time, &mut self.scratch);
        // there, and once more on the way back
        let scale = 1.0 / (size as f32 * size as f32);
        for (i, t) in self.time.iter_mut().enumerate() {
            *t *= self.window.get(i).copied().unwrap_or(0.0) * scale;
        }
        let _ =
            self.forward
                .process_with_scratch(&mut self.time, &mut self.next, &mut self.scratch);
        self.changing = true;
    }

    /// Sets the curve to what these bands do one after another.
    pub fn set_bands(&mut self, bands: &[EqBand]) {
        let rate = self.sample_rate;
        self.set_curve(|hz| bands.iter().map(|b| b.response_db(hz, rate)).sum());
    }

    /// Forgets the sound so far.
    pub fn reset(&mut self) {
        let all = self.input.iter_mut().chain(&mut self.output);
        all.for_each(|c| c.fill(0.0));
        self.fill = 0;
    }

    /// Filters a block in place: one slice per channel, as long as each other.
    /// Channels beyond those it was made for are left alone.
    pub fn process(&mut self, channels: &mut [&mut [f32]]) {
        let count = channels.len().min(self.input.len());
        let channels = &mut channels[..count];
        let frames = channels.iter().map(|c| c.len()).min().unwrap_or(0);
        let half = self.size / 2;
        let mut start = 0;
        while start < frames {
            let end = frames.min(start + half - self.fill);
            let into = self.fill..self.fill + end - start;
            for ((c, input), output) in channels.iter_mut().zip(&mut self.input).zip(&self.output) {
                let part = &mut c[start..end];
                input[half + into.start..half + into.end].copy_from_slice(part);
                part.copy_from_slice(&output[into.clone()]);
            }
            self.fill = into.end;
            start = end;
            if self.fill == half {
                self.fill = 0;
                for channel in 0..self.input.len() {
                    self.transform(channel);
                }
                if self.changing {
                    std::mem::swap(&mut self.now, &mut self.next);
                    self.changing = false;
                }
            }
        }
    }

    pub fn process_stereo(&mut self, left: &mut [f32], right: &mut [f32]) {
        self.process(&mut [left, right]);
    }

    fn transform(&mut self, channel: usize) {
        let half = self.size / 2;
        let input = &mut self.input[channel];
        self.time.copy_from_slice(input);
        input.copy_within(half.., 0);
        let _ = self.forward.process_with_scratch(
            &mut self.time,
            &mut self.spectrum,
            &mut self.scratch,
        );
        let mut filter = |curve: &[Complex32], out: &mut Vec<f32>| {
            for ((w, x), h) in self.work.iter_mut().zip(&self.spectrum).zip(curve) {
                *w = x * h;
            }
            self.work[0].im = 0.0;
            self.work[half].im = 0.0;
            let _ = self
                .inverse
                .process_with_scratch(&mut self.work, out, &mut self.scratch);
        };
        filter(&self.now, &mut self.time);
        let out = &mut self.output[channel];
        out.copy_from_slice(&self.time[half..]);
        if self.changing {
            filter(&self.next, &mut self.faded);
            for (i, (o, new)) in out.iter_mut().zip(&self.faded[half..]).enumerate() {
                *o += (new - *o) * (i as f32 + 0.5) / half as f32;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::EqShape;

    const RATE: f64 = 48_000.0;

    fn band(shape: EqShape, hz: f32, q: f32, db: f32) -> EqBand {
        let mut b = EqBand::new();
        b.set(shape, hz, q, db, RATE);
        b
    }

    #[test]
    fn flat_is_only_a_delay() {
        let mut eq = LinearPhaseEq::new(256, 2, RATE).unwrap();
        let x = crate::fx::noise(3000, 4);
        let (mut l, mut r) = (x.clone(), x.clone());
        for (l, r) in l.chunks_mut(77).zip(r.chunks_mut(77)) {
            eq.process_stereo(l, r);
        }
        let late = eq.latency();
        for i in late..3000 {
            assert!((l[i] - x[i - late]).abs() < 2e-6 && l[i] == r[i]);
        }
        assert!(LinearPhaseEq::new(100, 1, RATE).is_err());
    }

    #[test]
    fn tones_get_the_curves_level_and_the_same_delay() {
        let bands = [
            band(EqShape::Bell, 1000.0, 1.0, 6.0),
            band(EqShape::HighShelf, 8000.0, 0.7, -9.0),
            band(EqShape::LowShelf, 200.0, 0.7, 4.0),
        ];
        let mut eq = LinearPhaseEq::new(4096, 1, RATE).unwrap();
        eq.set_bands(&bands);
        let late = eq.latency();
        for hz in [100.0, 300.0, 1000.0, 3000.0, 9000.0, 20_000.0f32] {
            let db: f32 = bands.iter().map(|b| b.response_db(hz, RATE)).sum();
            let gain = crate::db_to_gain(db);
            let tone = |i: usize| {
                (i as f64 * f64::from(hz) / RATE * 2.0 * std::f64::consts::PI).sin() as f32
            };
            let mut x: Vec<f32> = (0..12_000).map(tone).collect();
            eq.reset();
            eq.process(&mut [&mut x]);
            for (i, x) in x.iter().enumerate().skip(late + 4096) {
                let want = tone(i - late) * gain;
                assert!((x - want).abs() < 0.02 * gain, "{hz} {i}: {x} {want}");
            }
        }
    }

    #[test]
    fn the_curve_can_move_while_it_plays() {
        let mut eq = LinearPhaseEq::new(1024, 1, RATE).unwrap();
        let mut out = Vec::new();
        for block in 0..200 {
            if block > 20 {
                let db = -((block - 20) as f32 * 0.2).min(24.0);
                eq.set_curve(|_| db);
            }
            let mut x: Vec<f32> = (0..128)
                .map(|i| ((block * 128 + i) as f32 * 0.05).sin())
                .collect();
            eq.process(&mut [&mut x]);
            out.extend(x);
        }
        // no jumps: a wave this slow moves by 0.05 at most
        let jump = |w: &[f32]| (w[1] - w[0]).abs();
        let worst = out[eq.latency()..]
            .windows(2)
            .map(jump)
            .skip(1)
            .fold(0.0, f32::max);
        assert!(worst < 0.055, "{worst}");
        let end = out[24_000..].iter().fold(0.0f32, |m, x| m.max(x.abs()));
        assert!((end - 0.063).abs() < 0.002, "{end}");
    }
}
