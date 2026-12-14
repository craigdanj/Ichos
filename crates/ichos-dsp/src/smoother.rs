/// Ramps linearly towards a target so parameter changes don't click.
///
/// ```
/// let mut gain = ichos_dsp::Smoother::new(20.0);
/// gain.set_sample_rate(48_000.0);
/// gain.reset(0.0);
/// gain.set_target(1.0);
/// let first = gain.next_sample();
/// assert!(first > 0.0 && first < 0.01);
/// ```
#[derive(Debug, Clone)]
pub struct Smoother {
    ramp_ms: f32,
    ramp_samples: u32,
    current: f32,
    target: f32,
    step: f32,
    remaining: u32,
}

impl Smoother {
    /// A smoother that takes `ramp_ms` milliseconds to reach a new target.
    pub fn new(ramp_ms: f32) -> Self {
        Self {
            ramp_ms: ramp_ms.max(0.0),
            ramp_samples: 0,
            current: 0.0,
            target: 0.0,
            step: 0.0,
            remaining: 0,
        }
    }

    /// Sets the sample rate. Call it from your plugin's `prepare`.
    pub fn set_sample_rate(&mut self, sample_rate: f64) {
        self.ramp_samples = (self.ramp_ms as f64 * 0.001 * sample_rate).round() as u32;
    }

    /// Jumps straight to `value` with no ramp.
    pub fn reset(&mut self, value: f32) {
        self.current = value;
        self.target = value;
        self.remaining = 0;
    }

    /// Starts a ramp to `target`. Calling it again with the same target is free,
    /// so it's fine to call once per block or per sample.
    #[inline]
    pub fn set_target(&mut self, target: f32) {
        if target == self.target {
            return;
        }
        self.target = target;
        if self.ramp_samples == 0 {
            self.reset(target);
        } else {
            self.remaining = self.ramp_samples;
            self.step = (target - self.current) / self.ramp_samples as f32;
        }
    }

    /// Advances one sample and returns the new value.
    #[inline]
    pub fn next_sample(&mut self) -> f32 {
        if self.remaining > 0 {
            self.remaining -= 1;
            self.current = if self.remaining == 0 {
                self.target
            } else {
                self.current + self.step
            };
        }
        self.current
    }

    /// The value without advancing.
    pub fn current(&self) -> f32 {
        self.current
    }

    pub fn is_smoothing(&self) -> bool {
        self.remaining > 0
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reaches_target_exactly() {
        let mut s = Smoother::new(1.0);
        s.set_sample_rate(10_000.0); // 10 samples
        s.reset(0.0);
        s.set_target(1.0);
        let values: Vec<f32> = (0..12).map(|_| s.next_sample()).collect();
        assert!((values[4] - 0.5).abs() < 1e-6);
        assert_eq!(values[9], 1.0);
        assert_eq!(values[11], 1.0);
        assert!(!s.is_smoothing());
    }

    #[test]
    fn unprepared_smoother_jumps() {
        let mut s = Smoother::new(10.0);
        s.set_target(3.0);
        assert_eq!(s.next_sample(), 3.0);
    }
}
