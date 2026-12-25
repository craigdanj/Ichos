//! EQ filters whose response matches the analog filter they model, all the
//! way to Nyquist.
//!
//! The usual digital EQ (the "cookbook" biquads) maps the analog filter
//! through the bilinear transform, which squeezes its whole response into
//! the range below Nyquist: a bell at 8–16 kHz comes out narrower and its
//! upper side collapses, 6–8 dB away from the analog curve. Here each band
//! starts from the analog filter's own poles (matched-z) with zeros that
//! match its magnitude at DC, Nyquist and the band's frequency, and is then
//! fitted to the analog magnitude over the whole range by weighted least
//! squares. Boosts and cuts are designed from whichever of the two has its
//! poles at or below the band, and inverted for the other.
//!
//! Measured against the analog filters from 20 Hz to 20 kHz at 48 kHz, for
//! bands up to 16 kHz: bells within 0.65 dB (Q 0.5–8, ±18 dB), shelves
//! within 0.55 dB (Q up to 2), and low-, high-, band-pass and notch within
//! 0.7–1.35 dB where they pass (above −6 dB); bands up to 1 kHz within
//! 0.3 dB. Coefficients and state are kept in 64-bit, so low bands stay
//! exact.
//!
//! [`EqBand::set`] takes about 6 µs (it runs the fit): update bands per
//! block, not per sample. For a filter swept every sample, use
//! [`Svf`](crate::Svf).
//!
//! ```
//! use ichos_dsp::eq::{EqBand, EqShape};
//!
//! let mut air = EqBand::new();
//! air.set(EqShape::HighShelf, 12_000.0, 0.707, 4.0, 48_000.0);
//! // flat in the lows, half the boost at the shelf's frequency
//! assert!(air.response_db(100.0, 48_000.0).abs() < 0.01);
//! assert!((air.response_db(12_000.0, 48_000.0) - 2.0).abs() < 0.1);
//! let mut out = [0.0f32; 64];
//! for s in out.iter_mut() {
//!     *s = air.process(1.0);
//! }
//! ```

use std::f64::consts::PI;

/// The shape of an EQ band.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
#[non_exhaustive]
pub enum EqShape {
    /// Boost or cut around the frequency; `q` sets the width.
    #[default]
    Bell,
    /// Boost or cut below the frequency (half the gain at it).
    LowShelf,
    /// Boost or cut above the frequency (half the gain at it).
    HighShelf,
    /// 12 dB/octave low-pass; `q` is the resonance (0.707 is flat).
    LowPass,
    /// 12 dB/octave high-pass; `q` is the resonance (0.707 is flat).
    HighPass,
    /// A band-pass that peaks at 0 dB; `q` sets the width.
    BandPass,
    /// Removes the frequency completely; `q` sets the width.
    Notch,
}

/// One EQ band: a second-order filter matched to its analog prototype.
#[derive(Debug, Clone)]
pub struct EqBand {
    b: [f64; 3],
    a: [f64; 2],
    s: [f64; 2],
}

impl Default for EqBand {
    fn default() -> Self {
        Self::new()
    }
}

impl EqBand {
    /// A band that passes everything unchanged until [`set`](Self::set).
    pub fn new() -> Self {
        Self {
            b: [1.0, 0.0, 0.0],
            a: [0.0, 0.0],
            s: [0.0; 2],
        }
    }

    /// Sets the band. `hz` is clamped to 10 Hz..Nyquist, `q` to
    /// 0.025..=100, `db` (used by bells and shelves) to ±48 dB. Keeps the
    /// filter's state, so changing a band while audio plays does not click.
    pub fn set(&mut self, shape: EqShape, hz: f32, q: f32, db: f32, sample_rate: f64) {
        let sample_rate = sample_rate as f32;
        let sr = f64::from(sample_rate.max(1.0));
        let hz = f64::from(hz).clamp(10.0, sr * 0.5);
        let q = f64::from(q).clamp(0.025, 100.0);
        let db = f64::from(db).clamp(-48.0, 48.0);
        let (b, a) = design(shape, 2.0 * PI * hz / sr, q, db);
        self.b = b;
        self.a = a;
    }

    /// Clears the filter's memory.
    pub fn reset(&mut self) {
        self.s = [0.0; 2];
    }

    /// Filters one sample.
    #[inline]
    pub fn process(&mut self, x: f32) -> f32 {
        // transposed direct form II
        let x = f64::from(x);
        let y = self.b[0] * x + self.s[0];
        self.s[0] = self.b[1] * x - self.a[0] * y + self.s[1];
        self.s[1] = self.b[2] * x - self.a[1] * y;
        y as f32
    }

    /// Filters `buf` in place.
    pub fn process_block(&mut self, buf: &mut [f32]) {
        for s in buf {
            *s = self.process(*s);
        }
    }

    /// The band's gain at `hz` in dB, for drawing EQ curves.
    pub fn response_db(&self, hz: f32, sample_rate: f64) -> f32 {
        let sample_rate = sample_rate as f32;
        let w = 2.0 * PI * f64::from(hz) / f64::from(sample_rate);
        let (c1, s1, c2, s2) = (w.cos(), w.sin(), (2.0 * w).cos(), (2.0 * w).sin());
        let num = (
            self.b[0] + self.b[1] * c1 + self.b[2] * c2,
            -self.b[1] * s1 - self.b[2] * s2,
        );
        let den = (
            1.0 + self.a[0] * c1 + self.a[1] * c2,
            -self.a[0] * s1 - self.a[1] * s2,
        );
        let power = (num.0 * num.0 + num.1 * num.1) / (den.0 * den.0 + den.1 * den.1);
        (10.0 * power.log10()) as f32
    }
}

/// Squared magnitude of the analog prototype at `x` = frequency over the
/// band's frequency, and its poles as (frequency multiple, damping).
fn prototype(shape: EqShape, q: f64, db: f64) -> (impl Fn(f64) -> f64, f64, f64) {
    let a = 10f64.powf(db / 40.0); // square root of the linear gain
    let sq = |v: f64| v * v;
    let damping = 1.0 / (2.0 * q);
    let (pole, zeta) = match shape {
        EqShape::Bell => (1.0, 1.0 / (2.0 * a * q)),
        EqShape::LowShelf => (1.0 / a.sqrt(), damping),
        EqShape::HighShelf => (a.sqrt(), damping),
        _ => (1.0, damping),
    };
    let magnitude = move |x: f64| {
        let d = sq(1.0 - x * x) + sq(x / q);
        match shape {
            EqShape::Bell => {
                (sq(1.0 - x * x) + sq(x * a / q)) / (sq(1.0 - x * x) + sq(x / (a * q)))
            }
            EqShape::LowShelf => {
                a * a * (sq(a - x * x) + a * sq(x / q)) / (sq(1.0 - a * x * x) + a * sq(x / q))
            }
            EqShape::HighShelf => {
                a * a * (sq(1.0 - a * x * x) + a * sq(x / q)) / (sq(a - x * x) + a * sq(x / q))
            }
            EqShape::LowPass => 1.0 / d,
            EqShape::HighPass => x.powi(4) / d,
            EqShape::BandPass => sq(x / q) / d,
            EqShape::Notch => sq(1.0 - x * x) / d,
        }
    };
    (magnitude, pole, zeta)
}

/// Coefficients (b0, b1, b2) and (a1, a2) for a band at `w0` radians per
/// sample.
fn design(shape: EqShape, w0: f64, q: f64, db: f64) -> ([f64; 3], [f64; 2]) {
    // A bell's or shelf's boost and cut are exact reciprocals. Design the one
    // whose poles sit at or below the band (a cut bell, a boosting low
    // shelf, a cutting high shelf), where sampled poles follow the analog
    // ones closely, and invert it for the other.
    let invert = match shape {
        EqShape::Bell | EqShape::HighShelf => db > 0.0,
        EqShape::LowShelf => db < 0.0,
        _ => false,
    };
    let start = if invert {
        let (b, a) = matched(shape, w0, q, -db);
        // the zeros become the poles: keep them inside the unit circle
        let b2 = b[2].clamp(-0.999_999 * b[0].abs(), 0.999_999 * b[0].abs());
        (
            [1.0 / b[0], a[0] / b[0], a[1] / b[0]],
            [b[1] / b[0], b2 / b[0]],
        )
    } else {
        matched(shape, w0, q, db)
    };
    match shape {
        EqShape::Notch => start,
        _ => fitted(shape, w0, q, db, start).unwrap_or(start),
    }
}

/// |B|² or |A|² of a biquad, as weights of (1-φ, φ, 4φ(1-φ)) where
/// φ = sin²(ω/2).
fn power_basis(c: [f64; 3]) -> [f64; 3] {
    [
        (c[0] + c[1] + c[2]).powi(2),
        (c[0] - c[1] + c[2]).powi(2),
        -4.0 * c[0] * c[2],
    ]
}

/// The minimum-phase biquad polynomial whose power is `p` in that basis,
/// if there is one.
fn factor(p: [f64; 3]) -> Option<[f64; 3]> {
    if p[0] < 0.0 || p[1] < 0.0 {
        return None;
    }
    let (s0, s1) = (p[0].sqrt(), p[1].sqrt());
    let w = 0.5 * (s0 + s1);
    let disc = w * w + p[2];
    if disc < 0.0 {
        return None;
    }
    let c0 = 0.5 * (w + disc.sqrt());
    Some([c0, 0.5 * (s0 - s1), w - c0])
}

/// Least-squares fit of the band's squared magnitude to the analog one, in
/// relative (≈ dB) error over the whole band up to Nyquist: numerator and
/// denominator power are each quadratic in φ, so the fit is linear once
/// weighted by the previous denominator (Sanathanan–Koerner iteration).
fn fitted(
    shape: EqShape,
    w0: f64,
    q: f64,
    db: f64,
    start: ([f64; 3], [f64; 2]),
) -> Option<([f64; 3], [f64; 2])> {
    let (magnitude, _, _) = prototype(shape, q, db);
    let lowest = (w0 / 64.0).min(PI / 64.0);
    // On the stack: a band can be set on the audio thread.
    let mut all = [(0.0, [0.0; 3]); 49];
    let mut count = 0;
    for i in 0..=48 {
        let w = if i == 0 {
            0.0
        } else {
            lowest * (PI / lowest).powf(f64::from(i - 1) / 47.0)
        };
        let phi = (w * 0.5).sin().powi(2);
        let target = magnitude(w / w0);
        // where the response is zero (a high-pass at DC) there is no ratio to fit
        if target > 1e-12 {
            all[count] = (target, [1.0 - phi, phi, 4.0 * phi * (1.0 - phi)]);
            count += 1;
        }
    }
    let points = &all[..count];
    let dot = |a: [f64; 3], v: [f64; 3]| a[0] * v[0] + a[1] * v[1] + a[2] * v[2];
    let mut den = power_basis([1.0, start.1[0], start.1[1]]);
    let mut num = power_basis(start.0);
    for _ in 0..8 {
        // unknowns N0 N1 N2 D1 D2, with D0 fixed at 1
        let mut m = [[0.0f64; 6]; 5];
        for &(t, v) in points {
            let weight = 1.0 / (t * dot(den, v) / den[0]).max(1e-12);
            let row = [v[0], v[1], v[2], -t * v[1], -t * v[2]];
            let rhs = t * v[0];
            for r in 0..5 {
                for c in 0..5 {
                    m[r][c] += weight * weight * row[r] * row[c];
                }
                m[r][5] += weight * weight * row[r] * rhs;
            }
        }
        let x = solve(m)?;
        num = [x[0], x[1], x[2]];
        den = [1.0, x[3], x[4]];
    }
    let b = factor(num)?;
    let a = factor(den)?;
    let fit = (
        [b[0] / a[0], b[1] / a[0], b[2] / a[0]],
        [a[1] / a[0], a[2] / a[0]],
    );
    // keep whichever of the fit and the starting design is closer to the
    // analog filter (in dB, at the worst of these points)
    let worst = |(b, a): ([f64; 3], [f64; 2])| {
        let (nb, na) = (power_basis(b), power_basis([1.0, a[0], a[1]]));
        points
            .iter()
            .map(|&(t, v)| (10.0 * (dot(nb, v) / dot(na, v) / t).log10()).abs())
            .fold(0.0, f64::max)
    };
    let fit_error = worst(fit);
    (fit_error.is_finite() && fit_error < worst(start)).then_some(fit)
}

/// Gaussian elimination with partial pivoting on an augmented 5×6 matrix.
fn solve(mut m: [[f64; 6]; 5]) -> Option<[f64; 5]> {
    for col in 0..5 {
        let pivot = (col..5).max_by(|&a, &b| m[a][col].abs().total_cmp(&m[b][col].abs()))?;
        if m[pivot][col].abs() < 1e-300 {
            return None;
        }
        m.swap(col, pivot);
        for r in 0..5 {
            if r != col {
                let f = m[r][col] / m[col][col];
                for c in col..6 {
                    m[r][c] -= f * m[col][c];
                }
            }
        }
    }
    let x = [
        m[0][5] / m[0][0],
        m[1][5] / m[1][1],
        m[2][5] / m[2][2],
        m[3][5] / m[3][3],
        m[4][5] / m[4][4],
    ];
    x.iter().all(|v| v.is_finite()).then_some(x)
}

fn matched(shape: EqShape, w0: f64, q: f64, db: f64) -> ([f64; 3], [f64; 2]) {
    let (magnitude, pole, zeta) = prototype(shape, q, db);
    // poles: the analog poles' impulse response, sampled (matched-z)
    let wp = w0 * pole;
    let (a1, a2) = if zeta < 1.0 {
        let r = (-zeta * wp).exp();
        (-2.0 * r * (wp * (1.0 - zeta * zeta).sqrt()).cos(), r * r)
    } else {
        // two real poles (written this way, heavy damping cannot overflow)
        let root = (zeta * zeta - 1.0).sqrt();
        let (p1, p2) = (((root - zeta) * wp).exp(), ((-root - zeta) * wp).exp());
        (-(p1 + p2), p1 * p2)
    };
    // |A|² and |B|² at φ = sin²(ω/2) are A0(1-φ) + A1·φ + A2·4φ(1-φ), with
    // A0 = (1+a1+a2)², A1 = (1-a1+a2)², A2 = -4·a2 (likewise for b)
    let (p0, p1, p2) = ((1.0 + a1 + a2).powi(2), (1.0 - a1 + a2).powi(2), -4.0 * a2);
    let den = |phi: f64| p0 * (1.0 - phi) + p1 * phi + p2 * 4.0 * phi * (1.0 - phi);
    let target = |w: f64| magnitude(w / w0) * den((w * 0.5).sin().powi(2));
    let wm = w0.min(0.7 * PI);
    if shape == EqShape::HighPass {
        // both zeros at DC, as the analog filter has: only the gain to match
        let n = (2.0 - 2.0 * wm.cos()).powi(2); // |1 - z⁻¹|⁴ at wm
        let g = (target(wm) / n).sqrt();
        return ([g, -2.0 * g, g], [a1, a2]);
    }
    if shape == EqShape::Notch {
        // zeros exactly on the unit circle, scaled to the analog gain at DC
        let g = p0.sqrt() * magnitude(0.0).sqrt() / (2.0 - 2.0 * w0.cos());
        return ([g, -2.0 * w0.cos() * g, g], [a1, a2]);
    }
    // the numerator matches the analog magnitude at DC, Nyquist and the
    // band's frequency (or a little below Nyquist, where the match is
    // better conditioned)
    let b0sq = target(0.0);
    let b1sq = target(PI);
    let phi = (wm * 0.5).sin().powi(2);
    let b2 = (target(wm) - b0sq * (1.0 - phi) - b1sq * phi) / (4.0 * phi * (1.0 - phi));
    let (s0, s1) = (b0sq.max(0.0).sqrt(), b1sq.max(0.0).sqrt());
    let w = 0.5 * (s0 + s1);
    let b0 = 0.5 * (w + (w * w + b2).max(0.0).sqrt());
    ([b0, 0.5 * (s0 - s1), w - b0], [a1, a2])
}

#[cfg(test)]
mod tests {
    use super::*;

    const SR: f32 = 48_000.0;

    fn analog_db(shape: EqShape, f0: f32, q: f32, db: f32, f: f32) -> f32 {
        let (magnitude, _, _) = prototype(shape, f64::from(q), f64::from(db));
        (10.0 * magnitude(f64::from(f / f0)).log10()) as f32
    }

    /// Worst difference from the analog filter over 20 Hz..20 kHz, in dB:
    /// for bells and shelves everywhere, for the others where the analog
    /// response is above -6 dB (their skirts near Nyquist are far down).
    fn worst_error(shape: EqShape, f0: f32, q: f32, db: f32) -> f32 {
        let mut band = EqBand::new();
        band.set(shape, f0, q, db, f64::from(SR));
        let floor = if matches!(
            shape,
            EqShape::Bell | EqShape::LowShelf | EqShape::HighShelf
        ) {
            -100.0
        } else {
            -6.0
        };
        (0..=300)
            .map(|i| 20.0 * 1000f32.powf(i as f32 / 300.0))
            .filter(|&f| analog_db(shape, f0, q, db, f) > floor)
            .map(|f| (band.response_db(f, f64::from(SR)) - analog_db(shape, f0, q, db, f)).abs())
            .fold(0.0, f32::max)
    }

    /// The textbook (RBJ cookbook, bilinear) bell, for comparison.
    fn cookbook_bell_error(f0: f32, q: f32, db: f32) -> f32 {
        let (a, w0) = (
            10f64.powf(f64::from(db) / 40.0),
            2.0 * PI * f64::from(f0) / f64::from(SR),
        );
        let alpha = w0.sin() / (2.0 * f64::from(q));
        let a0 = 1.0 + alpha / a;
        let band = EqBand {
            b: [
                (1.0 + alpha * a) / a0,
                -2.0 * w0.cos() / a0,
                (1.0 - alpha * a) / a0,
            ],
            a: [-2.0 * w0.cos() / a0, (1.0 - alpha / a) / a0],
            s: [0.0; 2],
        };
        (0..=300)
            .map(|i| 20.0 * 1000f32.powf(i as f32 / 300.0))
            .map(|f| {
                (band.response_db(f, f64::from(SR)) - analog_db(EqShape::Bell, f0, q, db, f)).abs()
            })
            .fold(0.0, f32::max)
    }

    #[test]
    fn bands_follow_the_analog_filter_to_nyquist() {
        let qs = [0.5, 0.707, 2.0, 8.0];
        let gains = [-18.0, -12.0, -6.0, 6.0, 12.0, 18.0];
        // (shape, worst dB allowed up to 16 kHz, Q values that apply)
        let limits: [(EqShape, f32, &[f32]); 7] = [
            (EqShape::Bell, 0.65, &qs),
            (EqShape::LowShelf, 0.55, &[0.5, 0.707, 1.0, 2.0]),
            (EqShape::HighShelf, 0.55, &[0.5, 0.707, 1.0, 2.0]),
            (EqShape::LowPass, 0.7, &qs),
            (EqShape::HighPass, 0.95, &qs),
            (EqShape::BandPass, 1.35, &qs),
            (EqShape::Notch, 1.1, &qs),
        ];
        for (shape, limit, qs) in limits {
            for f0 in [30.0, 100.0, 1000.0, 4000.0, 8000.0, 12_000.0, 16_000.0] {
                for &q in qs {
                    for db in gains {
                        let e = worst_error(shape, f0, q, db);
                        // up to 1 kHz everything is within a few tenths of a dB
                        let limit = if f0 <= 1000.0 { 0.3 } else { limit };
                        assert!(e <= limit, "{shape:?} {f0} Hz Q {q} {db} dB: {e:.2} dB off");
                    }
                }
            }
        }
        // where the cookbook bell cramps
        for f0 in [8000.0, 12_000.0, 16_000.0] {
            let cookbook = qs
                .iter()
                .flat_map(|&q| gains.map(|db| cookbook_bell_error(f0, q, db)))
                .fold(0.0, f32::max);
            assert!(
                cookbook > 6.0,
                "{f0} Hz: the cookbook bell is {cookbook:.1} dB off"
            );
        }
    }

    #[test]
    fn processing_matches_the_response() {
        let mut band = EqBand::new();
        band.set(EqShape::Bell, 10_000.0, 1.5, 9.0, f64::from(SR));
        for f in [100.0f32, 3000.0, 10_000.0, 18_000.0] {
            band.reset();
            let w = std::f32::consts::TAU * f / SR;
            let out: Vec<f32> = (0..20_000)
                .map(|i| band.process((w * i as f32).sin()))
                .collect();
            // the RMS of a sine is exact where its sampled peak is not
            let rms = (out[10_000..].iter().map(|s| s * s).sum::<f32>() / 10_000.0).sqrt();
            let db = 20.0 * (rms * std::f32::consts::SQRT_2).log10();
            assert!(
                (db - band.response_db(f, f64::from(SR))).abs() < 0.05,
                "{f} Hz: {db:.2} vs {:.2}",
                band.response_db(f, f64::from(SR))
            );
        }
    }

    #[test]
    fn every_setting_is_stable() {
        for shape in [
            EqShape::Bell,
            EqShape::LowShelf,
            EqShape::HighShelf,
            EqShape::LowPass,
            EqShape::HighPass,
            EqShape::BandPass,
            EqShape::Notch,
        ] {
            for f0 in [10.0, 25.0, 1000.0, 15_000.0, 21_000.0, 23_900.0, 30_000.0] {
                for q in [0.025, 0.3, 1.0, 10.0, 100.0] {
                    for db in [-48.0, -1.0, 0.0, 1.0, 48.0] {
                        let mut band = EqBand::new();
                        band.set(shape, f0, q, db, f64::from(SR));
                        // poles inside the unit circle: |a2| < 1 and |a1| < 1 + a2
                        let [a1, a2] = band.a;
                        assert!(
                            a2.abs() < 1.0 && a1.abs() < 1.0 + a2,
                            "{shape:?} {f0} Q {q} {db}: a {:?}",
                            band.a
                        );
                        for _ in 0..2000 {
                            assert!(band.process(1.0).is_finite(), "{shape:?} {f0} Q {q} {db}");
                        }
                    }
                }
            }
        }
        // a flat bell passes audio unchanged
        let mut flat = EqBand::new();
        flat.set(EqShape::Bell, 1000.0, 1.0, 0.0, f64::from(SR));
        for i in 0..100 {
            let x = (i as f32 * 0.37).sin();
            assert!((flat.process(x) - x).abs() < 1e-6);
        }
    }

    #[test]
    #[ignore = "timing, run by hand"]
    fn time_set() {
        let mut band = EqBand::new();
        let start = std::time::Instant::now();
        for i in 0..10_000 {
            band.set(EqShape::Bell, 1000.0 + i as f32, 1.0, 6.0, f64::from(SR));
        }
        println!(
            "set: {:.2} µs",
            start.elapsed().as_secs_f64() * 1e6 / 10_000.0
        );
    }
}
