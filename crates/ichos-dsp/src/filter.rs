use std::f32::consts::PI;

/// Which output of the state-variable filter to use.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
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
    pub fn set(&mut self, cutoff_hz: f32, q: f32, sample_rate: f32) {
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
}
