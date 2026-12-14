use super::{DelayLine, Lfo, MAX_FX_CHANNELS, OutOfRange, flush, for_each_frame, in_ranges};
use crate::Smoother;

/// Longest modulated delay: centre plus the deepest sweep.
const MAX_DELAY_MS: f32 = 50.0;
/// Most voices per channel.
pub const MAX_CHORUS_VOICES: usize = 4;

/// A multi-voice stereo chorus.
///
/// Each channel has up to four delayed copies swept by sine LFOs spread
/// evenly in phase; the right channel's voices sit a quarter cycle from the
/// left's, which widens mono sources. Reads use cubic interpolation, and the
/// wet signal is scaled by `1/√voices` so loudness stays even as voices are
/// added.
#[derive(Debug, Clone)]
pub struct Chorus {
    sr: f32,
    channels: usize,
    lines: Vec<DelayLine>,
    lfo: Lfo,
    // targets
    rate: f32,
    depth_ms: f32,
    mix: f32,
    centre_ms: f32,
    feedback: f32,
    voices: usize,
    // smoothed
    s_depth: Smoother,
    s_mix: Smoother,
    s_centre: Smoother,
    s_feedback: Smoother,
    last_wet: [f32; MAX_FX_CHANNELS],
}

impl Default for Chorus {
    fn default() -> Self {
        Self {
            sr: 48_000.0,
            channels: 0,
            lines: Vec::new(),
            lfo: Lfo::default(),
            rate: 0.7,
            depth_ms: 3.0,
            mix: 0.15,
            centre_ms: 15.0,
            feedback: 0.0,
            voices: 2,
            s_depth: Smoother::new(30.0),
            s_mix: Smoother::new(20.0),
            s_centre: Smoother::new(60.0),
            s_feedback: Smoother::new(20.0),
            last_wet: [0.0; MAX_FX_CHANNELS],
        }
    }
}

impl Chorus {
    /// Rate `0.01..=10` Hz, depth `0..=12` ms, mix `0..=1`.
    pub fn new(rate_hz: f32, depth_ms: f32, mix: f32) -> Result<Self, OutOfRange> {
        let mut c = Self::default();
        c.set(rate_hz, depth_ms, mix)?;
        Ok(c)
    }

    /// Rate `0.01..=10` Hz, depth (sweep either side of the centre delay)
    /// `0..=12` ms, mix `0..=1`. Smoothed.
    pub fn set(&mut self, rate_hz: f32, depth_ms: f32, mix: f32) -> Result<(), OutOfRange> {
        in_ranges(
            &[rate_hz, depth_ms, mix],
            &[(0.01, 10.0), (0.0, 12.0), (0.0, 1.0)],
        )?;
        self.rate = rate_hz;
        self.depth_ms = depth_ms;
        self.mix = mix;
        Ok(())
    }

    /// Voices per channel, `1..=4` (default 2).
    pub fn set_voices(&mut self, voices: usize) -> Result<(), OutOfRange> {
        if !(1..=MAX_CHORUS_VOICES).contains(&voices) {
            return Err(OutOfRange);
        }
        self.voices = voices;
        Ok(())
    }

    /// Centre delay `5..=30` ms (default 15) and feedback `-0.9..=0.9`
    /// (default 0; higher values move towards flanging).
    pub fn set_character(&mut self, centre_ms: f32, feedback: f32) -> Result<(), OutOfRange> {
        in_ranges(&[centre_ms, feedback], &[(5.0, 30.0), (-0.9, 0.9)])?;
        self.centre_ms = centre_ms;
        self.feedback = feedback;
        Ok(())
    }

    /// Allocates the delay lines. Call off the audio thread.
    pub fn prepare(&mut self, sample_rate: f64, channels: usize) {
        let sample_rate = sample_rate as f32;
        self.sr = sample_rate;
        self.channels = channels.min(MAX_FX_CHANNELS);
        let max = (MAX_DELAY_MS * 0.001 * sample_rate).ceil() as usize + 4;
        self.lines = (0..self.channels).map(|_| DelayLine::new(max)).collect();
        for s in [
            &mut self.s_depth,
            &mut self.s_mix,
            &mut self.s_centre,
            &mut self.s_feedback,
        ] {
            s.set_sample_rate(sample_rate as f64);
        }
        self.reset();
    }

    /// Clears the delay lines and jumps the settings to their targets.
    pub fn reset(&mut self) {
        for l in &mut self.lines {
            l.clear();
        }
        self.lfo = Lfo::default();
        self.last_wet = [0.0; MAX_FX_CHANNELS];
        self.s_depth.reset(self.depth_ms);
        self.s_mix.reset(self.mix);
        self.s_centre.reset(self.centre_ms);
        self.s_feedback.reset(self.feedback);
    }

    /// Processes one frame in place. Channels past the prepared count pass through.
    #[inline]
    pub fn process_frame(&mut self, frame: &mut [f32]) {
        self.s_depth.set_target(self.depth_ms);
        self.s_mix.set_target(self.mix);
        self.s_centre.set_target(self.centre_ms);
        self.s_feedback.set_target(self.feedback);
        let depth = self.s_depth.next_sample() * 0.001 * self.sr;
        let centre = self.s_centre.next_sample() * 0.001 * self.sr;
        let mix = self.s_mix.next_sample();
        let feedback = self.s_feedback.next_sample();
        let voices = self.voices;
        let norm = 1.0 / (voices as f32).sqrt();
        for (c, x) in frame.iter_mut().enumerate().take(self.channels) {
            let line = &mut self.lines[c];
            line.push(flush(*x + self.last_wet[c] * feedback));
            let stereo = if c % 2 == 1 { 0.25 } else { 0.0 };
            let mut wet = 0.0;
            for v in 0..voices {
                let offset = v as f32 / voices as f32 + stereo;
                // voices also sit at slightly different centre delays
                let spread = 1.0 + 0.13 * v as f32;
                wet += line.read(centre * spread + depth * self.lfo.at(offset));
            }
            // feed back the voices' average (loop gain ≤ |feedback| < 1),
            // softly limited
            self.last_wet[c] = flush((wet / voices as f32).tanh());
            wet *= norm;
            *x = *x * (1.0 - mix) + wet * mix;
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
    fn frame_and_block_processing_match_and_widen_mono() {
        let input = noise(9600, 1);
        let mut a = Chorus::new(1.5, 6.0, 0.5).unwrap();
        a.set_voices(3).unwrap();
        let mut b = a.clone();
        a.prepare(48_000.0, 2);
        b.prepare(48_000.0, 2);
        let (mut l, mut r) = (input.clone(), input.clone());
        a.process(&mut [&mut l[..], &mut r[..]]);
        for (i, x) in input.iter().enumerate() {
            let mut f = [*x, *x];
            b.process_frame(&mut f);
            assert_eq!(f, [l[i], r[i]]);
        }
        assert!(l.iter().all(|x| x.is_finite() && x.abs() < 4.0));
        assert_ne!(l, r);
    }

    #[test]
    fn dry_when_mix_is_zero_and_stable_with_feedback() {
        let input = noise(4800, 2);
        let mut c = Chorus::new(0.5, 3.0, 0.0).unwrap();
        c.prepare(44_100.0, 1);
        let mut x = input.clone();
        c.process(&mut [&mut x[..]]);
        assert_eq!(x, input);
        c.set(5.0, 12.0, 1.0).unwrap();
        c.set_character(5.0, 0.9).unwrap();
        let mut y = noise(96_000, 3);
        c.process(&mut [&mut y[..]]);
        assert!(y.iter().all(|v| v.is_finite() && v.abs() < 20.0));
        assert!(c.set_voices(5).is_err());
    }
}
