use super::{Lfo, MAX_FX_CHANNELS, OutOfRange, flush, for_each_frame, in_ranges};
use crate::Smoother;
use std::f32::consts::TAU;

/// Where a harmonic tremolo parts lows from highs.
const SPLIT_HZ: f32 = 700.0;
/// How quickly the gain may follow a jump (a square wave's edges).
const EDGE_MS: f32 = 1.5;

/// How a [`Tremolo`] moves between loud and quiet.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
#[non_exhaustive]
pub enum TremoloShape {
    #[default]
    Sine,
    Triangle,
    /// On and off, with the edges rounded enough not to click.
    Square,
}

impl TremoloShape {
    /// `1` where it's loudest (at the start of a turn) to `-1`.
    #[inline]
    fn at(self, turn: f32) -> f32 {
        match self {
            Self::Sine => (turn * TAU).cos(),
            Self::Triangle => 4.0 * (turn - 0.5).abs() - 1.0,
            Self::Square => {
                if turn < 0.5 {
                    1.0
                } else {
                    -1.0
                }
            }
        }
    }
}

/// A tremolo: the sound gets louder and quieter in a steady rhythm.
///
/// [Spread](Self::set_spread) the two sides apart and it becomes an auto-pan.
/// A [harmonic](Self::set_harmonic) tremolo, as in some early 1960s amps, dips
/// the lows while the highs swell and the other way round, which sounds closer
/// to a slow phaser.
///
/// ```
/// use ichos_dsp::{Tremolo, TremoloShape};
///
/// let mut tremolo = Tremolo::new(5.0, 0.6)?; // 5 Hz, down to 40%
/// tremolo.set_shape(TremoloShape::Triangle);
/// tremolo.prepare(48_000.0, 2);
/// let (mut left, mut right) = (vec![0.1f32; 512], vec![0.1f32; 512]);
/// tremolo.process(&mut [&mut left, &mut right]);
/// # Ok::<(), ichos_dsp::fx::OutOfRange>(())
/// ```
#[derive(Debug, Clone)]
pub struct Tremolo {
    sr: f32,
    channels: usize,
    lfo: Lfo,
    rate: f32,
    depth: f32,
    spread: f32,
    shape: TremoloShape,
    harmonic: bool,
    edge: f32,
    split: f32,
    s_depth: Smoother,
    s_spread: Smoother,
    s_harmonic: Smoother,
    /// Each channel's gains now, for the highs and the lows.
    gains: [[f32; 2]; MAX_FX_CHANNELS],
    lows: [f32; MAX_FX_CHANNELS],
}

impl Default for Tremolo {
    fn default() -> Self {
        Self {
            sr: 48_000.0,
            channels: 0,
            lfo: Lfo::default(),
            rate: 5.0,
            depth: 0.5,
            spread: 0.0,
            shape: TremoloShape::Sine,
            harmonic: false,
            edge: 1.0,
            split: 0.0,
            s_depth: Smoother::new(20.0),
            s_spread: Smoother::new(20.0),
            s_harmonic: Smoother::new(20.0),
            gains: [[1.0; 2]; MAX_FX_CHANNELS],
            lows: [0.0; MAX_FX_CHANNELS],
        }
    }
}

impl Tremolo {
    /// Rate `0.01..=40` Hz, depth `0..=1` (1 dips to silence).
    pub fn new(rate_hz: f32, depth: f32) -> Result<Self, OutOfRange> {
        let mut t = Self::default();
        t.set(rate_hz, depth)?;
        Ok(t)
    }

    /// Rate `0.01..=40` Hz, depth `0..=1`. Smoothed.
    pub fn set(&mut self, rate_hz: f32, depth: f32) -> Result<(), OutOfRange> {
        in_ranges(&[rate_hz, depth], &[(0.01, 40.0), (0.0, 1.0)])?;
        self.rate = rate_hz;
        self.depth = depth;
        Ok(())
    }

    pub fn set_shape(&mut self, shape: TremoloShape) {
        self.shape = shape;
    }

    /// How far the right channel is from the left: `0` (together, the default)
    /// to `1` (opposite, an auto-pan).
    pub fn set_spread(&mut self, spread: f32) -> Result<(), OutOfRange> {
        in_ranges(&[spread], &[(0.0, 1.0)])?;
        self.spread = spread * 0.5;
        Ok(())
    }

    /// Dips lows and highs in turn (they part at 700 Hz) instead of together.
    pub fn set_harmonic(&mut self, on: bool) {
        self.harmonic = on;
    }

    /// Puts the tremolo `turns` turns from the start, where it's loudest, to
    /// lock it to the song. Call it every block, along with a matching rate:
    ///
    /// ```ignore
    /// tremolo.set(note.hz(clock.tempo()) as f32, depth)?;
    /// tremolo.set_position(clock.beats() / note.beats());
    /// ```
    pub fn set_position(&mut self, turns: f64) {
        if turns.is_finite() {
            self.lfo.phase = turns.rem_euclid(1.0);
        }
    }

    /// Call off the audio thread.
    pub fn prepare(&mut self, sample_rate: f64, channels: usize) {
        self.sr = sample_rate as f32;
        self.channels = channels.min(MAX_FX_CHANNELS);
        self.edge = 1.0 - (-1.0 / (EDGE_MS * 0.001 * self.sr)).exp();
        self.split = 1.0 - (-TAU * SPLIT_HZ / self.sr).exp();
        for s in [&mut self.s_depth, &mut self.s_spread, &mut self.s_harmonic] {
            s.set_sample_rate(sample_rate);
        }
        self.reset();
    }

    /// Starts from the loudest point and jumps the settings to their targets.
    pub fn reset(&mut self) {
        self.lfo = Lfo::default();
        self.s_depth.reset(self.depth);
        self.s_spread.reset(self.spread);
        self.s_harmonic.reset(f32::from(self.harmonic));
        self.lows = [0.0; MAX_FX_CHANNELS];
        for c in 0..MAX_FX_CHANNELS {
            self.gains[c] = self.targets(c);
        }
    }

    /// The gains a channel is heading for: its highs' and its lows'.
    #[inline]
    fn targets(&self, channel: usize) -> [f32; 2] {
        let spread = if channel % 2 == 1 {
            self.s_spread.current()
        } else {
            0.0
        };
        let wave = self.shape.at((self.lfo.phase as f32 + spread).fract());
        let depth = self.s_depth.current();
        // the highs turn over to face the lows
        let highs = wave * (1.0 - 2.0 * self.s_harmonic.current());
        [highs, wave].map(|w| 1.0 - depth * (0.5 - 0.5 * w))
    }

    /// Processes one frame in place. Channels past the prepared count pass through.
    #[inline]
    pub fn process_frame(&mut self, frame: &mut [f32]) {
        self.s_depth.set_target(self.depth);
        self.s_spread.set_target(self.spread);
        self.s_harmonic.set_target(f32::from(self.harmonic));
        self.s_depth.next_sample();
        self.s_spread.next_sample();
        self.s_harmonic.next_sample();
        for (c, x) in frame.iter_mut().enumerate().take(self.channels) {
            let targets = self.targets(c);
            for (gain, target) in self.gains[c].iter_mut().zip(targets) {
                *gain += (target - *gain) * self.edge;
            }
            let [high, low] = self.gains[c];
            let lows = &mut self.lows[c];
            *lows = flush(*lows + (*x - *lows) * self.split);
            // the same as `x * high` when both gains are equal
            *x = *x * high + *lows * (low - high);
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

    /// What the tremolo does to a steady level, on each side.
    fn gains(t: &mut Tremolo, frames: usize) -> [Vec<f32>; 2] {
        t.prepare(48_000.0, 2);
        let mut sides = [vec![1.0f32; frames], vec![1.0f32; frames]];
        t.process(&mut sides);
        sides
    }

    #[test]
    fn it_dips_as_deep_and_as_often_as_asked() {
        for shape in [
            TremoloShape::Sine,
            TremoloShape::Triangle,
            TremoloShape::Square,
        ] {
            let mut t = Tremolo::new(4.0, 0.75).unwrap();
            t.set_shape(shape);
            let [left, right] = gains(&mut t, 48_000);
            assert_eq!(left, right);
            let quietest = left.iter().copied().fold(1.0, f32::min);
            assert!((quietest - 0.25).abs() < 0.01, "{shape:?}: {quietest}");
            // 4 turns of 12 000 samples, loud at each start
            for turn in 0..4 {
                let at = |part: f32| left[turn * 12_000 + (part * 12_000.0) as usize];
                assert!(at(0.02) > 0.97, "{shape:?}: {}", at(0.02));
                assert!(at(0.52) < 0.3, "{shape:?}: {}", at(0.52));
            }
            // no clicks: the steepest edge takes over a millisecond
            let step = left.windows(2).map(|w| (w[1] - w[0]).abs());
            assert!(step.fold(0.0, f32::max) < 0.012, "{shape:?}");
        }
    }

    #[test]
    fn spread_apart_it_pans() {
        let mut t = Tremolo::new(2.0, 1.0).unwrap();
        t.set_spread(1.0).unwrap();
        let [left, right] = gains(&mut t, 48_000);
        for (l, r) in left.iter().zip(&right) {
            assert!((l + r - 1.0).abs() < 1e-3, "{l} {r}");
        }
        assert!(left[12_000] < 0.01 && right[12_000] > 0.99);
    }

    #[test]
    fn harmonic_moves_lows_against_highs() {
        let mut t = Tremolo::new(1.0, 1.0).unwrap();
        t.set_harmonic(true);
        t.prepare(48_000.0, 1);
        let mut x: Vec<f32> = sine(48_000, 100.0, 0.5);
        x.iter_mut()
            .zip(sine(48_000, 6_000.0, 0.5))
            .for_each(|(x, high)| *x += high);
        t.process(&mut [&mut x[..]]);
        let near = |at: usize, hz| amplitude_at(&x[at - 960..at + 960], hz) / 0.5;
        // mostly lows at the start of a turn, mostly highs half way (a gentle
        // split, so a little of each goes with the other)
        assert!(near(47_000, 100.0) > 0.95 && near(47_000, 6_000.0) < 0.15);
        assert!(near(24_000, 100.0) < 0.2 && near(24_000, 6_000.0) > 0.93);
        // with no depth it leaves the sound alone
        let mut off = Tremolo::new(5.0, 0.0).unwrap();
        off.set_harmonic(true);
        off.prepare(48_000.0, 1);
        let input = noise(4_800, 5);
        let mut y = input.clone();
        off.process(&mut [&mut y[..]]);
        assert_eq!(y, input);
    }

    #[test]
    fn it_can_be_put_in_time_without_a_click() {
        let mut t = Tremolo::new(2.0, 1.0).unwrap();
        t.prepare(48_000.0, 1);
        let mut out = Vec::new();
        // the song jumps back a quarter turn in the middle
        for block in 0..200 {
            let turns = block as f64 * 0.01 - if block >= 105 { 0.75 } else { 0.0 };
            t.set_position(turns);
            let mut x = [1.0f32; 240];
            t.process(&mut [&mut x[..]]);
            out.extend(x);
        }
        let step = out.windows(2).map(|w| (w[1] - w[0]).abs());
        assert!(step.fold(0.0, f32::max) < 0.015);
        // 1.99 - 0.75 turns: a quarter of the way
        let expected = 0.5 + 0.5 * (0.25 * TAU).cos();
        assert!((out.last().unwrap() - expected).abs() < 0.03);
        t.set_position(f64::NAN);
        assert!(t.lfo.phase.is_finite());
        assert!(t.set(5.0, 1.1).is_err() && t.set_spread(-0.1).is_err());
    }
}
