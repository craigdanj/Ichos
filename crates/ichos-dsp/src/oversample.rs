//! Oversampling: run a nonlinear process at 2×–16× the sample rate so the
//! harmonics it makes above Nyquist are filtered out instead of folding back
//! into the audible band as aliasing.
//!
//! Each 2× step is a half-band low-pass, run polyphase at the lower rate, so
//! every multiply does useful work. Two kinds are offered ([`Phase`]):
//!
//! - **Linear**: symmetric FIR half-bands (Kaiser-windowed). No phase
//!   distortion, and a whole number of samples of latency, so a dry signal
//!   delayed by [`Oversampler::latency`] lines up exactly with the wet one.
//! - **Minimum**: polyphase IIR half-bands (two parallel chains of first-order
//!   allpasses, elliptic design). A few samples of latency and about a quarter
//!   of the work, at the cost of phase shift near the top of the band.
//!
//! Both pass 0–0.4535 × the base rate (20 kHz at 44.1 kHz) and reject
//! everything that would alias into it by at least [`STOPBAND_DB`].
//!
//! Filters are designed in `new`, which allocates; after that nothing does,
//! including [`Oversampler::set_factor`].

use std::f64::consts::PI;

/// Highest oversampling factor.
pub const MAX_FACTOR: usize = 16;
/// Top of the passband as a fraction of the base sample rate.
pub const PASSBAND: f64 = 0.4535;
/// Least rejection of anything that would alias into the passband, in dB.
pub const STOPBAND_DB: f64 = 110.0;

/// Filter style for an oversampler.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
#[non_exhaustive]
pub enum Phase {
    /// Linear-phase FIR: exact whole-sample latency, no phase distortion.
    #[default]
    Linear,
    /// Minimum-phase-like IIR: low latency, cheap.
    Minimum,
}

/// Stages for a factor (`factor` must be 1, 2, 4, 8 or 16).
fn stages_for(factor: usize) -> usize {
    assert!(
        factor.is_power_of_two() && factor <= MAX_FACTOR,
        "oversampling factor must be 1, 2, 4, 8 or 16, got {factor}"
    );
    factor.trailing_zeros() as usize
}

/// Transition band of the stage `k` steps up from the base rate, as a fraction
/// of that stage's higher rate. Later stages only have to keep their images
/// out of the passband, so their transition bands are far wider (and cheaper).
fn transition(k: usize) -> f64 {
    0.5 - PASSBAND / (1u32 << k) as f64
}

// ---------------------------------------------------------------------------
// Filter design
// ---------------------------------------------------------------------------

/// Kaiser-windowed half-band FIR meeting `atten` dB over transition `tbw`.
/// Returns the centre tap and the taps at odd offsets ±1, ±3, … from it.
fn design_fir(atten: f64, tbw: f64) -> (f64, Vec<f64>) {
    fn bessel_i0(x: f64) -> f64 {
        let (mut sum, mut term, mut k) = (1.0, 1.0, 1.0);
        while term > 1e-14 * sum {
            term *= (x / (2.0 * k)).powi(2);
            sum += term;
            k += 1.0;
        }
        sum
    }
    let beta = 0.1102 * (atten - 8.7);
    let taps = (atten - 7.95) / (14.36 * tbw) + 1.0;
    // half-band lengths are 4P − 1 with P non-zero taps either side
    let pairs = ((taps + 1.0) / 4.0).ceil() as usize;
    let half = (2 * pairs - 1) as f64;
    let tap = |t: f64| {
        let x = PI * t / 2.0;
        let window = bessel_i0(beta * (1.0 - (t / half).powi(2)).max(0.0).sqrt()) / bessel_i0(beta);
        0.5 * x.sin() / x * window
    };
    let side: Vec<f64> = (0..pairs).map(|j| tap((2 * j + 1) as f64)).collect();
    // unity gain at DC
    let dc = 0.5 + 2.0 * side.iter().sum::<f64>();
    (0.5 / dc, side.iter().map(|h| h / dc).collect())
}

/// Allpass coefficients of a polyphase IIR half-band meeting `atten` dB over
/// transition `tbw`, ascending (elliptic design via Jacobi theta series).
fn design_iir(atten: f64, tbw: f64) -> Vec<f64> {
    // selectivity k and nome q of the elliptic prototype
    let k = ((1.0 - 2.0 * tbw) * PI / 4.0).tan().powi(2);
    let kp = (1.0 - k * k).powf(0.25);
    let e = 0.5 * (1.0 - kp) / (1.0 + kp);
    let e4 = e.powi(4);
    let q = e * (1.0 + e4 * (2.0 + e4 * (15.0 + 150.0 * e4)));
    // filter order needed for the attenuation (odd, at least 3)
    let p = 10f64.powf(-atten / 10.0);
    let a = p / (1.0 - p);
    let mut order = ((a * a / 16.0).ln() / q.ln()).ceil() as usize;
    if order % 2 == 0 {
        order += 1;
    }
    let order = order.max(3);
    let n = order as f64;
    (1..=order / 2)
        .map(|c| {
            let c = c as f64;
            let mut num = 0.0;
            let mut i = 0;
            loop {
                let t = q.powi(i * (i + 1)) * ((2 * i + 1) as f64 * c * PI / n).sin();
                num += if i % 2 == 0 { t } else { -t };
                if t.abs() < 1e-100 {
                    break;
                }
                i += 1;
            }
            let mut den = 0.5;
            let mut i = 1;
            loop {
                let t = q.powi(i * i) * ((2 * i) as f64 * c * PI / n).cos();
                den += if i % 2 == 0 { t } else { -t };
                if t.abs() < 1e-100 {
                    break;
                }
                i += 1;
            }
            let w = num * q.powf(0.25) / den;
            let w2 = w * w;
            let x = ((1.0 - w2 * k) * (1.0 - w2 / k)).sqrt() / (1.0 + w2);
            (1.0 - x) / (1.0 + x)
        })
        .collect()
}

// ---------------------------------------------------------------------------
// One 2× stage
// ---------------------------------------------------------------------------

/// A history of the last `n` values kept twice over, so the newest `n` are
/// always one contiguous slice (oldest first).
#[derive(Debug, Clone)]
struct Ring {
    buf: Vec<f32>,
    pos: usize,
}

impl Ring {
    fn new(n: usize) -> Self {
        Self {
            buf: vec![0.0; 2 * n],
            pos: 0,
        }
    }

    #[inline]
    fn push(&mut self, x: f32) {
        let n = self.buf.len() / 2;
        self.buf[self.pos] = x;
        self.buf[self.pos + n] = x;
        self.pos = if self.pos + 1 == n { 0 } else { self.pos + 1 };
    }

    #[inline]
    fn window(&self) -> &[f32] {
        &self.buf[self.pos..self.pos + self.buf.len() / 2]
    }

    fn clear(&mut self) {
        self.buf.fill(0.0);
        self.pos = 0;
    }
}

/// The odd-tap half of a half-band FIR over a window of `2P` values:
/// `Σ h[j] · (w[P + j] + w[P − 1 − j])`.
#[inline]
fn symmetric(h: &[f32], w: &[f32]) -> f32 {
    let p = h.len();
    let (old, new) = w.split_at(p);
    let mut acc = 0.0;
    for (j, hj) in h.iter().enumerate() {
        acc += hj * (new[j] + old[p - 1 - j]);
    }
    acc
}

/// A chain of first-order allpasses `(a + z⁻¹) / (1 + a·z⁻¹)`.
#[derive(Debug, Clone)]
struct Allpasses {
    a: Vec<f32>,
    /// Last input and output of each section.
    s: Vec<[f32; 2]>,
}

impl Allpasses {
    fn new(a: Vec<f32>) -> Self {
        let s = vec![[0.0; 2]; a.len()];
        Self { a, s }
    }

    #[inline]
    fn process(&mut self, mut x: f32) -> f32 {
        for (a, s) in self.a.iter().zip(self.s.iter_mut()) {
            let y = a * (x - s[1]) + s[0];
            *s = [x, y];
            x = y;
        }
        x
    }

    /// Group delay at DC, in samples of the rate it runs at.
    fn dc_delay(&self) -> f64 {
        self.a
            .iter()
            .map(|&a| (1.0 - a as f64) / (1.0 + a as f64))
            .sum()
    }

    fn clear(&mut self) {
        self.s.fill([0.0; 2]);
    }
}

#[derive(Debug, Clone)]
enum Stage {
    /// Centre tap, odd taps, history (for upsampling: input; for
    /// downsampling: odd-phase input) and, downsampling, even-phase input.
    Fir {
        c: f32,
        h: Vec<f32>,
        a: Ring,
        b: Ring,
    },
    /// The two allpass branches of `H(z) = ½·(A₀(z²) + z⁻¹·A₁(z²))`.
    Iir { a0: Allpasses, a1: Allpasses },
}

impl Stage {
    fn new(phase: Phase, k: usize) -> Self {
        let tbw = transition(k);
        match phase {
            Phase::Linear => {
                let (c, h) = design_fir(STOPBAND_DB, tbw);
                let n = 2 * h.len();
                Stage::Fir {
                    c: c as f32,
                    h: h.iter().map(|&v| v as f32).collect(),
                    a: Ring::new(n),
                    b: Ring::new(n),
                }
            }
            Phase::Minimum => {
                let coefs = design_iir(STOPBAND_DB, tbw);
                let branch = |r: usize| {
                    Allpasses::new(coefs.iter().skip(r).step_by(2).map(|&v| v as f32).collect())
                };
                Stage::Iir {
                    a0: branch(0),
                    a1: branch(1),
                }
            }
        }
    }

    /// Group delay of the stage's half-band at DC, in samples of its higher
    /// rate, with low-rate sample `n` taken as high-rate sample `2n`.
    fn delay(&self) -> f64 {
        match self {
            Stage::Fir { h, .. } => (2 * h.len() - 1) as f64,
            Stage::Iir { a0, a1 } => (2.0 * a0.dc_delay() + 2.0 * a1.dc_delay() + 1.0) / 2.0,
        }
    }

    /// One input in, two outputs (in time order) at twice the rate.
    #[inline]
    fn up(&mut self, x: f32) -> [f32; 2] {
        match self {
            Stage::Fir { c, h, a, .. } => {
                a.push(x);
                let w = a.window();
                // zero-stuffed input × 2: even outputs take the odd taps,
                // odd outputs the centre tap alone
                [2.0 * symmetric(h, w), 2.0 * *c * w[h.len()]]
            }
            Stage::Iir { a0, a1 } => [a0.process(x), a1.process(x)],
        }
    }

    /// Two inputs (in time order) in, one output at half the rate.
    #[inline]
    fn down(&mut self, even: f32, odd: f32) -> f32 {
        match self {
            Stage::Fir { c, h, a, b } => {
                a.push(odd);
                b.push(even);
                symmetric(h, a.window()) + *c * b.window()[h.len()]
            }
            Stage::Iir { a0, a1 } => 0.5 * (a0.process(odd) + a1.process(even)),
        }
    }

    fn clear(&mut self) {
        match self {
            Stage::Fir { a, b, .. } => {
                a.clear();
                b.clear();
            }
            Stage::Iir { a0, a1 } => {
                a0.clear();
                a1.clear();
            }
        }
    }
}

/// A short delay at the oversampled rate that rounds a linear-phase chain's
/// latency up to whole base-rate samples.
#[derive(Debug, Clone, Default)]
struct Pad {
    buf: [f32; MAX_FACTOR],
    len: usize,
    pos: usize,
}

impl Pad {
    #[inline]
    fn process(&mut self, x: f32) -> f32 {
        if self.len == 0 {
            return x;
        }
        let y = self.buf[self.pos];
        self.buf[self.pos] = x;
        self.pos = if self.pos + 1 == self.len {
            0
        } else {
            self.pos + 1
        };
        y
    }

    fn set(&mut self, len: usize) {
        *self = Self {
            len,
            ..Self::default()
        };
    }
}

/// The stages and settings an [`Upsampler`] and [`Downsampler`] share.
#[derive(Debug, Clone)]
struct Chain {
    phase: Phase,
    /// Stage `k` steps between 2^k and 2^(k+1) × the base rate.
    stages: Vec<Stage>,
    factor: usize,
    pad: Pad,
    /// Latency in base-rate samples (exact for linear phase, at DC otherwise).
    latency: f64,
}

impl Chain {
    fn new(factor: usize, max_factor: usize, phase: Phase, up: bool) -> Self {
        let max = stages_for(max_factor.max(factor));
        let mut chain = Self {
            phase,
            stages: (0..max).map(|k| Stage::new(phase, k)).collect(),
            factor: 1,
            pad: Pad::default(),
            latency: 0.0,
        };
        chain.set_factor(factor, up);
        chain
    }

    fn set_factor(&mut self, factor: usize, up: bool) {
        let n = stages_for(factor);
        assert!(
            n <= self.stages.len(),
            "factor {factor} is above the oversampler's maximum"
        );
        self.factor = factor;
        // each stage's delay in samples of the top rate
        let top: f64 = self.stages[..n]
            .iter()
            .enumerate()
            .map(|(k, s)| {
                // the downsampler's output sample n is its input 2n: one less
                let d = if up { s.delay() } else { s.delay() - 1.0 };
                d * (1usize << (n - k - 1)) as f64
            })
            .sum();
        let pad = match self.phase {
            Phase::Linear => (factor - (top.round() as usize) % factor) % factor,
            Phase::Minimum => 0,
        };
        self.pad.set(pad);
        self.latency = (top + pad as f64) / factor as f64;
        self.reset();
    }

    fn reset(&mut self) {
        for s in &mut self.stages {
            s.clear();
        }
        let len = self.pad.len;
        self.pad.set(len);
    }
}

/// Raises a signal to `factor` × its sample rate, one sample at a time.
#[derive(Debug, Clone)]
pub struct Upsampler(Chain);

impl Upsampler {
    /// An upsampler at `factor` (1, 2, 4, 8 or 16) that can later be switched
    /// to any factor up to `max_factor`. Allocates.
    pub fn new(factor: usize, max_factor: usize, phase: Phase) -> Self {
        Self(Chain::new(factor, max_factor, phase, true))
    }

    /// Switches factor (up to the `max_factor` given to `new`) and clears the
    /// history. Doesn't allocate.
    pub fn set_factor(&mut self, factor: usize) {
        self.0.set_factor(factor, true);
    }

    pub fn factor(&self) -> usize {
        self.0.factor
    }

    /// Delay in base-rate samples: whole for [`Phase::Linear`], the group
    /// delay at DC (rounded) for [`Phase::Minimum`].
    pub fn latency(&self) -> usize {
        self.0.latency.round() as usize
    }

    /// Writes `factor` samples for one input into `out[..factor]`.
    #[inline]
    pub fn process(&mut self, x: f32, out: &mut [f32]) {
        let n = self.0.factor;
        let out = &mut out[..n];
        out[0] = x;
        let mut tmp = [0.0f32; MAX_FACTOR];
        let mut len = 1;
        for stage in &mut self.0.stages[..n.trailing_zeros() as usize] {
            for i in 0..len {
                let [a, b] = stage.up(out[i]);
                tmp[2 * i] = a;
                tmp[2 * i + 1] = b;
            }
            len *= 2;
            out[..len].copy_from_slice(&tmp[..len]);
        }
        for s in out.iter_mut() {
            *s = self.0.pad.process(*s);
        }
    }

    pub fn reset(&mut self) {
        self.0.reset();
    }
}

/// Brings a signal at `factor` × the base rate back down, filtering out
/// everything that would alias.
#[derive(Debug, Clone)]
pub struct Downsampler(Chain);

impl Downsampler {
    /// A downsampler from `factor` (1, 2, 4, 8 or 16) that can later be
    /// switched to any factor up to `max_factor`. Allocates.
    pub fn new(factor: usize, max_factor: usize, phase: Phase) -> Self {
        Self(Chain::new(factor, max_factor, phase, false))
    }

    /// Switches factor (up to the `max_factor` given to `new`) and clears the
    /// history. Doesn't allocate.
    pub fn set_factor(&mut self, factor: usize) {
        self.0.set_factor(factor, false);
    }

    pub fn factor(&self) -> usize {
        self.0.factor
    }

    /// Delay in base-rate samples: whole for [`Phase::Linear`], the group
    /// delay at DC (rounded) for [`Phase::Minimum`].
    pub fn latency(&self) -> usize {
        self.0.latency.round() as usize
    }

    /// Takes `factor` oversampled inputs (`xs[..factor]`, in time order) and
    /// returns one base-rate output.
    #[inline]
    pub fn process(&mut self, xs: &[f32]) -> f32 {
        let n = self.0.factor;
        let mut buf = [0.0f32; MAX_FACTOR];
        for (b, &x) in buf.iter_mut().zip(&xs[..n]) {
            *b = self.0.pad.process(x);
        }
        let mut len = n;
        for stage in self.0.stages[..n.trailing_zeros() as usize]
            .iter_mut()
            .rev()
        {
            len /= 2;
            for i in 0..len {
                buf[i] = stage.down(buf[2 * i], buf[2 * i + 1]);
            }
        }
        buf[0]
    }

    pub fn reset(&mut self) {
        self.0.reset();
    }
}

/// An [`Upsampler`] and [`Downsampler`] around a per-sample process.
///
/// ```
/// use ichos_dsp::{Oversampler, Phase};
/// let mut os = Oversampler::new(4, 16, Phase::Linear);
/// let y = os.process(0.5, |x| (3.0 * x).tanh());
/// assert!(y.is_finite());
/// ```
#[derive(Debug, Clone)]
pub struct Oversampler {
    up: Upsampler,
    down: Downsampler,
}

impl Oversampler {
    /// See [`Upsampler::new`]. Allocates.
    pub fn new(factor: usize, max_factor: usize, phase: Phase) -> Self {
        Self {
            up: Upsampler::new(factor, max_factor, phase),
            down: Downsampler::new(factor, max_factor, phase),
        }
    }

    /// Switches factor and clears the history. Doesn't allocate.
    pub fn set_factor(&mut self, factor: usize) {
        self.up.set_factor(factor);
        self.down.set_factor(factor);
    }

    pub fn factor(&self) -> usize {
        self.up.factor()
    }

    /// Round-trip delay in base-rate samples. For [`Phase::Linear`] it's
    /// exact: delay a dry signal by this much to mix it with the output.
    pub fn latency(&self) -> usize {
        (self.up.0.latency + self.down.0.latency).round() as usize
    }

    /// Runs `f` on each of `factor` oversampled copies of `x` and returns the
    /// result at the base rate.
    #[inline]
    pub fn process(&mut self, x: f32, mut f: impl FnMut(f32) -> f32) -> f32 {
        let mut buf = [0.0f32; MAX_FACTOR];
        let n = self.up.factor();
        self.up.process(x, &mut buf);
        for s in &mut buf[..n] {
            *s = f(*s);
        }
        self.down.process(&buf[..n])
    }

    pub fn reset(&mut self) {
        self.up.reset();
        self.down.reset();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const FACTORS: [usize; 4] = [2, 4, 8, 16];
    const PHASES: [Phase; 2] = [Phase::Linear, Phase::Minimum];
    /// DFT length in base-rate samples; test tones sit exactly on its bins so
    /// a plain DFT has no leakage.
    const N: usize = 4096;
    /// Base-rate samples to let filters settle first.
    const SETTLE: usize = 2048;

    fn tone(bin: f64, len: usize, i: usize) -> f32 {
        (std::f64::consts::TAU * bin * i as f64 / len as f64).sin() as f32
    }

    /// Amplitude of the component at `bin` of `x` (exact bins only).
    fn amplitude(x: &[f32], bin: f64) -> f64 {
        let n = x.len() as f64;
        let (mut re, mut im) = (0.0, 0.0);
        for (i, &v) in x.iter().enumerate() {
            let t = std::f64::consts::TAU * bin * i as f64 / n;
            re += v as f64 * t.cos();
            im += v as f64 * t.sin();
        }
        2.0 * (re * re + im * im).sqrt() / n
    }

    fn db(x: f64) -> f64 {
        20.0 * x.max(1e-30).log10()
    }

    #[test]
    fn filter_sizes() {
        for k in 0..4 {
            let (_, fir) = design_fir(STOPBAND_DB, transition(k));
            let iir = design_iir(STOPBAND_DB, transition(k));
            eprintln!(
                "stage {k}: transition {:.4}, FIR {} taps ({} multiplies), IIR {} allpasses",
                transition(k),
                4 * fir.len() - 1,
                fir.len() + 1,
                iir.len()
            );
        }
        assert!(
            design_iir(STOPBAND_DB, transition(0))
                .iter()
                .all(|&a| (0.0..1.0).contains(&a)),
            "stable allpasses"
        );
    }

    #[test]
    fn round_trip_is_flat_across_the_passband() {
        for phase in PHASES {
            for factor in FACTORS {
                let mut worst: f64 = 0.0;
                // 23 Hz .. 0.45 × the base rate (bins of N)
                for bin in [2.0, 50.0, 300.0, 900.0, 1500.0, 1800.0, 1857.0] {
                    let mut os = Oversampler::new(factor, factor, phase);
                    let y: Vec<f32> = (0..SETTLE + N)
                        .map(|i| os.process(tone(bin, N, i), |x| x))
                        .collect();
                    worst = worst.max(db(amplitude(&y[SETTLE..], bin)).abs());
                }
                assert!(worst < 0.001, "{phase:?} {factor}×: ripple {worst:.5} dB");
            }
        }
    }

    #[test]
    fn upsampling_rejects_images() {
        for phase in PHASES {
            for factor in FACTORS {
                let mut up = Upsampler::new(factor, factor, phase);
                let mut out = vec![0.0f32; (SETTLE + N) * factor];
                for (i, frame) in out.chunks_exact_mut(factor).enumerate() {
                    up.process(0.5 * tone(1801.0, N, i), frame);
                }
                let y = &out[SETTLE * factor..];
                let wanted = amplitude(y, 1801.0);
                assert!(
                    (db(wanted / 0.5)).abs() < 0.001,
                    "{phase:?} {factor}×: passes the tone"
                );
                // images sit at m·fs ± f for each multiple of the base rate below the top Nyquist
                let mut worst = f64::NEG_INFINITY;
                for m in 1..=factor / 2 {
                    for bin in [m as f64 * N as f64 - 1801.0, m as f64 * N as f64 + 1801.0] {
                        if bin < (N * factor / 2) as f64 {
                            worst = worst.max(db(amplitude(y, bin) / wanted));
                        }
                    }
                }
                assert!(
                    worst < -STOPBAND_DB + 3.0,
                    "{phase:?} {factor}×: images at {worst:.1} dB"
                );
            }
        }
    }

    #[test]
    fn downsampling_rejects_aliases() {
        for phase in PHASES {
            for factor in FACTORS {
                let mut worst = f64::NEG_INFINITY;
                // tones above the base Nyquist whose aliases land in the passband
                let top = (N * factor) as f64;
                for frac in [0.55, 0.6, 0.8, 0.97, 1.03, 1.45, 2.2, 3.5, 5.9, 7.95] {
                    let bin = (frac * N as f64).round();
                    let folded = bin % N as f64;
                    let folded = folded.min(N as f64 - folded);
                    if bin >= top / 2.0 || folded > PASSBAND * N as f64 {
                        continue;
                    }
                    let mut down = Downsampler::new(factor, factor, phase);
                    let input: Vec<f32> = (0..(SETTLE + N) * factor)
                        .map(|i| tone(bin, N * factor, i))
                        .collect();
                    let y: Vec<f32> = input
                        .chunks_exact(factor)
                        .map(|c| down.process(c))
                        .collect();
                    worst = worst.max(db(amplitude(&y[SETTLE..], folded)));
                }
                assert!(
                    worst < -STOPBAND_DB + 3.0,
                    "{phase:?} {factor}×: aliases at {worst:.1} dB"
                );
            }
        }
    }

    /// The shift that best lines `y` up with `x` delayed.
    fn best_shift(x: &[f32], y: &[f32]) -> (usize, f64) {
        (0..160)
            .map(|d| {
                let err: f64 = (200..x.len() - 160)
                    .map(|i| (y[i + d] as f64 - x[i] as f64).powi(2))
                    .sum();
                (d, err / (x.len() - 360) as f64)
            })
            .min_by(|a, b| a.1.total_cmp(&b.1))
            .unwrap()
    }

    #[test]
    fn linear_phase_latency_is_exact() {
        for factor in [1, 2, 4, 8, 16] {
            let mut os = Oversampler::new(factor, 16, Phase::Linear);
            // band-limited noise-ish: a few passband partials
            let x: Vec<f32> = (0..8192)
                .map(|i| 0.3 * (tone(37.0, N, i) + tone(611.0, N, i) + tone(1777.0, N, i)))
                .collect();
            let y: Vec<f32> = x.iter().map(|&v| os.process(v, |s| s)).collect();
            let (d, err) = best_shift(&x, &y);
            assert_eq!(d, os.latency(), "{factor}×");
            assert!(
                err < 1e-10,
                "{factor}×: dry and wet line up exactly (err {err:e})"
            );
            // the halves report whole samples that add up
            let (up, down) = (
                Upsampler::new(factor, 16, Phase::Linear),
                Downsampler::new(factor, 16, Phase::Linear),
            );
            assert_eq!(up.latency() + down.latency(), os.latency());
            assert!((up.0.latency.fract()).abs() < 1e-9 && (down.0.latency.fract()).abs() < 1e-9);
            eprintln!("linear {factor}×: latency {} samples", os.latency());
        }
    }

    #[test]
    fn minimum_phase_is_low_latency() {
        for factor in FACTORS {
            let mut os = Oversampler::new(factor, factor, Phase::Minimum);
            let x: Vec<f32> = (0..8192).map(|i| tone(9.0, N, i)).collect();
            let y: Vec<f32> = x.iter().map(|&v| os.process(v, |s| s)).collect();
            let (d, _) = best_shift(&x, &y);
            assert!(
                d.abs_diff(os.latency()) <= 1,
                "{factor}×: measured {d}, reported {}",
                os.latency()
            );
            assert!(os.latency() < Oversampler::new(factor, factor, Phase::Linear).latency() / 3);
            eprintln!("minimum {factor}×: latency {} samples", os.latency());
        }
    }

    #[test]
    fn set_factor_switches_and_clears() {
        let mut os = Oversampler::new(2, 16, Phase::Linear);
        for i in 0..1000 {
            os.process(tone(100.0, N, i), |x| x);
        }
        os.set_factor(8);
        assert_eq!(os.factor(), 8);
        assert_eq!(os.process(0.0, |x| x), 0.0, "history cleared");
        let fresh = Oversampler::new(8, 8, Phase::Linear);
        assert_eq!(os.latency(), fresh.latency());
    }

    #[test]
    fn oversampling_cuts_aliasing_from_a_waveshaper() {
        // a hard clipper on a high tone: harmonics far above Nyquist
        let measure = |factor: usize| {
            let mut os = Oversampler::new(factor, 16, Phase::Linear);
            let bin = 293.0; // ≈ 3.4 kHz at 48 kHz
            let y: Vec<f32> = (0..SETTLE + N)
                .map(|i| os.process(tone(bin, N, i), |x| (3.0 * x).clamp(-1.0, 1.0)))
                .collect();
            let y = &y[SETTLE..];
            // energy not at a harmonic of the tone, within the passband
            let mut spec = vec![0.0f64; N / 2];
            for (k, s) in spec
                .iter_mut()
                .enumerate()
                .take((PASSBAND * N as f64) as usize)
                .skip(1)
            {
                *s = amplitude(y, k as f64).powi(2);
            }
            let harm: f64 = spec
                .iter()
                .enumerate()
                .filter(|(k, _)| k % 293 == 0)
                .map(|(_, e)| e)
                .sum();
            let other: f64 = spec
                .iter()
                .enumerate()
                .filter(|(k, _)| k % 293 != 0)
                .map(|(_, e)| e)
                .sum();
            10.0 * (other / harm).log10()
        };
        let (x1, x4, x16) = (measure(1), measure(4), measure(16));
        eprintln!("hard clip at 3.4 kHz: aliasing 1× {x1:.1} dB, 4× {x4:.1} dB, 16× {x16:.1} dB");
        assert!(x4 < x1 - 15.0 && x16 < x4 - 15.0);
    }
}
