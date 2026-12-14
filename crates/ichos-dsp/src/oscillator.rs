use std::f32::consts::TAU;

/// Oscillator shapes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
#[non_exhaustive]
pub enum Waveform {
    #[default]
    Sine,
    /// Corners smoothed with [`edge_correction`] (polyBLAMP).
    Triangle,
    /// Edge smoothed with [`edge_correction`] (polyBLEP).
    Saw,
    /// Edges smoothed with [`edge_correction`] (polyBLEP).
    Square,
}

/// A phase-accumulating oscillator with low-aliasing triangle, saw and
/// square waves.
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
    pub fn set_frequency(&mut self, hz: f32, sample_rate: f64) {
        let sample_rate = sample_rate as f32;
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
            // corners at 0 (turning up: the slope goes from −4 to +4 per
            // cycle) and ½ (turning down)
            Waveform::Triangle => {
                1.0 - 4.0 * (t - 0.5).abs()
                    + edge_correction(t, dt, 0.0, 8.0 * dt)
                    + edge_correction((t + 0.5).fract(), dt, 0.0, -8.0 * dt)
            }
            Waveform::Saw => 2.0 * t - 1.0 + edge_correction(t, dt, -2.0, 0.0),
            Waveform::Square => {
                let naive = if t < 0.5 { 1.0 } else { -1.0 };
                naive
                    + edge_correction(t, dt, 2.0, 0.0)
                    + edge_correction((t + 0.5).fract(), dt, -2.0, 0.0)
            }
        };
        self.phase += dt;
        if self.phase >= 1.0 {
            self.phase -= 1.0;
        }
        out
    }
}

/// Band-limiting correction for an edge in a waveform, to add to the naive
/// waveform: it replaces a jump of `step` in its value and a change of
/// `slope` in its slope (per sample: the slope just after the edge minus the
/// slope just before, in value per sample) with versions smoothed over the
/// sample either side (polyBLEP for the jump, polyBLAMP for the corner).
///
/// `t` is the phase in `0.0..1.0` measured from the edge, and `dt` the
/// phase increment per sample. Away from the edge it returns 0, so add one
/// call per edge: for an edge at phase `p`, pass `(phase - p).rem_euclid(1.0)`.
///
/// ```
/// use ichos_dsp::edge_correction;
/// // a band-limited saw: it falls by 2 as the phase wraps
/// let (phase, dt) = (0.001_f32, 0.01);
/// let saw = 2.0 * phase - 1.0 + edge_correction(phase, dt, -2.0, 0.0);
/// assert!(saw > -1.0 + 0.5);
/// ```
#[inline]
pub fn edge_correction(t: f32, dt: f32, step: f32, slope: f32) -> f32 {
    if dt <= 0.0 {
        return 0.0;
    }
    let dt = dt.min(0.5);
    // distance into the smoothing window, 1 at the edge, and which side
    let (x, side) = if t < dt {
        (1.0 - t / dt, -1.0)
    } else if t > 1.0 - dt {
        (1.0 + (t - 1.0) / dt, 1.0)
    } else {
        return 0.0;
    };
    let x2 = x * x;
    side * 0.5 * step * x2 + slope * x2 * x * (1.0 / 6.0)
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

    /// Worst alias (dB below the fundamental) of a bin-centred triangle at
    /// bin `k` of 4096, with or without its corners smoothed.
    fn triangle_aliases(k: usize, smooth: bool) -> f32 {
        use crate::fft::{Complex32, Fft};
        let n = 4096;
        let mut osc = Oscillator::new(Waveform::Triangle);
        osc.set_frequency(48_000.0 * k as f32 / n as f32, 48_000.0);
        let mut d: Vec<Complex32> = (0..n)
            .map(|_| {
                let (t, dt) = (osc.phase, osc.increment);
                let s = osc.next_sample();
                let naive = s
                    - edge_correction(t, dt, 0.0, 8.0 * dt)
                    - edge_correction((t + 0.5).fract(), dt, 0.0, -8.0 * dt);
                Complex32::new(if smooth { s } else { naive }, 0.0)
            })
            .collect();
        Fft::new(n).unwrap().forward(&mut d).unwrap();
        (0..n / 2)
            .filter(|b| b % k != 0)
            .map(|b| 20.0 * (d[b].norm() / d[k].norm()).log10())
            .fold(f32::MIN, f32::max)
    }

    #[test]
    fn triangle_corners_are_smoothed() {
        // 1, 2 and 5 kHz at 48 kHz
        for k in [86, 171, 427] {
            let (naive, smooth) = (triangle_aliases(k, false), triangle_aliases(k, true));
            assert!(
                smooth < naive - 8.0,
                "bin {k}: aliases {naive:.1} → {smooth:.1} dB"
            );
        }
        assert!(triangle_aliases(86, true) < -64.0);
    }

    #[test]
    fn saw_and_square_edges_match_poly_blep() {
        // the classic two-sample polyBLEP these waves used before
        fn poly_blep(t: f32, dt: f32) -> f32 {
            if t < dt {
                let x = t / dt;
                x + x - x * x - 1.0
            } else if t > 1.0 - dt {
                let x = (t - 1.0) / dt;
                x * x + x + x + 1.0
            } else {
                0.0
            }
        }
        for (wave, expect) in [
            (
                Waveform::Saw,
                (|t: f32, dt| 2.0 * t - 1.0 - poly_blep(t, dt)) as fn(f32, f32) -> f32,
            ),
            (Waveform::Square, |t, dt| {
                (if t < 0.5 { 1.0 } else { -1.0 }) + poly_blep(t, dt)
                    - poly_blep((t + 0.5).fract(), dt)
            }),
        ] {
            let mut osc = Oscillator::new(wave);
            osc.set_frequency(3_333.0, 48_000.0);
            for _ in 0..1000 {
                let (t, dt) = (osc.phase, osc.increment);
                assert!((osc.next_sample() - expect(t, dt)).abs() < 1e-5, "{wave:?}");
            }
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
