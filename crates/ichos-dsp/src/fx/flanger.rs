use super::{DelayLine, Lfo, MAX_FX_CHANNELS, OutOfRange, flush, for_each_frame, in_ranges};
use crate::Smoother;

/// Longest delay setting and deepest sweep, in ms each.
const MAX_MS: f32 = 10.0;
/// How far a through-zero sweep reaches either side of the dry sound.
const REACH_MS: f32 = MAX_MS / 2.0;
/// The shortest delay in samples that can feed back into itself.
const SHORTEST: f32 = 2.0;

/// A stereo flanger: a copy of the sound a few milliseconds late, its delay
/// sweeping up and down, so notches glide through the spectrum.
///
/// The sweep moves in even steps of pitch rather than of time, so it doesn't
/// rush through the top. Feedback sharpens the notches into a whistle and is
/// softly limited, so it can't run away.
///
/// [Through zero](Self::set_through_zero), the copy overtakes the dry sound
/// and falls behind again, as two tape machines do: with the copy
/// [inverted](Self::set_inverted) everything cancels as they pass.
///
/// ```
/// use ichos_dsp::Flanger;
///
/// let mut flanger = Flanger::new(0.2, 4.0, 0.5)?; // 0.2 Hz, 4 ms deep, half wet
/// flanger.set_character(0.5, 0.7)?; // from 0.5 ms, with feedback
/// flanger.prepare(48_000.0, 2);
/// let (mut left, mut right) = (vec![0.1f32; 512], vec![0.1f32; 512]);
/// flanger.process(&mut [&mut left, &mut right]);
/// # Ok::<(), ichos_dsp::fx::OutOfRange>(())
/// ```
#[derive(Debug, Clone)]
pub struct Flanger {
    sr: f32,
    channels: usize,
    lines: Vec<DelayLine>,
    /// The dry sound, which waits for the copy when sweeping through zero.
    dry: Vec<DelayLine>,
    /// Where zero is, in samples.
    zero: usize,
    lfo: Lfo,
    rate: f32,
    depth_ms: f32,
    mix: f32,
    delay_ms: f32,
    feedback: f32,
    spread: f32,
    through_zero: bool,
    inverted: bool,
    s_depth: Smoother,
    s_mix: Smoother,
    s_delay: Smoother,
    s_feedback: Smoother,
    s_sign: Smoother,
}

impl Default for Flanger {
    fn default() -> Self {
        Self {
            sr: 48_000.0,
            channels: 0,
            lines: Vec::new(),
            dry: Vec::new(),
            zero: 0,
            lfo: Lfo::default(),
            rate: 0.25,
            depth_ms: 4.0,
            mix: 0.5,
            delay_ms: 0.5,
            feedback: 0.4,
            spread: 0.25,
            through_zero: false,
            inverted: false,
            s_depth: Smoother::new(60.0),
            s_mix: Smoother::new(20.0),
            s_delay: Smoother::new(60.0),
            s_feedback: Smoother::new(20.0),
            s_sign: Smoother::new(20.0),
        }
    }
}

/// Leaves sound up to full scale alone and holds what's above it under 2.
#[inline]
fn contain(x: f32) -> f32 {
    let over = x.abs() - 1.0;
    if over > 0.0 {
        (1.0 + over.tanh()).copysign(x)
    } else {
        x
    }
}

impl Flanger {
    /// Rate `0.01..=10` Hz, depth `0..=10` ms, mix `0..=1` (0.5 cuts the
    /// deepest notches).
    pub fn new(rate_hz: f32, depth_ms: f32, mix: f32) -> Result<Self, OutOfRange> {
        let mut f = Self::default();
        f.set(rate_hz, depth_ms, mix)?;
        Ok(f)
    }

    /// Rate `0.01..=10` Hz, depth (how far the delay travels) `0..=10` ms, mix
    /// `0..=1`. Smoothed. For a sweep in time with the song, use
    /// `ichos::tempo::NoteValue::hz` for the rate.
    pub fn set(&mut self, rate_hz: f32, depth_ms: f32, mix: f32) -> Result<(), OutOfRange> {
        in_ranges(
            &[rate_hz, depth_ms, mix],
            &[(0.01, 10.0), (0.0, MAX_MS), (0.0, 1.0)],
        )?;
        self.rate = rate_hz;
        self.depth_ms = depth_ms;
        self.mix = mix;
        Ok(())
    }

    /// The delay the sweep starts from, `0.1..=10` ms (default 0.5; it has no
    /// effect through zero), and feedback `-0.95..=0.95` (default 0.4;
    /// below zero sounds hollow).
    pub fn set_character(&mut self, delay_ms: f32, feedback: f32) -> Result<(), OutOfRange> {
        in_ranges(&[delay_ms, feedback], &[(0.1, MAX_MS), (-0.95, 0.95)])?;
        self.delay_ms = delay_ms;
        self.feedback = feedback;
        Ok(())
    }

    /// How far the right channel's sweep is from the left's: `0` (together) to
    /// `1` (opposite). The default is halfway.
    pub fn set_spread(&mut self, spread: f32) -> Result<(), OutOfRange> {
        in_ranges(&[spread], &[(0.0, 1.0)])?;
        self.spread = spread * 0.5;
        Ok(())
    }

    /// Turns the delayed copy upside down: notches become peaks.
    pub fn set_inverted(&mut self, inverted: bool) {
        self.inverted = inverted;
    }

    /// Sweeps the copy from before the dry sound to after it, for which the
    /// dry sound has to wait 5 ms. This changes [`latency`](Self::latency), so
    /// set it before `prepare`, or when you can report a new latency.
    pub fn set_through_zero(&mut self, on: bool) {
        self.through_zero = on;
    }

    /// The delay in samples to report to the host: 0, unless sweeping through
    /// zero.
    pub fn latency(&self) -> usize {
        if self.through_zero { self.zero } else { 0 }
    }

    /// Allocates the delay lines. Call off the audio thread.
    pub fn prepare(&mut self, sample_rate: f64, channels: usize) {
        self.sr = sample_rate as f32;
        self.channels = channels.min(MAX_FX_CHANNELS);
        let samples = |ms: f32| (f64::from(ms) * 0.001 * sample_rate).round() as usize;
        let longest = samples(2.0 * MAX_MS) + 4;
        self.zero = samples(REACH_MS) + SHORTEST as usize;
        self.lines = vec![DelayLine::new(longest); self.channels];
        self.dry = vec![DelayLine::new(self.zero); self.channels];
        for s in [
            &mut self.s_depth,
            &mut self.s_mix,
            &mut self.s_delay,
            &mut self.s_feedback,
            &mut self.s_sign,
        ] {
            s.set_sample_rate(sample_rate);
        }
        self.reset();
    }

    /// Clears the delay lines and jumps the settings to their targets.
    pub fn reset(&mut self) {
        self.lines.iter_mut().for_each(DelayLine::clear);
        self.dry.iter_mut().for_each(DelayLine::clear);
        self.lfo = Lfo::default();
        self.s_depth.reset(self.depth_ms);
        self.s_mix.reset(self.mix);
        self.s_delay.reset(self.delay_ms);
        self.s_feedback.reset(self.feedback);
        self.s_sign.reset(self.sign());
    }

    fn sign(&self) -> f32 {
        if self.inverted { -1.0 } else { 1.0 }
    }

    /// Processes one frame in place. Channels past the prepared count pass through.
    #[inline]
    pub fn process_frame(&mut self, frame: &mut [f32]) {
        self.s_depth.set_target(self.depth_ms);
        self.s_mix.set_target(self.mix);
        self.s_delay.set_target(self.delay_ms);
        self.s_feedback.set_target(self.feedback);
        self.s_sign.set_target(self.sign());
        let per_ms = 0.001 * self.sr;
        let depth = self.s_depth.next_sample() * per_ms;
        let near = self.s_delay.next_sample() * per_ms;
        let mix = self.s_mix.next_sample();
        let feedback = self.s_feedback.next_sample();
        let wet_gain = mix * self.s_sign.next_sample();
        for (c, x) in frame.iter_mut().enumerate().take(self.channels) {
            let sweep = self.lfo.at(if c % 2 == 1 { self.spread } else { 0.0 });
            let delay = if self.through_zero {
                self.zero as f32 + 0.5 * depth * sweep
            } else {
                near * ((near + depth) / near).powf(0.5 + 0.5 * sweep)
            }
            .max(SHORTEST);
            // read before writing, so the copy that is heard and the one that
            // goes round again are equally late
            let line = &mut self.lines[c];
            let wet = line.read(delay - 1.0);
            line.push(flush(*x + contain(wet) * feedback));
            let dry = if self.through_zero {
                self.dry[c].push(*x);
                self.dry[c].tap(self.zero)
            } else {
                *x
            };
            *x = dry * (1.0 - mix) + wet * wet_gain;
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
    use crate::fx::{amplitude_at, noise, sine};

    /// A flanger that stands still at `delay_ms`.
    fn still(delay_ms: f32, feedback: f32) -> Flanger {
        let mut f = Flanger::new(0.01, 0.0, 0.5).unwrap();
        f.set_character(delay_ms, feedback).unwrap();
        f.prepare(48_000.0, 1);
        f
    }

    fn gain_at(flanger: &Flanger, hz: f32) -> f32 {
        let mut f = flanger.clone();
        let mut x = sine(48_000, hz, 0.1);
        f.process(&mut [&mut x[..]]);
        amplitude_at(&x[24_000..], hz) / 0.1
    }

    #[test]
    fn notches_and_peaks_are_where_the_delay_puts_them() {
        // 1 ms: notches at 500, 1500, 2500 Hz, peaks at 1000, 2000
        let plain = still(1.0, 0.0);
        for hz in [500.0, 1500.0, 2500.0] {
            assert!(gain_at(&plain, hz) < 0.003, "{hz}: {}", gain_at(&plain, hz));
        }
        for hz in [1000.0, 2000.0, 3000.0] {
            assert!((gain_at(&plain, hz) - 1.0).abs() < 0.01, "{hz}");
        }
        // feedback raises the same peaks: (1 + 1 / (1 - 0.8)) / 2 = 3
        let sharp = still(1.0, 0.8);
        assert!((gain_at(&sharp, 1000.0) - 3.0).abs() < 0.05);
        // inverted, the peaks are the notches
        let mut upside_down = still(1.0, 0.0);
        upside_down.set_inverted(true);
        upside_down.reset();
        assert!(gain_at(&upside_down, 1000.0) < 0.003);
        assert!((gain_at(&upside_down, 500.0) - 1.0).abs() < 0.01);
    }

    #[test]
    fn through_zero_cancels_as_the_two_pass() {
        let mut f = Flanger::new(0.2, 8.0, 0.5).unwrap();
        f.set_character(0.5, 0.0).unwrap();
        f.set_inverted(true);
        assert_eq!(f.latency(), 0);
        f.set_through_zero(true);
        f.prepare(48_000.0, 1);
        assert_eq!(f.latency(), 242);
        let mut x = noise(480_000, 7);
        f.process(&mut [&mut x[..]]);
        let rms = |from: usize| {
            let s = &x[from..from + 16];
            (s.iter().map(|v| v * v).sum::<f32>() / 16.0).sqrt()
        };
        // the sweep is at zero every half turn, and far from it in between
        for crossing in [120_000, 240_000, 360_000] {
            let (at, away) = (rms(crossing - 8), rms(crossing + 60_000));
            assert!(at < 0.1 * away, "{crossing}: {at} against {away}");
        }
        // without the copy it's the dry sound, late by what it reports
        let mut dry = Flanger::new(1.0, 8.0, 0.0).unwrap();
        dry.set_through_zero(true);
        dry.prepare(48_000.0, 1);
        let input = noise(2_000, 3);
        let mut y = input.clone();
        dry.process(&mut [&mut y[..]]);
        assert_eq!(y[dry.latency()..], input[..2_000 - dry.latency()]);
    }

    #[test]
    fn frames_match_blocks_and_mono_widens() {
        let input = noise(9_600, 1);
        let mut a = Flanger::new(1.5, 6.0, 0.5).unwrap();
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
        assert_ne!(l, r);
        // together, both sides stay the same
        a.set_spread(0.0).unwrap();
        a.reset();
        let (mut l, mut r) = (input.clone(), input);
        a.process(&mut [&mut l[..], &mut r[..]]);
        assert_eq!(l, r);
    }

    #[test]
    fn the_most_feedback_stays_bounded_at_any_rate() {
        for (sr, feedback) in [(8_000.0, 0.95), (48_000.0, -0.95), (192_000.0, 0.95)] {
            let mut f = Flanger::new(5.0, 10.0, 1.0).unwrap();
            f.set_character(0.1, feedback).unwrap();
            f.prepare(sr, 1);
            let mut x = noise(96_000, 3);
            x[500] = f32::NAN;
            f.process(&mut [&mut x[..]]);
            assert!(x[600..].iter().all(|v| v.abs() < 4.0));
            // and dies away
            let mut tail = vec![0.0; sr as usize * 4];
            f.process(&mut [&mut tail[..]]);
            assert!(tail[tail.len() - 100..].iter().all(|v| v.abs() < 1e-3));
        }
        assert!(Flanger::new(0.0, 1.0, 0.5).is_err());
        assert!(Flanger::default().set_character(0.0, 0.0).is_err());
        assert!(Flanger::default().set_spread(f32::NAN).is_err());
    }
}
