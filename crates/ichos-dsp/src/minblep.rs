//! Minimum-phase band-limited edges (minBLEP), for oscillators whose waves
//! jump or turn corners at times only known as they happen: hard sync,
//! phase mirroring, resets.
//!
//! A jump in a wave's value, or in its slope or higher derivatives, has
//! harmonics without end, and sampling folds them back as aliases.
//! [`MinBlep`] replaces each such edge with a band-limited one: it adds the
//! difference between the edge as a minimum-phase low-pass filter would
//! render it and the bare edge, over the next 64 samples. Minimum phase
//! puts the whole correction after the edge, so nothing has to be known in
//! advance and there is no latency.
//!
//! Corrections cover jumps in the value and in the first three derivatives.
//! The low-pass is a 64-sample Kaiser-windowed sinc (β = 10) at 0.45 × the
//! sample rate, made minimum phase through its cepstrum, and the four
//! residuals are tabulated at 256 sub-sample offsets. A minimum-phase
//! filter delays low frequencies by a little (its mean delay, about three
//! samples), so a band-limited corner would leave the wave offset by that
//! delay × the slope change forever after. Each residual has that tail
//! taken off with band-limited lower-order edges, so every correction ends
//! at zero within its 64 samples and the wave stays where it was.
//!
//! Measured at 48 kHz, worst alias: a bare saw corrected this way is at
//! −129 dB at 500 Hz, −102 dB at 2 kHz and −114 dB at 5 kHz (two-sample
//! polyBLEP: −42, −29 and −22 dB); a triangle's corners at −143, −127 and
//! −109 dB (polyBLEP: −76, −54 and −36 dB).
//!
//! ```
//! use ichos_dsp::MinBlep;
//!
//! // a saw from 1 down to −1, its jump band-limited
//! let (dt, mut phase) = (0.01f32, 0.0f32);
//! let mut blep = MinBlep::new();
//! let mut out = [0.0f32; 256];
//! for s in &mut out {
//!     *s = 1.0 - 2.0 * phase + blep.next_sample();
//!     phase += dt;
//!     if phase >= 1.0 {
//!         phase -= 1.0;
//!         // the jump happened phase / dt samples before the next sample;
//!         // the value rises by 2 and the slope is unchanged
//!         blep.add(phase / dt, [2.0, 0.0, 0.0, 0.0]);
//!     }
//! }
//! ```

use std::fmt;
use std::sync::OnceLock;

/// Samples each correction lasts.
pub const LEN: usize = 64;
/// Sub-sample offsets tabulated.
const STEPS: usize = 256;
/// Derivative orders corrected: value, slope, curvature, third.
const ORDERS: usize = 4;

/// The low-pass the edges are band-limited by: cutoff (cycles per sample),
/// Kaiser β and length in samples of the linear-phase prototype.
const CUTOFF: f64 = 0.45;
const BETA: f64 = 10.0;
const PROTOTYPE: usize = 60;

/// Residual tables: for each of `STEPS + 1` offsets d (row) and each of the
/// `LEN` samples j after it, the `ORDERS` residuals at time d + j.
struct Tables {
    data: Vec<f32>,
}

impl fmt::Debug for Tables {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Tables")
    }
}

fn tables() -> &'static Tables {
    static TABLES: OnceLock<Tables> = OnceLock::new();
    TABLES.get_or_init(|| Tables {
        data: build(CUTOFF, BETA, PROTOTYPE),
    })
}

fn bessel_i0(x: f64) -> f64 {
    let (mut sum, mut term, mut k) = (1.0, 1.0, 1.0);
    while term > sum * 1e-17 {
        term *= (x / (2.0 * k)) * (x / (2.0 * k));
        sum += term;
        k += 1.0;
    }
    sum
}

/// Builds the residual tables, laid out as in [`Tables`].
fn build(cutoff: f64, beta: f64, prototype: usize) -> Vec<f32> {
    use rustfft::FftPlanner;
    use rustfft::num_complex::Complex64;

    let p = STEPS;
    // the linear-phase prototype, `p` points per sample, as a density
    // (it integrates to 1 over time in samples)
    let n = prototype * p;
    let mid = n as f64 / 2.0;
    let norm = bessel_i0(beta);
    let size = (8 * LEN * p).next_power_of_two();
    let mut spec: Vec<Complex64> = (0..size)
        .map(|i| {
            if i >= n {
                return Complex64::new(0.0, 0.0);
            }
            let t = (i as f64 - mid) / p as f64;
            let x = 2.0 * cutoff * t;
            let sinc = if x == 0.0 {
                1.0
            } else {
                (std::f64::consts::PI * x).sin() / (std::f64::consts::PI * x)
            };
            let w = (i as f64 - mid) / mid;
            let window = bessel_i0(beta * (1.0 - w * w).max(0.0).sqrt()) / norm;
            Complex64::new(2.0 * cutoff * sinc * window, 0.0)
        })
        .collect();
    let mut planner = FftPlanner::<f64>::new();
    let forward = planner.plan_fft_forward(size);
    let inverse = planner.plan_fft_inverse(size);

    // minimum phase through the real cepstrum: fold its anticausal half
    // onto the causal one
    forward.process(&mut spec);
    let peak = spec.iter().map(|c| c.norm()).fold(0.0, f64::max);
    for c in spec.iter_mut() {
        *c = Complex64::new(c.norm().max(peak * 1e-12).ln(), 0.0);
    }
    inverse.process(&mut spec);
    for (i, c) in spec.iter_mut().enumerate() {
        let fold = match i {
            0 => 1.0,
            i if i < size / 2 => 2.0,
            i if i == size / 2 => 1.0,
            _ => 0.0,
        };
        *c = Complex64::new(c.re * fold / size as f64, 0.0);
    }
    forward.process(&mut spec);
    for c in spec.iter_mut() {
        *c = c.exp();
    }
    inverse.process(&mut spec);

    // the impulse, faded out over its last quarter and normalised
    let end = LEN * p;
    let fade = end / 4;
    let mut h: Vec<f64> = (0..=end)
        .map(|i| {
            let fade_by = if i + fade >= end {
                0.5 + 0.5 * (std::f64::consts::PI * (i + fade - end) as f64 / fade as f64).cos()
            } else {
                1.0
            };
            spec[i].re / size as f64 * fade_by
        })
        .collect();
    h[end] = 0.0;
    let area: f64 = h.windows(2).map(|w| (w[0] + w[1]) / (2.0 * p as f64)).sum();
    for v in &mut h {
        *v /= area;
    }

    // band-limited edges of orders 0..ORDERS (step, ramp, t²/2, t³/6) and
    // the bare ones, integrated the same way so they match exactly
    let integrate = |x: &[f64]| -> Vec<f64> {
        let mut acc = 0.0;
        let mut out = vec![0.0; x.len()];
        for i in 1..x.len() {
            acc += (x[i - 1] + x[i]) / (2.0 * p as f64);
            out[i] = acc;
        }
        out
    };
    let mut smooth = vec![integrate(&h)];
    let mut bare = vec![vec![1.0; end + 1]];
    for m in 1..ORDERS {
        smooth.push(integrate(&smooth[m - 1]));
        bare.push(integrate(&bare[m - 1]));
    }
    // residual m, less the lower-order band-limited edges that cancel its
    // polynomial tail: all its derivatives to order m − 1 vanish at the end
    let mut residual: Vec<Vec<f64>> = Vec::new();
    for m in 0..ORDERS {
        let mut r: Vec<f64> = (0..=end).map(|i| smooth[m][i] - bare[m][i]).collect();
        // c[k]: how much of smooth[k] to take off
        let mut c = vec![0.0; m];
        // highest derivative first: derivative q of r_m is r_{m−q}, of
        // smooth[k] is smooth[k−q] (h for k − q = −1, zero at the end)
        for q in (0..m).rev() {
            let mut v = smooth[m - q][end] - bare[m - q][end];
            for (k, ck) in c.iter().enumerate() {
                if k >= q {
                    v -= ck * smooth[k - q][end];
                }
            }
            // smooth[q − q] = smooth[0] = 1 at the end carries c[q]
            c[q] = v / smooth[0][end];
        }
        for (k, ck) in c.iter().enumerate() {
            for (ri, si) in r.iter_mut().zip(&smooth[k]) {
                *ri -= ck * si;
            }
        }
        residual.push(r);
    }

    let mut data = vec![0.0f32; (p + 1) * LEN * ORDERS];
    for row in 0..=p {
        for j in 0..LEN {
            let i = row + j * p;
            for m in 0..ORDERS {
                data[(row * LEN + j) * ORDERS + m] =
                    if i <= end { residual[m][i] as f32 } else { 0.0 };
            }
        }
    }
    data
}

/// Band-limits jumps and corners in a wave as they happen (see the
/// [module docs](self)). Add each edge with [`add`](Self::add) and add
/// [`next_sample`](Self::next_sample) to every sample.
#[derive(Clone)]
pub struct MinBlep {
    buf: [f32; LEN],
    pos: usize,
    tables: &'static Tables,
}

impl fmt::Debug for MinBlep {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("MinBlep")
            .field("pos", &self.pos)
            .finish_non_exhaustive()
    }
}

impl Default for MinBlep {
    fn default() -> Self {
        Self::new()
    }
}

impl MinBlep {
    /// The tables (260 KB) are built once per process, by the first `new`
    /// (15 ms in a release build), and shared: make the first one off the
    /// audio thread.
    pub fn new() -> Self {
        Self {
            buf: [0.0; LEN],
            pos: 0,
            tables: tables(),
        }
    }

    /// Adds an edge that happened `since` samples (`0.0..1.0`) before the
    /// sample the next [`next_sample`](Self::next_sample) is added to. `jumps` are how
    /// much the wave's value, slope, curvature and third derivative change
    /// there, after less before, with time in samples: a slope jump of a
    /// wave running at `dt` cycles per sample is `dt` × its jump per cycle,
    /// the curvature's `dt²` ×, and so on.
    #[inline]
    pub fn add(&mut self, since: f32, jumps: [f32; ORDERS]) {
        let x = since.clamp(0.0, 1.0) * STEPS as f32;
        let row = (x as usize).min(STEPS - 1);
        let frac = x - row as f32;
        let t = &self.tables.data;
        let (a, b) = (row * LEN * ORDERS, (row + 1) * LEN * ORDERS);
        for j in 0..LEN {
            let (ra, rb) = (
                &t[a + j * ORDERS..a + (j + 1) * ORDERS],
                &t[b + j * ORDERS..b + (j + 1) * ORDERS],
            );
            let mut v = 0.0;
            for m in 0..ORDERS {
                v += jumps[m] * (ra[m] + (rb[m] - ra[m]) * frac);
            }
            self.buf[(self.pos + j) % LEN] += v;
        }
    }

    /// The correction for this sample; advances to the next.
    #[inline]
    pub fn next_sample(&mut self) -> f32 {
        let v = std::mem::take(&mut self.buf[self.pos]);
        self.pos = (self.pos + 1) % LEN;
        v
    }

    /// Drops every correction still pending.
    pub fn reset(&mut self) {
        self.buf = [0.0; LEN];
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fft::{Complex32, Fft};

    /// Worst alias (dB under the peak) of `f(phase, dt, blep)` played at
    /// bin `k` of 4096.
    fn aliases(k: usize, mut f: impl FnMut(f32, f32, &mut MinBlep) -> f32) -> f32 {
        let n = 4096;
        let dt = k as f32 / n as f32;
        let mut blep = MinBlep::new();
        // settle, then measure
        let out: Vec<f32> = (0..2 * n)
            .map(|i| f((i as f64 * dt as f64).fract() as f32, dt, &mut blep))
            .skip(n)
            .collect();
        let mut d: Vec<Complex32> = out.iter().map(|&x| Complex32::new(x, 0.0)).collect();
        Fft::new(n).unwrap().forward(&mut d).unwrap();
        let mag: Vec<f32> = d[..n / 2].iter().map(|c| c.norm()).collect();
        let peak = mag.iter().cloned().fold(0.0f32, f32::max);
        (0..n / 2)
            .filter(|b| b % k != 0)
            .map(|b| 20.0 * (mag[b] / peak).log10())
            .fold(f32::MIN, f32::max)
    }

    #[test]
    fn saw_jumps_and_triangle_corners() {
        // (bin, worst saw alias, triangle) allowed; two-sample polyBLEP gets
        // −42, −29, −22 dB on the saw and −76, −54, −36 on the triangle, and
        // these are 50 dB better at least
        for (k, saw_limit, tri_limit) in [
            (43usize, -125.0, -140.0),
            (171, -100.0, -125.0),
            (427, -110.0, -105.0),
        ] {
            let saw = |blep: bool| {
                aliases(k, |p, dt, b| {
                    if !blep {
                        return 1.0 - 2.0 * p + crate::edge_correction(p, dt, 2.0, 0.0);
                    }
                    let y = 1.0 - 2.0 * p + b.next_sample();
                    if p + dt >= 1.0 {
                        b.add((p + dt - 1.0) / dt, [2.0, 0.0, 0.0, 0.0]);
                    }
                    y
                })
            };
            let tri = |blep: bool| {
                aliases(k, |p, dt, b| {
                    let y = if p < 0.5 {
                        4.0 * p - 1.0
                    } else {
                        3.0 - 4.0 * p
                    };
                    if !blep {
                        return y
                            + crate::edge_correction(p, dt, 0.0, 8.0 * dt)
                            + crate::edge_correction(
                                (p - 0.5).rem_euclid(1.0),
                                dt,
                                0.0,
                                -8.0 * dt,
                            );
                    }
                    let y = y + b.next_sample();
                    if p < 0.5 && p + dt >= 0.5 {
                        b.add((p + dt - 0.5) / dt, [0.0, -8.0 * dt, 0.0, 0.0]);
                    }
                    if p + dt >= 1.0 {
                        b.add((p + dt - 1.0) / dt, [0.0, 8.0 * dt, 0.0, 0.0]);
                    }
                    y
                })
            };
            let (s, s2, t, t2) = (saw(true), saw(false), tri(true), tri(false));
            assert!(
                s < s2 - 50.0 && t < t2 - 50.0,
                "bin {k}: polyBLEP {s2:.1} / {t2:.1} dB"
            );
            assert!(s < saw_limit, "saw bin {k}: {s:.1} dB");
            assert!(t < tri_limit, "triangle bin {k}: {t:.1} dB");
        }
    }

    #[test]
    fn every_order_counts_and_corrections_end_at_zero() {
        use std::f64::consts::TAU;
        // a sine synced at 2.5 × its cycle, correcting the restart's jumps up
        // to each order in turn
        let synced = |k: usize, orders: usize| {
            aliases(k, |p, dt, b| {
                let (p, dt) = (p as f64, dt as f64);
                let r = 2.5;
                let y = (TAU * r * p).sin() as f32 + b.next_sample();
                if p + dt >= 1.0 {
                    let w = TAU * r * dt;
                    // value and derivatives of sin(w·t) restarting at 0, less
                    // those it reached at the end of the cycle
                    let (s, c) = (TAU * r).sin_cos();
                    let after = [0.0, w, 0.0, -w * w * w];
                    let before = [s, w * c, -w * w * s, -w * w * w * c];
                    let mut jumps = [0.0f32; ORDERS];
                    for m in 0..orders {
                        jumps[m] = (after[m] - before[m]) as f32;
                    }
                    b.add(((p + dt - 1.0) / dt) as f32, jumps);
                }
                y
            })
        };
        let db: Vec<f32> = (0..=ORDERS).map(|o| synced(43, o)).collect();
        assert!(db[4] < -130.0, "all four orders: {:.1} dB", db[4]);
        // restarted half-way through its third cycle, it is back at 0 with
        // its slope and third derivative reversed and nothing else changed:
        // correcting each of those takes 20 dB or more off
        for m in [1, 3] {
            assert!(
                db[m + 1] < db[m] - 20.0,
                "order {m}: {:.1} → {:.1} dB",
                db[m],
                db[m + 1]
            );
        }
        // every residual ends at zero: no offset or drift left behind
        let t = &tables().data;
        for m in 0..ORDERS {
            for row in [0, STEPS / 2, STEPS] {
                let last = t[(row * LEN + LEN - 1) * ORDERS + m];
                assert!(last.abs() < 1e-6, "order {m} row {row}: ends at {last:e}");
            }
        }
        // and the step residual starts by cancelling the whole jump
        assert!((t[0] + 1.0).abs() < 1e-3, "starts at {}", t[0]);
    }
}
