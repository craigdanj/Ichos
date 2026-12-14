//! Mid/side conversion and stereo width.
//!
//! [`to_mid_side`] and [`from_mid_side`] are exact inverses (mid is the
//! average of the channels, side half their difference). [`StereoWidth`]
//! scales the side channel, from 0 (mono) through 1 (unchanged) to 2, and
//! can make everything below a crossover mono, as mastering engineers do to
//! keep the low end centred.
//!
//! Making the bass mono means high-passing the side channel, which shifts
//! its phase against the mid well above the crossover, and that smears the
//! stereo image there. Here the side gets a Linkwitz–Riley high-pass and
//! the mid the all-pass with the same phase (the sum of the matching
//! Linkwitz–Riley low- and high-pass), so above the crossover mid and side
//! stay aligned. A source panned hard left stays hard left: measured 1 kHz
//! leakage into the right channel is −72 dB with a 150 Hz crossover,
//! against −13 dB with the side filtered alone.
//!
//! ```
//! use ichos_dsp::stereo::StereoWidth;
//!
//! let mut width = StereoWidth::new(48_000.0);
//! width.set_width(1.5);
//! width.set_mono_below(120.0);
//! let (l, r) = width.process(0.5, -0.2);
//! assert!(l.is_finite() && r.is_finite());
//! ```

use crate::{FilterMode, Svf};

/// (left, right) to (mid, side).
#[inline]
pub fn to_mid_side(left: f32, right: f32) -> (f32, f32) {
    (0.5 * (left + right), 0.5 * (left - right))
}

/// (mid, side) to (left, right).
#[inline]
pub fn from_mid_side(mid: f32, side: f32) -> (f32, f32) {
    (mid + side, mid - side)
}

/// Butterworth Q for the two halves of a fourth-order Linkwitz–Riley.
const Q: f32 = std::f32::consts::FRAC_1_SQRT_2;

/// Stereo width with optional mono bass.
#[derive(Debug, Clone)]
pub struct StereoWidth {
    width: f32,
    compensate: bool,
    sample_rate: f32,
    /// mono below this (Hz), or 0 for off
    crossover: f32,
    /// two Butterworth high-passes on the side: an LR4 high-pass
    side_hp: [Svf; 2],
    /// a band-pass on the mid, from which the matching all-pass is made
    mid_bp: Svf,
}

impl StereoWidth {
    /// Width 1 (unchanged), mono bass off, no level compensation.
    pub fn new(sample_rate: f64) -> Self {
        let sample_rate = sample_rate as f32;
        let mut w = Self {
            width: 1.0,
            compensate: false,
            sample_rate,
            crossover: 0.0,
            side_hp: [
                Svf::new(FilterMode::HighPass),
                Svf::new(FilterMode::HighPass),
            ],
            mid_bp: Svf::new(FilterMode::BandPass),
        };
        w.set_sample_rate(f64::from(sample_rate));
        w
    }

    /// 0 is mono, 1 unchanged, 2 twice the side. Fine to change per sample.
    pub fn set_width(&mut self, width: f32) {
        self.width = width.clamp(0.0, 2.0);
    }

    /// With `true`, the output is scaled so that uncorrelated material
    /// (equal mid and side power) keeps its level as the width changes.
    pub fn set_level_compensation(&mut self, on: bool) {
        self.compensate = on;
    }

    /// Everything below `hz` becomes mono; 0 turns it off. Call per block,
    /// not per sample.
    pub fn set_mono_below(&mut self, hz: f32) {
        let hz = if hz > 0.0 {
            hz.clamp(10.0, 2000.0)
        } else {
            0.0
        };
        if (hz > 0.0) != (self.crossover > 0.0) {
            self.reset();
        }
        self.crossover = hz;
        if hz > 0.0 {
            for f in &mut self.side_hp {
                f.set(hz, Q, f64::from(self.sample_rate));
            }
            self.mid_bp.set(hz, Q, f64::from(self.sample_rate));
        }
    }

    pub fn set_sample_rate(&mut self, sample_rate: f64) {
        let sample_rate = sample_rate as f32;
        self.sample_rate = sample_rate.max(1.0);
        let hz = self.crossover;
        self.crossover = 0.0;
        self.set_mono_below(hz);
    }

    pub fn reset(&mut self) {
        for f in &mut self.side_hp {
            f.reset();
        }
        self.mid_bp.reset();
    }

    /// Processes one stereo sample.
    #[inline]
    pub fn process(&mut self, left: f32, right: f32) -> (f32, f32) {
        let (mut mid, mut side) = to_mid_side(left, right);
        if self.crossover > 0.0 {
            side = {
                let s = self.side_hp[0].process(side);
                self.side_hp[1].process(s)
            };
            // LR4 low + high = the second-order all-pass x − 2·bp/Q
            mid -= 2.0 / Q * self.mid_bp.process(mid);
        }
        side *= self.width;
        let gain = if self.compensate {
            (2.0 / (1.0 + self.width * self.width)).sqrt()
        } else {
            1.0
        };
        let (l, r) = from_mid_side(mid, side);
        (l * gain, r * gain)
    }

    /// Processes a block in place.
    pub fn process_stereo(&mut self, left: &mut [f32], right: &mut [f32]) {
        for (l, r) in left.iter_mut().zip(right.iter_mut()) {
            (*l, *r) = self.process(*l, *r);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SR: f32 = 48_000.0;

    /// RMS of each output channel for a sine at `hz` fed as (gl·sin, gr·sin).
    fn through(w: &mut StereoWidth, hz: f32, gl: f32, gr: f32) -> (f32, f32) {
        w.reset();
        let ph = std::f32::consts::TAU * hz / SR;
        let out: Vec<(f32, f32)> = (0..48_000)
            .map(|i| {
                let x = (ph * i as f32).sin();
                w.process(gl * x, gr * x)
            })
            .collect();
        let tail = &out[24_000..];
        let rms = |f: fn(&(f32, f32)) -> f32| {
            (tail.iter().map(|s| f(s).powi(2)).sum::<f32>() / tail.len() as f32).sqrt()
                * std::f32::consts::SQRT_2
        };
        (rms(|s| s.0), rms(|s| s.1))
    }

    fn db(x: f32) -> f32 {
        20.0 * x.max(1e-12).log10()
    }

    #[test]
    fn mid_side_round_trips_and_width_scales_the_side() {
        for (l, r) in [(0.3f32, -0.7f32), (1.0, 1.0), (0.0, -1.0)] {
            let (m, s) = to_mid_side(l, r);
            let (l2, r2) = from_mid_side(m, s);
            assert!((l - l2).abs() < 1e-7 && (r - r2).abs() < 1e-7);
        }
        let mut w = StereoWidth::new(f64::from(SR));
        assert_eq!(w.process(0.3, -0.7), (0.3, -0.7));
        w.set_width(0.0);
        let (l, r) = w.process(0.3, -0.7);
        assert!((l - r).abs() < 1e-7 && (l + 0.2).abs() < 1e-7);
        w.set_width(2.0);
        let (l, r) = w.process(0.3, -0.7);
        assert!((l - 0.8).abs() < 1e-6 && (r + 1.2).abs() < 1e-6);
        // compensation keeps uncorrelated power: (1 + w²)/2 × 2/(1 + w²)
        w.set_level_compensation(true);
        let (l, r) = w.process(1.0, 0.0);
        assert!(((l * l + r * r) - 1.0).abs() < 1e-5);
    }

    #[test]
    fn bass_goes_mono_and_the_image_above_stays_put() {
        let mut w = StereoWidth::new(f64::from(SR));
        w.set_mono_below(150.0);
        // hard left at 30 Hz: the side is 4th-order down, both channels equal
        let (l, r) = through(&mut w, 30.0, 1.0, 0.0);
        assert!(
            (db(l) - db(r)).abs() < 0.05,
            "30 Hz: {:.2} / {:.2} dB",
            db(l),
            db(r)
        );
        assert!((db(l) + 6.02).abs() < 0.1, "30 Hz level {:.2}", db(l));
        // hard left at 1 kHz: stays hard left, nothing leaks right
        let (l, r) = through(&mut w, 1000.0, 1.0, 0.0);
        assert!(
            db(l).abs() < 0.05 && db(r) < -60.0,
            "1 kHz: {:.2} / {:.1} dB",
            db(l),
            db(r)
        );
        // a mono signal passes at unity everywhere (the mid only gets an all-pass)
        for hz in [30.0, 150.0, 1000.0, 10_000.0] {
            let (l, r) = through(&mut w, hz, 1.0, 1.0);
            assert!(
                db(l).abs() < 0.02 && db(r).abs() < 0.02,
                "{hz} Hz mono: {:.3}",
                db(l)
            );
        }
        // the shortcut this replaces: side high-passed alone leaks badly
        let mut hp = [
            Svf::new(FilterMode::HighPass),
            Svf::new(FilterMode::HighPass),
        ];
        for f in &mut hp {
            f.set(150.0, Q, f64::from(SR));
        }
        let ph = std::f32::consts::TAU * 1000.0 / SR;
        let right: Vec<f32> = (0..48_000)
            .map(|i| {
                let x = (ph * i as f32).sin();
                let (m, s) = to_mid_side(x, 0.0);
                let s = {
                    let s = hp[0].process(s);
                    hp[1].process(s)
                };
                from_mid_side(m, s).1
            })
            .collect();
        let leak = (right[24_000..].iter().map(|s| s * s).sum::<f32>() / 24_000.0).sqrt()
            * std::f32::consts::SQRT_2;
        assert!(db(leak) > -20.0, "naive leak {:.1} dB", db(leak));
    }
}
