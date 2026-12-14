use std::f32::consts::PI;

/// Which output of the state-variable filter to use.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
#[non_exhaustive]
pub enum FilterMode {
    #[default]
    LowPass,
    HighPass,
    BandPass,
    Notch,
}

/// A 12 dB/octave state-variable filter (Andrew Simper's trapezoidal design).
///
/// Stable under fast cutoff modulation, so it's safe to update every sample.
#[derive(Debug, Clone)]
pub struct Svf {
    pub mode: FilterMode,
    k: f32,
    a1: f32,
    a2: f32,
    a3: f32,
    ic1: f32,
    ic2: f32,
}

impl Default for Svf {
    fn default() -> Self {
        let mut f = Self {
            mode: FilterMode::LowPass,
            k: 0.0,
            a1: 0.0,
            a2: 0.0,
            a3: 0.0,
            ic1: 0.0,
            ic2: 0.0,
        };
        f.set(1000.0, 0.707, 48_000.0);
        f
    }
}

impl Svf {
    pub fn new(mode: FilterMode) -> Self {
        Self {
            mode,
            ..Self::default()
        }
    }

    /// Sets the cutoff (Hz) and resonance (Q, 0.5 is gentle, 10+ rings).
    pub fn set(&mut self, cutoff_hz: f32, q: f32, sample_rate: f64) {
        let sample_rate = sample_rate as f32;
        let cutoff = cutoff_hz.clamp(10.0, sample_rate * 0.49);
        let g = (PI * cutoff / sample_rate).tan();
        self.k = 1.0 / q.max(0.05);
        self.a1 = 1.0 / (1.0 + g * (g + self.k));
        self.a2 = g * self.a1;
        self.a3 = g * self.a2;
    }

    pub fn reset(&mut self) {
        self.ic1 = 0.0;
        self.ic2 = 0.0;
    }

    #[inline]
    pub fn process(&mut self, input: f32) -> f32 {
        let v3 = input - self.ic2;
        let v1 = self.a1 * self.ic1 + self.a2 * v3;
        let v2 = self.ic2 + self.a2 * self.ic1 + self.a3 * v3;
        self.ic1 = 2.0 * v1 - self.ic1;
        self.ic2 = 2.0 * v2 - self.ic2;
        match self.mode {
            FilterMode::LowPass => v2,
            FilterMode::BandPass => v1,
            FilterMode::HighPass => input - self.k * v1 - v2,
            FilterMode::Notch => input - self.k * v1,
        }
    }
}

/// How steep a [`SteepFilter`] is: 12 dB per octave per two poles.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
#[non_exhaustive]
pub enum Slope {
    Db12,
    #[default]
    Db24,
    Db36,
    Db48,
}

impl Slope {
    /// Second-order sections in the cascade.
    pub fn sections(self) -> usize {
        match self {
            Self::Db12 => 1,
            Self::Db24 => 2,
            Self::Db36 => 3,
            Self::Db48 => 4,
        }
    }
}

/// One trapezoidal state-variable section, in 64-bit (a steep low cutoff
/// cascades small differences that 32-bit would round away).
#[derive(Debug, Clone, Copy, Default)]
struct Section {
    k: f64,
    a1: f64,
    a2: f64,
    a3: f64,
    ic1: f64,
    ic2: f64,
}

impl Section {
    #[inline]
    fn set(&mut self, g: f64, q: f64) {
        self.k = 1.0 / q;
        self.a1 = 1.0 / (1.0 + g * (g + self.k));
        self.a2 = g * self.a1;
        self.a3 = g * self.a2;
    }

    /// (low, band, high) outputs.
    #[inline]
    fn tick(&mut self, x: f64) -> (f64, f64, f64) {
        let v3 = x - self.ic2;
        let v1 = self.a1 * self.ic1 + self.a2 * v3;
        let v2 = self.ic2 + self.a2 * self.ic1 + self.a3 * v3;
        self.ic1 = 2.0 * v1 - self.ic1;
        self.ic2 = 2.0 * v2 - self.ic2;
        (v2, v1, x - self.k * v1 - v2)
    }
}

/// A 12 to 48 dB/octave filter: up to four state-variable sections in
/// series, tuned together as one Butterworth filter.
///
/// Stacking identical sections (the usual shortcut) rounds the knee and
/// puts the −3 dB point well below the cutoff (−12 dB at the cutoff for
/// four of them). Here each section gets the Q of its pole pair in a
/// Butterworth filter of the whole order, so the passband is maximally flat
/// and the cutoff is exactly −3 dB at every slope. Resonance raises the Q
/// of the sharpest section only, giving one clean peak at the cutoff rather
/// than a stack of them.
///
/// The band-pass puts band-pass sections in series and narrows each one so
/// the −3 dB bandwidth stays what `q` says (cutoff / q), with the skirts
/// falling 6 dB/octave per section on each side.
///
/// Like [`Svf`], it is stable under per-sample modulation.
///
/// ```
/// use ichos_dsp::{FilterMode, Slope, SteepFilter};
///
/// let mut f = SteepFilter::new(FilterMode::LowPass, Slope::Db48);
/// f.set(2000.0, 0.0, 48_000.0);
/// let y = f.process(0.5);
/// assert!(y.is_finite());
/// ```
#[derive(Debug, Clone)]
pub struct SteepFilter {
    mode: FilterMode,
    slope: Slope,
    sections: [Section; 4],
}

impl SteepFilter {
    /// `Notch` is treated as `BandPass` rejected: the input minus the band.
    pub fn new(mode: FilterMode, slope: Slope) -> Self {
        let mut f = Self {
            mode,
            slope,
            sections: [Section::default(); 4],
        };
        f.set(1000.0, 0.0, 48_000.0);
        f
    }

    pub fn mode(&self) -> FilterMode {
        self.mode
    }

    pub fn slope(&self) -> Slope {
        self.slope
    }

    /// Changes the output; call [`set`](Self::set) afterwards (the band-pass
    /// tunes its sections differently).
    pub fn set_mode(&mut self, mode: FilterMode) {
        self.mode = mode;
    }

    /// Changes the slope; call [`set`](Self::set) afterwards. Sections that
    /// come into use start from silence.
    pub fn set_slope(&mut self, slope: Slope) {
        for s in &mut self.sections[self.slope.sections().min(slope.sections())..] {
            s.ic1 = 0.0;
            s.ic2 = 0.0;
        }
        self.slope = slope;
    }

    /// Cutoff (Hz) and resonance. For low- and high-pass, resonance goes
    /// from 0 (flat Butterworth) to 1 (a peak of +23 dB). For band-pass
    /// and notch it is ignored and the bandwidth is `cutoff / q`, given by
    /// [`set_band`](Self::set_band). One `tan`: fine every sample.
    #[inline]
    pub fn set(&mut self, cutoff_hz: f32, resonance: f32, sample_rate: f64) {
        self.set_band(
            cutoff_hz,
            resonance,
            std::f32::consts::FRAC_1_SQRT_2,
            sample_rate,
        );
    }

    /// Like [`set`](Self::set), with the band-pass/notch Q as well.
    #[inline]
    pub fn set_band(&mut self, cutoff_hz: f32, resonance: f32, q: f32, sample_rate: f64) {
        let sample_rate = sample_rate as f32;
        let sr = f64::from(sample_rate.max(1.0));
        let fc = f64::from(cutoff_hz).clamp(10.0, 0.49 * sr);
        let g = (std::f64::consts::PI * fc / sr).tan();
        let n = self.slope.sections();
        if matches!(self.mode, FilterMode::BandPass | FilterMode::Notch) {
            // n equal sections whose product is 3 dB down at fc·(1 ± 1/2q)
            let q = f64::from(q).clamp(0.05, 100.0) * (2f64.powf(1.0 / n as f64) - 1.0).sqrt();
            for s in &mut self.sections[..n] {
                s.set(g, q);
            }
            return;
        }
        // Butterworth of order 2n: pole pairs at θ = π(2i+1)/(4n), Q = 1/(2cos θ)
        let res = f64::from(resonance).clamp(0.0, 1.0);
        for (i, s) in self.sections[..n].iter_mut().enumerate() {
            let theta = std::f64::consts::PI * (2 * i + 1) as f64 / (4 * n) as f64;
            let mut q = 0.5 / theta.cos();
            if i == n - 1 {
                // the sharpest pair: up to 20× its Q
                q *= 20f64.powf(res);
            }
            s.set(g, q);
        }
    }

    pub fn reset(&mut self) {
        for s in &mut self.sections {
            s.ic1 = 0.0;
            s.ic2 = 0.0;
        }
    }

    #[inline]
    pub fn process(&mut self, input: f32) -> f32 {
        let x = f64::from(input);
        let mut v = x;
        for s in &mut self.sections[..self.slope.sections()] {
            let (lp, bp, hp) = s.tick(v);
            v = match self.mode {
                FilterMode::LowPass => lp,
                FilterMode::HighPass => hp,
                // k·bp has unity gain at the centre
                FilterMode::BandPass | FilterMode::Notch => s.k * bp,
            };
        }
        if self.mode == FilterMode::Notch {
            (x - v) as f32
        } else {
            v as f32
        }
    }

    pub fn process_block(&mut self, buf: &mut [f32]) {
        for s in buf {
            *s = self.process(*s);
        }
    }
}

/// Removes DC offset: a second-order Butterworth high-pass, 5 Hz by
/// default, in 64-bit.
///
/// The usual one-pole blocker (`y = x − x₁ + R·y₁`) has to sit low to
/// spare the bass and still takes 0.26 dB off 20 Hz at a 5 Hz corner. Two
/// poles fall away twice as fast below the corner, so at the same corner
/// 20 Hz loses 0.02 dB and DC is gone sooner. Its gain at DC is exactly
/// zero.
///
/// ```
/// use ichos_dsp::DcBlocker;
///
/// let mut dc = DcBlocker::new(48_000.0);
/// let mut y = 0.0;
/// for _ in 0..48_000 {
///     y = dc.process(0.5); // a constant offset
/// }
/// assert!(y.abs() < 1e-4);
/// ```
#[derive(Debug, Clone)]
pub struct DcBlocker {
    section: Section,
    cutoff: f32,
}

impl DcBlocker {
    /// A 5 Hz blocker.
    pub fn new(sample_rate: f64) -> Self {
        let mut d = Self {
            section: Section::default(),
            cutoff: 5.0,
        };
        d.set_sample_rate(sample_rate);
        d
    }

    /// Moves the corner (1 to 200 Hz).
    pub fn set_cutoff(&mut self, hz: f32, sample_rate: f64) {
        self.cutoff = hz.clamp(1.0, 200.0);
        self.set_sample_rate(sample_rate);
    }

    pub fn set_sample_rate(&mut self, sample_rate: f64) {
        let sample_rate = sample_rate as f32;
        let sr = f64::from(sample_rate.max(1000.0));
        let g = (std::f64::consts::PI * f64::from(self.cutoff) / sr).tan();
        self.section.set(g, std::f64::consts::FRAC_1_SQRT_2);
    }

    pub fn reset(&mut self) {
        self.section.ic1 = 0.0;
        self.section.ic2 = 0.0;
    }

    #[inline]
    pub fn process(&mut self, input: f32) -> f32 {
        self.section.tick(f64::from(input)).2 as f32
    }

    pub fn process_block(&mut self, buf: &mut [f32]) {
        for s in buf {
            *s = self.process(*s);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Oscillator, Waveform};

    fn rms_through(mode: FilterMode, freq: f32) -> f32 {
        let sr = 48_000.0;
        let mut filter = Svf::new(mode);
        filter.set(1_000.0, 0.707, sr);
        let mut osc = Oscillator::new(Waveform::Sine);
        osc.set_frequency(freq, sr);
        let out: Vec<f32> = (0..48_000)
            .map(|_| filter.process(osc.next_sample()))
            .skip(4_800)
            .collect();
        (out.iter().map(|s| s * s).sum::<f32>() / out.len() as f32).sqrt()
    }

    #[test]
    fn lowpass_and_highpass_attenuate_the_right_side() {
        let full = std::f32::consts::FRAC_1_SQRT_2;
        assert!(rms_through(FilterMode::LowPass, 100.0) > 0.95 * full);
        assert!(rms_through(FilterMode::LowPass, 10_000.0) < 0.02 * full);
        assert!(rms_through(FilterMode::HighPass, 10_000.0) > 0.95 * full);
        assert!(rms_through(FilterMode::HighPass, 100.0) < 0.02 * full);
    }

    /// Gain (dB) of a sine at `hz` through `f`.
    fn gain_db(f: &mut SteepFilter, hz: f64) -> f64 {
        f.reset();
        let w = std::f64::consts::TAU * hz / 48_000.0;
        let n = 96_000;
        let out: Vec<f64> = (0..n)
            .map(|i| f64::from(f.process((w * i as f64).sin() as f32)))
            .collect();
        let tail = &out[n / 2..];
        let rms = (tail.iter().map(|s| s * s).sum::<f64>() / tail.len() as f64).sqrt();
        20.0 * (rms * std::f64::consts::SQRT_2).log10()
    }

    #[test]
    fn steep_slopes_are_butterworth_with_the_cutoff_at_3_db() {
        for slope in [Slope::Db12, Slope::Db24, Slope::Db36, Slope::Db48] {
            let order = 2 * slope.sections() as i32;
            for (mode, fc) in [
                (FilterMode::LowPass, 1000.0),
                (FilterMode::HighPass, 1000.0),
                (FilterMode::LowPass, 40.0),
            ] {
                let mut f = SteepFilter::new(mode, slope);
                f.set(fc as f32, 0.0, 48_000.0);
                for ratio in [0.25, 0.5, 0.8, 1.0, 1.25, 2.0, 4.0] {
                    // the trapezoidal rule maps the analog frequency axis
                    // through tan: exact at the cutoff, steeper towards Nyquist
                    let warp = |hz: f64| (std::f64::consts::PI * hz / 48_000.0).tan();
                    let r = warp(fc * ratio) / warp(fc);
                    let x: f64 = if mode == FilterMode::LowPass {
                        r
                    } else {
                        1.0 / r
                    };
                    let analog = -10.0 * (1.0 + x.powi(2 * order)).log10();
                    if analog < -100.0 {
                        continue;
                    }
                    let got = gain_db(&mut f, fc * ratio);
                    assert!(
                        (got - analog).abs() < 0.02,
                        "{mode:?} {slope:?} {fc} Hz at ×{ratio}: {got:.2} vs {analog:.2}"
                    );
                }
            }
        }
        // the shortcut this replaces: four identical sections are 12 dB down at the cutoff
        let mut naive = Svf::new(FilterMode::LowPass);
        naive.set(1000.0, 0.707, 48_000.0);
        let mut chain = [naive.clone(), naive.clone(), naive.clone(), naive];
        let w = std::f32::consts::TAU * 1000.0 / 48_000.0;
        let out: Vec<f32> = (0..48_000)
            .map(|i| {
                chain
                    .iter_mut()
                    .fold((w * i as f32).sin(), |v, s| s.process(v))
            })
            .collect();
        let rms = (out[24_000..].iter().map(|s| s * s).sum::<f32>() / 24_000.0).sqrt();
        assert!((20.0 * (rms * std::f32::consts::SQRT_2).log10() + 12.04).abs() < 0.1);
    }

    #[test]
    fn steep_resonance_makes_one_peak_at_the_cutoff() {
        for slope in [Slope::Db24, Slope::Db48] {
            let mut f = SteepFilter::new(FilterMode::LowPass, slope);
            f.set(1000.0, 1.0, 48_000.0);
            let peak = gain_db(&mut f, 1000.0);
            assert!(peak > 20.0, "{slope:?}: {peak:.1} dB at the cutoff");
            for hz in [500.0, 800.0, 1250.0] {
                assert!(gain_db(&mut f, hz) < peak - 6.0, "{slope:?} at {hz}");
            }
            assert!(
                gain_db(&mut f, 100.0).abs() < 0.1,
                "{slope:?}: passband stays at 0 dB"
            );
        }
    }

    #[test]
    fn steep_band_pass_keeps_its_bandwidth() {
        for slope in [Slope::Db12, Slope::Db24, Slope::Db48] {
            let mut f = SteepFilter::new(FilterMode::BandPass, slope);
            f.set_band(1000.0, 0.0, 2.0, 48_000.0);
            assert!(gain_db(&mut f, 1000.0).abs() < 0.02, "{slope:?} centre");
            // Q 2: 3 dB down where |x - 1/x| = 1/2
            let upper = 1000.0 * (0.25 + (1.0f64 + 1.0 / 16.0).sqrt());
            let edge = gain_db(&mut f, upper);
            assert!(
                (edge + 3.01).abs() < 0.1,
                "{slope:?}: {edge:.2} dB at the band edge"
            );
            let mut notch = SteepFilter::new(FilterMode::Notch, slope);
            notch.set_band(1000.0, 0.0, 2.0, 48_000.0);
            assert!(gain_db(&mut notch, 1000.0) < -60.0, "{slope:?} notch depth");
        }
    }

    #[test]
    fn steep_filter_is_stable_under_modulation() {
        let mut seed = 3u32;
        let mut rand = || {
            seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            (seed >> 8) as f32 / (1u32 << 24) as f32
        };
        for mode in [
            FilterMode::LowPass,
            FilterMode::HighPass,
            FilterMode::BandPass,
        ] {
            let mut f = SteepFilter::new(mode, Slope::Db48);
            for i in 0..200_000 {
                if i % 50_000 == 0 {
                    f.set_slope([Slope::Db12, Slope::Db24, Slope::Db36, Slope::Db48][i / 50_000]);
                }
                f.set(20.0 * 1000f32.powf(rand()), rand(), 48_000.0);
                let y = f.process(2.0 * rand() - 1.0);
                assert!(y.is_finite() && y.abs() < 1000.0, "{mode:?}: {y}");
            }
        }
    }

    #[test]
    fn dc_blocker_removes_offset_and_spares_the_bass() {
        let mut dc = DcBlocker::new(48_000.0);
        // a 0.5 offset under a quiet 1 kHz tone: after a second the offset is gone
        let out: Vec<f32> = (0..96_000)
            .map(|i| {
                dc.process(0.5 + 0.1 * (std::f32::consts::TAU * 1000.0 * i as f32 / 48_000.0).sin())
            })
            .collect();
        let mean = out[48_000..].iter().map(|s| f64::from(*s)).sum::<f64>() / 48_000.0;
        assert!(mean.abs() < 1e-6, "residual DC {mean}");
        // 20 Hz loses 0.02 dB (a one-pole at 5 Hz loses 0.26)
        let gain = |dc: &mut DcBlocker, hz: f64| {
            dc.reset();
            let w = std::f64::consts::TAU * hz / 48_000.0;
            let out: Vec<f64> = (0..480_000)
                .map(|i| f64::from(dc.process((w * i as f64).sin() as f32)))
                .collect();
            let rms = (out[240_000..].iter().map(|s| s * s).sum::<f64>() / 240_000.0).sqrt();
            20.0 * (rms * std::f64::consts::SQRT_2).log10()
        };
        let at20 = gain(&mut dc, 20.0);
        assert!((at20 + 0.017).abs() < 0.005, "20 Hz: {at20:.3} dB");
        assert!((gain(&mut dc, 5.0) + 3.01).abs() < 0.02);
        dc.set_cutoff(20.0, 48_000.0);
        assert!((gain(&mut dc, 20.0) + 3.01).abs() < 0.02);
    }
}
