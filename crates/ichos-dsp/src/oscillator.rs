use std::f32::consts::TAU;

/// Oscillator shapes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Waveform {
    #[default]
    Sine,
    Triangle,
    /// Band-limited with PolyBLEP.
    Saw,
    /// Band-limited with PolyBLEP.
    Square,
}

/// A phase-accumulating oscillator with low-aliasing saw and square waves.
#[derive(Debug, Clone, Default)]
pub struct Oscillator {
    pub waveform: Waveform,
    phase: f32,
    increment: f32,
}

impl Oscillator {
    pub fn new(waveform: Waveform) -> Self {
        Self {
            waveform,
            ..Self::default()
        }
    }

    /// Sets the pitch. Frequencies at or above Nyquist are clamped just below it.
    #[inline]
    pub fn set_frequency(&mut self, hz: f32, sample_rate: f32) {
        self.increment = (hz / sample_rate).clamp(0.0, 0.499);
    }

    /// Restarts the cycle at `phase` (`0.0..1.0`).
    pub fn reset(&mut self, phase: f32) {
        self.phase = phase.rem_euclid(1.0);
    }

    /// Produces one sample in `-1.0..=1.0` and advances.
    #[inline]
    pub fn next_sample(&mut self) -> f32 {
        let (t, dt) = (self.phase, self.increment);
        let out = match self.waveform {
            Waveform::Sine => (t * TAU).sin(),
            Waveform::Triangle => 1.0 - 4.0 * (t - 0.5).abs(),
            Waveform::Saw => 2.0 * t - 1.0 - poly_blep(t, dt),
            Waveform::Square => {
                let naive = if t < 0.5 { 1.0 } else { -1.0 };
                naive + poly_blep(t, dt) - poly_blep((t + 0.5).fract(), dt)
            }
        };
        self.phase += dt;
        if self.phase >= 1.0 {
            self.phase -= 1.0;
        }
        out
    }
}

/// Polynomial correction that smooths the jump at a waveform discontinuity.
#[inline]
fn poly_blep(t: f32, dt: f32) -> f32 {
    if dt <= 0.0 {
        0.0
    } else if t < dt {
        let x = t / dt;
        x + x - x * x - 1.0
    } else if t > 1.0 - dt {
        let x = (t - 1.0) / dt;
        x * x + x + x + 1.0
    } else {
        0.0
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn all_waves_stay_in_range_and_have_no_dc() {
        for wave in [
            Waveform::Sine,
            Waveform::Triangle,
            Waveform::Saw,
            Waveform::Square,
        ] {
            let mut osc = Oscillator::new(wave);
            osc.set_frequency(441.0, 44_100.0); // exactly 100 samples per cycle
            let samples: Vec<f32> = (0..10_000).map(|_| osc.next_sample()).collect();
            assert!(
                samples.iter().all(|s| s.abs() <= 1.0001),
                "{wave:?} out of range"
            );
            let mean = samples.iter().sum::<f32>() / samples.len() as f32;
            assert!(mean.abs() < 0.02, "{wave:?} has DC offset {mean}");
        }
    }

    #[test]
    fn sine_hits_expected_points() {
        let mut osc = Oscillator::new(Waveform::Sine);
        osc.set_frequency(1.0, 4.0);
        let s: Vec<f32> = (0..4).map(|_| osc.next_sample()).collect();
        assert!((s[0]).abs() < 1e-6 && (s[1] - 1.0).abs() < 1e-6 && (s[3] + 1.0).abs() < 1e-6);
    }
}
