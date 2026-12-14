use super::{Lfo, MAX_FX_CHANNELS, OutOfRange, flush, for_each_frame, in_ranges};
use crate::Smoother;
use std::f32::consts::PI;

/// Most all-pass stages.
pub const MAX_PHASER_STAGES: usize = 12;

/// A stereo all-pass phaser.
///
/// A chain of first-order all-pass filters (trapezoidal, so the sweep stays
/// clean up to high frequencies) whose break frequency sweeps exponentially
/// between 100 Hz and up to 8 kHz. Stages are spread an octave-fraction apart
/// for smoother notches, feedback is soft-limited so it can't run away, and
/// the right channel's LFO runs a quarter cycle ahead.
#[derive(Debug, Clone)]
pub struct Phaser {
    sr: f32,
    channels: usize,
    states: [[f32; MAX_PHASER_STAGES]; MAX_FX_CHANNELS],
    fb: [f32; MAX_FX_CHANNELS],
    lfo: Lfo,
    stages: usize,
    rate: f32,
    depth: f32,
    feedback: f32,
    mix: f32,
    s_depth: Smoother,
    s_feedback: Smoother,
    s_mix: Smoother,
}

impl Default for Phaser {
    fn default() -> Self {
        Self {
            sr: 48_000.0,
            channels: 0,
            states: [[0.0; MAX_PHASER_STAGES]; MAX_FX_CHANNELS],
            fb: [0.0; MAX_FX_CHANNELS],
            lfo: Lfo::default(),
            stages: 6,
            rate: 0.3,
            depth: 0.7,
            feedback: 0.2,
            mix: 0.5,
            s_depth: Smoother::new(30.0),
            s_feedback: Smoother::new(20.0),
            s_mix: Smoother::new(20.0),
        }
    }
}

impl Phaser {
    /// Rate `0.05..=5` Hz, depth `0..=1`, feedback `-0.8..=0.8`, mix `0..=1`. Smoothed.
    pub fn set(
        &mut self,
        rate: f32,
        depth: f32,
        feedback: f32,
        mix: f32,
    ) -> Result<(), OutOfRange> {
        in_ranges(
            &[rate, depth, feedback, mix],
            &[(0.05, 5.0), (0.0, 1.0), (-0.8, 0.8), (0.0, 1.0)],
        )?;
        self.rate = rate;
        self.depth = depth;
        self.feedback = feedback;
        self.mix = mix;
        Ok(())
    }

    /// All-pass stages: an even number in `2..=12` (default 6). Each pair
    /// adds one notch.
    pub fn set_stages(&mut self, stages: usize) -> Result<(), OutOfRange> {
        if !(2..=MAX_PHASER_STAGES).contains(&stages) || stages % 2 != 0 {
            return Err(OutOfRange);
        }
        self.stages = stages;
        Ok(())
    }

    pub fn prepare(&mut self, sample_rate: f64, channels: usize) {
        let sample_rate = sample_rate as f32;
        self.sr = sample_rate;
        self.channels = channels.min(MAX_FX_CHANNELS);
        for s in [&mut self.s_depth, &mut self.s_feedback, &mut self.s_mix] {
            s.set_sample_rate(sample_rate as f64);
        }
        self.reset();
    }

    pub fn reset(&mut self) {
        self.states = [[0.0; MAX_PHASER_STAGES]; MAX_FX_CHANNELS];
        self.fb = [0.0; MAX_FX_CHANNELS];
        self.lfo = Lfo::default();
        self.s_depth.reset(self.depth);
        self.s_feedback.reset(self.feedback);
        self.s_mix.reset(self.mix);
    }

    /// Processes one frame in place. Channels past the prepared count pass through.
    #[inline]
    pub fn process_frame(&mut self, frame: &mut [f32]) {
        self.s_depth.set_target(self.depth);
        self.s_feedback.set_target(self.feedback);
        self.s_mix.set_target(self.mix);
        let depth = self.s_depth.next_sample();
        let feedback = self.s_feedback.next_sample();
        let mix = self.s_mix.next_sample();
        // sweep 100 Hz .. 100 Hz * 2^(6.3 * depth) (≈ 8 kHz at full depth)
        let top = (self.sr * 0.42).min(20_000.0);
        for (c, x) in frame.iter_mut().enumerate().take(self.channels) {
            let lfo = 0.5 + 0.5 * self.lfo.at(if c % 2 == 1 { 0.25 } else { 0.0 });
            let base = 100.0 * (6.3 * depth * lfo).exp2();
            let mut y = *x + (self.fb[c] * feedback).tanh();
            for (i, s) in self.states[c][..self.stages].iter_mut().enumerate() {
                // stages spread over a third of an octave each
                let hz = (base * (i as f32 * 0.33).exp2()).min(top);
                let g = (PI * hz / self.sr).tan();
                let a = (g - 1.0) / (g + 1.0);
                // transposed direct form II first-order all-pass
                let out = a * y + *s;
                *s = flush(y - a * out);
                y = out;
            }
            self.fb[c] = flush(y);
            *x = *x * (1.0 - mix) + y * mix;
        }
        self.lfo.advance(self.rate, self.sr);
    }

    /// Processes planar channel slices in place.
    pub fn process<C: AsMut<[f32]>>(&mut self, channels: &mut [C]) {
        for_each_frame(channels, |f| self.process_frame(f));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fx::noise;

    #[test]
    fn all_pass_chain_keeps_energy_and_mix_makes_notches() {
        // fully wet with no feedback is an all-pass: energy is preserved
        let input = noise(48_000, 4);
        let mut p = Phaser::default();
        p.set(0.5, 0.8, 0.0, 1.0).unwrap();
        p.prepare(48_000.0, 1);
        let mut x = input.clone();
        p.process(&mut [&mut x[..]]);
        let e_in: f32 = input.iter().map(|v| v * v).sum();
        let e_out: f32 = x.iter().map(|v| v * v).sum();
        assert!((e_out / e_in - 1.0).abs() < 0.05, "{}", e_out / e_in);
        // half mix cancels at the notches: less energy
        p.set(0.5, 0.8, 0.0, 0.5).unwrap();
        p.reset();
        let mut y = input.clone();
        p.process(&mut [&mut y[..]]);
        let e_mix: f32 = y.iter().map(|v| v * v).sum();
        assert!(e_mix < e_in * 0.9);
    }

    #[test]
    fn stable_at_extremes() {
        let mut p = Phaser::default();
        p.set_stages(12).unwrap();
        for fb in [-0.8, 0.8] {
            p.set(5.0, 1.0, fb, 1.0).unwrap();
            p.prepare(192_000.0, 2);
            let (mut l, mut r) = (noise(96_000, 5), noise(96_000, 6));
            p.process(&mut [&mut l[..], &mut r[..]]);
            assert!(l.iter().chain(&r).all(|v| v.is_finite() && v.abs() < 20.0));
        }
        assert!(p.set_stages(5).is_err());
    }
}
