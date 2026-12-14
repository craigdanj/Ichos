//! Saturation and waveshaping with antiderivative anti-aliasing.
//!
//! A waveshaper adds harmonics, and those above Nyquist fold back as
//! inharmonic aliases. Instead of the curve's value at each sample, the
//! [`Saturator`] outputs its average between this sample and the last (the
//! difference of the curve's antiderivative over the difference of the
//! inputs: first-order ADAA). That average smooths the corners the curve
//! puts in the signal, which is where aliases come from.
//!
//! Every curve has a closed-form antiderivative, and the arithmetic is
//! 64-bit so the difference stays exact for small steps.
//!
//! Measured at 48 kHz with a sine at 2.5 kHz driven ×4, total alias power
//! below the fundamental, plain → anti-aliased:
//!
//! | curve | 1× | 2× | 4× |
//! |---|---|---|---|
//! | hard clip | −32 → −43 dB | −43 → −57 dB | −56 → −78 dB |
//! | cubic | −27 → −33 dB | −55 → −73 dB | −73 → −88 dB |
//! | tanh | −38 → −44 dB | −90 → −91 dB | |
//!
//! For curves with corners (hard, cubic) that is worth more than doubling
//! the oversampling. Smooth curves make few harmonics, so once oversampled
//! there is little left for it to remove. The average is over one sample:
//! where a curve is linear it is a half-sample delay and a gentle low-pass
//! (−0.5 dB at 5 kHz, −2 dB at 10 kHz at 48 kHz), which oversampling
//! through [`Oversampler`](crate::Oversampler) moves out of the audio band.
//!
//! ```
//! use ichos_dsp::saturation::{Curve, Saturator};
//!
//! let mut sat = Saturator::new(Curve::Soft);
//! sat.set_drive(4.0);
//! let y = sat.process(0.5);
//! assert!(y > 0.0 && y < 1.0);
//! ```

/// The shape of the saturation. Each maps `drive × input` to an output that
/// stays within ±1.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
#[non_exhaustive]
pub enum Curve {
    /// tanh: smooth, symmetric, odd harmonics.
    #[default]
    Soft,
    /// A cubic that reaches ±1 at ±1 and holds: softer knee than tanh,
    /// clean below it.
    Cubic,
    /// Hard clipping at ±1.
    Hard,
    /// tanh pushed off-centre: even harmonics as well, like a tube stage.
    /// The DC it makes is removed.
    Tube,
    /// A sine fold: past ±1 the signal folds back instead of clipping.
    Fold,
}

/// Offset of the [`Curve::Tube`] curve.
const TUBE_BIAS: f64 = 0.35;
/// Below this step the average is the curve at the midpoint (the
/// antiderivative difference would lose its precision).
const SMALL_STEP: f64 = 1e-6;

impl Curve {
    #[inline]
    fn shape(self, u: f64) -> f64 {
        match self {
            Self::Soft => u.tanh(),
            Self::Cubic => {
                let u = u.clamp(-1.0, 1.0);
                1.5 * (u - u * u * u / 3.0)
            }
            Self::Hard => u.clamp(-1.0, 1.0),
            Self::Tube => (u + TUBE_BIAS).tanh() - TUBE_BIAS.tanh(),
            Self::Fold => (std::f64::consts::FRAC_PI_2 * u).sin(),
        }
    }

    /// An antiderivative of [`shape`](Self::shape).
    #[inline]
    fn integral(self, u: f64) -> f64 {
        match self {
            Self::Soft => log_cosh(u),
            Self::Cubic => {
                if u.abs() <= 1.0 {
                    let u2 = u * u;
                    1.5 * (u2 / 2.0 - u2 * u2 / 12.0)
                } else {
                    u.abs() - 0.375
                }
            }
            Self::Hard => {
                if u.abs() <= 1.0 {
                    u * u / 2.0
                } else {
                    u.abs() - 0.5
                }
            }
            Self::Tube => log_cosh(u + TUBE_BIAS) - u * TUBE_BIAS.tanh(),
            Self::Fold => -std::f64::consts::FRAC_2_PI * (std::f64::consts::FRAC_PI_2 * u).cos(),
        }
    }
}

/// ln(cosh u), without overflow for large |u|.
#[inline]
fn log_cosh(u: f64) -> f64 {
    let a = u.abs();
    a + (-2.0 * a).exp().ln_1p() - std::f64::consts::LN_2
}

/// A waveshaper with drive, anti-aliased by its antiderivative.
#[derive(Debug, Clone)]
pub struct Saturator {
    curve: Curve,
    drive: f64,
    antialias: bool,
    /// The last driven input and the antiderivative there.
    last: f64,
    last_integral: f64,
    /// DC blocker state for [`Curve::Tube`], and its coefficient.
    dc_in: f64,
    dc_out: f64,
    dc_pole: f64,
}

impl Saturator {
    /// A saturator with the given curve, drive 1, anti-aliasing on.
    pub fn new(curve: Curve) -> Self {
        let mut s = Self {
            curve,
            drive: 1.0,
            antialias: true,
            last: 0.0,
            last_integral: 0.0,
            dc_in: 0.0,
            dc_out: 0.0,
            dc_pole: 0.0,
        };
        s.set_sample_rate(48_000.0);
        s.reset();
        s
    }

    pub fn curve(&self) -> Curve {
        self.curve
    }

    /// Changes the curve; the next sample starts it afresh.
    pub fn set_curve(&mut self, curve: Curve) {
        self.curve = curve;
        self.reset();
    }

    /// Gain before the curve (1 = unity, 10 ≈ +20 dB). Changing it per
    /// sample is fine.
    pub fn set_drive(&mut self, drive: f32) {
        self.drive = f64::from(drive.max(0.0));
    }

    /// Only the DC blocker of [`Curve::Tube`] depends on the sample rate.
    pub fn set_sample_rate(&mut self, sample_rate: f64) {
        let sample_rate = sample_rate as f32;
        // a 5 Hz one-pole high-pass
        self.dc_pole = (-std::f64::consts::TAU * 5.0 / f64::from(sample_rate.max(1.0))).exp();
    }

    /// With `false`, the curve is applied sample by sample: no delay or
    /// low-pass, and all the aliasing (for running heavily oversampled).
    pub fn set_antialiasing(&mut self, on: bool) {
        self.antialias = on;
    }

    pub fn reset(&mut self) {
        self.last = 0.0;
        self.last_integral = self.curve.integral(0.0);
        self.dc_in = 0.0;
        self.dc_out = 0.0;
    }

    /// Shapes one sample.
    #[inline]
    pub fn process(&mut self, x: f32) -> f32 {
        let u = f64::from(x) * self.drive;
        let y = if self.antialias {
            let integral = self.curve.integral(u);
            let step = u - self.last;
            let y = if step.abs() > SMALL_STEP {
                (integral - self.last_integral) / step
            } else {
                self.curve.shape(0.5 * (u + self.last))
            };
            self.last = u;
            self.last_integral = integral;
            y
        } else {
            self.curve.shape(u)
        };
        let y = if self.curve == Curve::Tube {
            let out = y - self.dc_in + self.dc_pole * self.dc_out;
            self.dc_in = y;
            self.dc_out = out;
            out
        } else {
            y
        };
        y as f32
    }

    /// Shapes `buf` in place.
    pub fn process_block(&mut self, buf: &mut [f32]) {
        for s in buf {
            *s = self.process(*s);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fft::{Complex32, Fft};

    const CURVES: [Curve; 5] = [
        Curve::Soft,
        Curve::Cubic,
        Curve::Hard,
        Curve::Tube,
        Curve::Fold,
    ];

    /// Aliases of a bin-centred sine at bin `k` of 4096 driven by `drive`,
    /// the curve run at `factor`× through the Oversampler: (worst alias in
    /// dB below the fundamental, all alias power in dB).
    fn aliases(curve: Curve, k: usize, drive: f32, antialias: bool, factor: usize) -> (f32, f32) {
        use crate::{Oversampler, Phase};
        let n = 4096;
        let mut sat = Saturator::new(curve);
        sat.set_drive(drive);
        sat.set_antialiasing(antialias);
        sat.set_sample_rate(f64::from(48_000.0 * factor as f32));
        let mut os = Oversampler::new(factor, 8, Phase::Linear);
        let x = |i: usize| (std::f32::consts::TAU * (k * i) as f32 / n as f32).sin();
        // settle (the tube's DC blocker takes a while), then take one periodic stretch
        for i in 0..n * 12 {
            os.process(x(i % n), |v| sat.process(v));
        }
        let mut d: Vec<Complex32> = (0..n)
            .map(|i| Complex32::new(os.process(x(i), |v| sat.process(v)), 0.0))
            .collect();
        Fft::new(n).unwrap().forward(&mut d).unwrap();
        let p: Vec<f32> = d[..n / 2].iter().map(|c| c.norm_sqr()).collect();
        let fundamental = p[k];
        let alias: Vec<f32> = (1..n / 2).filter(|b| b % k != 0).map(|b| p[b]).collect();
        let worst = alias.iter().cloned().fold(0.0, f32::max);
        let total: f32 = alias.iter().sum();
        (
            10.0 * (worst / fundamental).log10(),
            10.0 * (total / fundamental).log10(),
        )
    }

    #[test]
    fn antialiasing_cuts_the_aliases() {
        // every curve, driven hard at 2.5 and 5 kHz, at the plain rate
        for curve in CURVES {
            for k in [213, 427] {
                let (plain, adaa) = (
                    aliases(curve, k, 4.0, false, 1).1,
                    aliases(curve, k, 4.0, true, 1).1,
                );
                assert!(
                    adaa < plain - 4.0,
                    "{curve:?} bin {k}: {plain:.1} → {adaa:.1} dB"
                );
            }
        }
        // the curves with corners make endless harmonics: there it is worth
        // a doubling of the oversampling and more
        for curve in [Curve::Hard, Curve::Cubic] {
            let at = |antialias, factor| aliases(curve, 213, 4.0, antialias, factor).1;
            assert!(
                at(true, 2) < at(false, 4) + 1.0,
                "{curve:?}: ADAA at 2× ≈ plain at 4×"
            );
            assert!(
                at(true, 4) < at(false, 8),
                "{curve:?}: ADAA at 4× beats plain at 8×"
            );
            assert!(at(true, 4) < at(false, 4) - 14.0, "{curve:?} at 4×");
        }
    }

    #[test]
    fn each_integral_is_its_curves_antiderivative() {
        for curve in CURVES {
            for i in -400..=400 {
                let u = f64::from(i) * 0.0123;
                let h = 1e-5;
                let slope = (curve.integral(u + h) - curve.integral(u - h)) / (2.0 * h);
                assert!(
                    (slope - curve.shape(u)).abs() < 1e-6,
                    "{curve:?} at {u}: {slope} vs {}",
                    curve.shape(u)
                );
            }
            // continuous where the pieces meet, and far out
            for u in [-1.0f64, 1.0, -40.0, 40.0, 400.0] {
                let (a, b) = (curve.integral(u - 1e-9), curve.integral(u + 1e-9));
                assert!((a - b).abs() < 1e-6 && a.is_finite(), "{curve:?} at {u}");
            }
        }
    }

    #[test]
    fn slow_input_follows_the_curve_and_stays_bounded() {
        for curve in [Curve::Soft, Curve::Cubic, Curve::Hard, Curve::Fold] {
            let mut sat = Saturator::new(curve);
            sat.set_drive(3.0);
            // a slow ramp: the average over a sample is the curve itself
            // (after the first sample, which averages from the reset at 0)
            sat.process(-1.0);
            for i in 1..4000 {
                let x = -1.0 + i as f32 / 2000.0;
                let y = sat.process(x);
                let want = curve.shape(f64::from(x) * 3.0) as f32;
                assert!((y - want).abs() < 2e-3, "{curve:?} at {x}: {y} vs {want}");
            }
        }
        // anything in, at any drive: within the curve's range
        let mut seed = 1u32;
        for curve in CURVES {
            for drive in [0.5, 10.0, 1000.0] {
                let mut sat = Saturator::new(curve);
                sat.set_drive(drive);
                for _ in 0..10_000 {
                    seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
                    let x = (seed >> 8) as f32 / (1u32 << 24) as f32 * 4.0 - 2.0;
                    let y = sat.process(x);
                    let bound = if curve == Curve::Tube {
                        2.7
                    } else {
                        1.0 + 1e-6
                    };
                    assert!(y.abs() <= bound, "{curve:?} drive {drive}: {y}");
                }
            }
        }
    }

    #[test]
    fn the_average_costs_some_treble() {
        // in the linear region the average of two samples is (1 + z⁻¹)/2:
        // a gain of cos(ω/2), measured with a quiet sine
        for (hz, expect_db) in [(1000.0f32, -0.02), (5000.0, -0.47), (10_000.0, -1.98)] {
            let mut sat = Saturator::new(Curve::Soft);
            sat.set_drive(0.001);
            let w = std::f32::consts::TAU * hz / 48_000.0;
            let out: Vec<f32> = (0..20_000)
                .map(|i| sat.process((w * i as f32).sin()))
                .collect();
            let rms =
                (out[1000..].iter().map(|s| s * s).sum::<f32>() / (out.len() - 1000) as f32).sqrt();
            let db = 20.0 * (rms * std::f32::consts::SQRT_2 / 0.001).log10();
            assert!((db - expect_db).abs() < 0.05, "{hz} Hz: {db:.2} dB");
        }
    }

    #[test]
    fn only_the_tube_adds_even_harmonics() {
        let second = |curve| {
            let n = 4096;
            let mut sat = Saturator::new(curve);
            sat.set_drive(2.0);
            let x = |i: usize| (std::f32::consts::TAU * (43 * i) as f32 / n as f32).sin();
            for i in 0..n * 12 {
                sat.process(x(i % n));
            }
            let mut d: Vec<Complex32> = (0..n)
                .map(|i| Complex32::new(sat.process(x(i)), 0.0))
                .collect();
            Fft::new(n).unwrap().forward(&mut d).unwrap();
            20.0 * (d[86].norm() / d[43].norm()).log10()
        };
        assert!(
            second(Curve::Tube) > -30.0,
            "the tube's second harmonic: {}",
            second(Curve::Tube)
        );
        for curve in [Curve::Soft, Curve::Cubic, Curve::Hard, Curve::Fold] {
            assert!(second(curve) < -90.0, "{curve:?}: {}", second(curve));
        }
    }
}
