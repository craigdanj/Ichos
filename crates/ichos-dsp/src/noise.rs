//! White, pink and brown noise.
//!
//! Pink noise falls 3 dB per octave (equal energy per octave). Here it is
//! white noise through a cascade of first-order sections whose poles and
//! zeros interleave every factor of 3 in frequency, laid out relative to
//! the sample rate. The top sections were placed by a minimax search, so
//! the slope holds to within ±0.16 dB from 10 Hz to 0.4 × the sample rate
//! (20 kHz at 48 kHz, ±0.06 dB at 192 kHz). Right at Nyquist any digital
//! filter's slope has to flatten.
//!
//! Brown (red) noise falls 6 dB per octave: the pink filter twice, so it
//! holds its slope within ±0.32 dB over the same range (a plain leaky
//! integrator runs about 0.6 dB hot by 12 kHz at 48 kHz), and levels off
//! below 1 Hz rather than wandering.
//!
//! Every colour is scaled to the same RMS, 0.25 (−12 dBFS), so switching
//! between them keeps the level. The generator is a seeded xorshift:
//! deterministic, and two instances with different seeds are uncorrelated.
//!
//! ```
//! use ichos_dsp::noise::{Noise, NoiseColor};
//!
//! let mut noise = Noise::new(NoiseColor::Pink, 48_000.0);
//! let mut buf = [0.0f32; 64];
//! noise.fill(&mut buf);
//! assert!(buf.iter().all(|s| s.abs() < 4.0));
//! ```

use std::f64::consts::TAU;

/// The spectrum of a [`Noise`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
#[non_exhaustive]
pub enum NoiseColor {
    /// Flat: equal energy per Hz.
    #[default]
    White,
    /// −3 dB/octave: equal energy per octave.
    Pink,
    /// −6 dB/octave.
    Brown,
}

/// The RMS every colour is scaled to.
const LEVEL: f64 = 0.25;
/// Most first-order sections the pink filter uses (enough for 1 Hz at
/// 384 kHz).
const MAX_SECTIONS: usize = 16;

/// A noise generator.
#[derive(Debug, Clone)]
pub struct Noise {
    color: NoiseColor,
    state: u32,
    sample_rate: f64,
    /// pink: (pole, zero) of each section and its state
    sections: [(f64, f64); MAX_SECTIONS],
    count: usize,
    /// pink filter state, and the second pass for brown
    x1: [[f64; MAX_SECTIONS]; 2],
    y1: [[f64; MAX_SECTIONS]; 2],
    /// output gain giving `LEVEL` RMS, per colour
    gain: [f64; 3],
}

impl Noise {
    /// A generator of `color` at `sample_rate`, seeded with 1.
    pub fn new(color: NoiseColor, sample_rate: f64) -> Self {
        let sample_rate = sample_rate as f32;
        let mut n = Self {
            color,
            state: 1,
            sample_rate: 0.0,
            sections: [(0.0, 0.0); MAX_SECTIONS],
            count: 0,
            x1: [[0.0; MAX_SECTIONS]; 2],
            y1: [[0.0; MAX_SECTIONS]; 2],
            gain: [0.0; 3],
        };
        n.set_sample_rate(f64::from(sample_rate));
        n
    }

    pub fn color(&self) -> NoiseColor {
        self.color
    }

    /// Changes colour; filter state carries on, so it doesn't click.
    pub fn set_color(&mut self, color: NoiseColor) {
        self.color = color;
    }

    /// Restarts the sequence: the same seed gives the same noise. Zero is
    /// replaced by 1 (xorshift can't leave 0).
    pub fn seed(&mut self, seed: u32) {
        self.state = seed.max(1);
    }

    /// Redesigns the pink and brown filters. Doesn't allocate.
    pub fn set_sample_rate(&mut self, sample_rate: f64) {
        let sample_rate = sample_rate as f32;
        let fs = f64::from(sample_rate.max(1000.0));
        self.sample_rate = fs;
        let pole = |hz: f64| (-TAU * hz / fs).exp();
        // the top section: a lone pole (its zero would sit far past Nyquist)
        self.sections[0] = (pole(0.329_227 * fs), 0.0);
        let mut count = 1;
        let mut f = 0.15 * fs;
        while f > 1.0 && count < MAX_SECTIONS {
            self.sections[count] = (pole(f), pole(f * 3f64.sqrt()));
            count += 1;
            f /= 3.0;
        }
        self.count = count;
        // RMS of unit-variance white through each filter, from its power
        // spectrum (log-spaced, so the low end counts properly)
        let white_rms = (1.0f64 / 3.0).sqrt(); // uniform in ±1
        let power = |h: &dyn Fn(f64) -> f64| {
            let (lo, n) = (1e-7f64, 4000);
            let ratio = (0.5 / lo).powf(1.0 / f64::from(n));
            let mut sum = 2.0 * lo * h(lo * fs); // 0..lo, flat this close to DC
            let mut a = lo;
            for _ in 0..n {
                let b = a * ratio;
                let m = (a * b).sqrt();
                sum += (b - a) * h(m * fs) * 2.0;
                a = b;
            }
            sum
        };
        let pink = |hz: f64| self.pink_power(hz);
        let brown = |hz: f64| self.pink_power(hz).powi(2);
        // a flat spectrum integrates to 1 over 0..0.5 (times 2)
        self.gain = [
            LEVEL / white_rms,
            LEVEL / (white_rms * power(&pink).sqrt()),
            LEVEL / (white_rms * power(&brown).sqrt()),
        ];
        self.reset();
    }

    /// |H|² of the pink filter at `hz`.
    fn pink_power(&self, hz: f64) -> f64 {
        let w = TAU * hz / self.sample_rate;
        let (c, s) = (w.cos(), w.sin());
        let mut p = 1.0;
        for &(pole, zero) in &self.sections[..self.count] {
            let num = (1.0 - zero * c).powi(2) + (zero * s).powi(2);
            let den = (1.0 - pole * c).powi(2) + (pole * s).powi(2);
            p *= num / den;
        }
        p
    }

    /// Clears the filters (the sequence carries on).
    pub fn reset(&mut self) {
        self.x1 = [[0.0; MAX_SECTIONS]; 2];
        self.y1 = [[0.0; MAX_SECTIONS]; 2];
    }

    /// Uniform white noise in ±1.
    #[inline]
    fn white(&mut self) -> f64 {
        let mut x = self.state;
        x ^= x << 13;
        x ^= x >> 17;
        x ^= x << 5;
        self.state = x;
        f64::from(x) / f64::from(u32::MAX) * 2.0 - 1.0
    }

    /// The next sample.
    #[inline]
    pub fn next_sample(&mut self) -> f32 {
        let w = self.white();
        // both passes always run, so switching colour is seamless
        let mut v = [w; 3];
        for pass in 0..2 {
            let mut x = v[pass];
            for i in 0..self.count {
                let (pole, zero) = self.sections[i];
                let y = x - zero * self.x1[pass][i] + pole * self.y1[pass][i];
                self.x1[pass][i] = x;
                self.y1[pass][i] = y;
                x = y;
            }
            v[pass + 1] = x;
        }
        let out = match self.color {
            NoiseColor::White => w * self.gain[0],
            NoiseColor::Pink => v[1] * self.gain[1],
            NoiseColor::Brown => v[2] * self.gain[2],
        };
        out as f32
    }

    /// Fills `buf` with noise.
    pub fn fill(&mut self, buf: &mut [f32]) {
        for s in buf {
            *s = self.next_sample();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fft::{Complex32, Fft};

    /// Averaged power spectrum of `n` blocks of 4096 (Hann windowed), in dB.
    fn spectrum(noise: &mut Noise, blocks: usize) -> Vec<f64> {
        let size = 4096;
        let mut fft = Fft::new(size).unwrap();
        let mut acc = vec![0.0f64; size / 2];
        for _ in 0..size * 4 {
            noise.next_sample();
        }
        for _ in 0..blocks {
            let mut d: Vec<Complex32> = (0..size)
                .map(|i| {
                    let w = 0.5 - 0.5 * (std::f32::consts::TAU * i as f32 / size as f32).cos();
                    Complex32::new(noise.next_sample() * w, 0.0)
                })
                .collect();
            fft.forward(&mut d).unwrap();
            for (a, c) in acc.iter_mut().zip(&d) {
                *a += f64::from(c.norm_sqr());
            }
        }
        acc.iter()
            .map(|p| 10.0 * (p / blocks as f64).log10())
            .collect()
    }

    #[test]
    fn pink_filter_holds_minus_3_db_per_octave() {
        // (brown is this squared: twice the deviation)
        for sr in [44_100.0f32, 48_000.0, 96_000.0, 192_000.0] {
            let noise = Noise::new(NoiseColor::Pink, f64::from(sr));
            let hi = (0.4 * f64::from(sr)).min(20_000.0);
            let dev: Vec<f64> = (0..=2000)
                .map(|i| 10.0 * (hi / 10.0f64).powf(f64::from(i) / 2000.0))
                .map(|f| 10.0 * noise.pink_power(f).log10() + 10.0 * f.log10())
                .collect();
            let (lo, hi) = dev
                .iter()
                .fold((f64::MAX, f64::MIN), |(a, b), &d| (a.min(d), b.max(d)));
            let limit = if sr >= 192_000.0 { 0.06 } else { 0.16 };
            assert!((hi - lo) / 2.0 < limit, "{sr}: ±{:.3} dB", (hi - lo) / 2.0);
        }
    }

    #[test]
    fn generated_spectra_follow_their_filters() {
        // octave bands of the generated noise against the same bands of the
        // filter's analytic response, relative to the lowest band
        let bin = |hz: f64| (hz / 48_000.0 * 4096.0).round() as usize;
        let lows = [250.0, 500.0, 1000.0, 2000.0, 4000.0, 8000.0];
        for color in [NoiseColor::White, NoiseColor::Pink, NoiseColor::Brown] {
            let mut noise = Noise::new(color, 48_000.0);
            let response = |hz: f64| match color {
                NoiseColor::White => 1.0,
                NoiseColor::Pink => noise.pink_power(hz),
                NoiseColor::Brown => noise.pink_power(hz).powi(2),
            };
            let analytic: Vec<f64> = lows
                .iter()
                .map(|&lo| {
                    10.0 * (bin(lo)..bin(2.0 * lo))
                        .map(|b| response(b as f64 * 48_000.0 / 4096.0))
                        .sum::<f64>()
                        .log10()
                })
                .collect();
            let spec = spectrum(&mut noise, 400);
            let measured: Vec<f64> = lows
                .iter()
                .map(|&lo| {
                    10.0 * spec[bin(lo)..bin(2.0 * lo)]
                        .iter()
                        .map(|d| 10f64.powf(d / 10.0))
                        .sum::<f64>()
                        .log10()
                })
                .collect();
            for i in 1..lows.len() {
                let (m, a) = (measured[i] - measured[0], analytic[i] - analytic[0]);
                assert!(
                    (m - a).abs() < 0.15,
                    "{color:?} band {i}: {m:.2} vs {a:.2} dB"
                );
            }
        }
    }

    #[test]
    fn every_colour_has_the_same_level() {
        for sr in [44_100.0f32, 96_000.0] {
            for color in [NoiseColor::White, NoiseColor::Pink, NoiseColor::Brown] {
                let mut noise = Noise::new(color, f64::from(sr));
                let n = 2_000_000;
                for _ in 0..n / 4 {
                    noise.next_sample();
                }
                let rms = ((0..n)
                    .map(|_| f64::from(noise.next_sample()).powi(2))
                    .sum::<f64>()
                    / f64::from(n))
                .sqrt();
                assert!(
                    (rms / LEVEL - 1.0).abs() < 0.05,
                    "{color:?} at {sr}: RMS {rms:.3}"
                );
            }
        }
    }

    #[test]
    fn seeds_repeat_and_differ() {
        let mut a = Noise::new(NoiseColor::White, 48_000.0);
        let mut b = Noise::new(NoiseColor::White, 48_000.0);
        a.seed(7);
        b.seed(7);
        assert!((0..100).all(|_| a.next_sample() == b.next_sample()));
        b.seed(8);
        let n = 100_000;
        let corr: f64 = (0..n)
            .map(|_| f64::from(a.next_sample()) * f64::from(b.next_sample()))
            .sum::<f64>()
            / n as f64;
        assert!(corr.abs() / (LEVEL * LEVEL) < 0.02, "correlation {corr}");
    }
}
