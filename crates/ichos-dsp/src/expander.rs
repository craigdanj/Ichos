//! An [`Expander`].

use crate::dynamics::{LevelFollower, Lookahead};
use crate::{db_to_gain, gain_to_db};

/// Makes quiet parts quieter: the opposite of a compressor.
///
/// It turns down what is below a threshold, and more so the quieter it is. So
/// the noise between words, the bleed in a drum microphone or the room around a
/// guitar sinks away, without the on and off of a [`Gate`](crate::Gate). It can
/// also give back some of the life that heavy compression took out.
///
/// Channels are linked (one gain for all, from the loudest), so the stereo
/// image doesn't shift.
///
/// ```
/// use ichos_dsp::Expander;
///
/// let mut expander = Expander::new(48_000.0, 1, 0.0);
/// expander.set_threshold_db(-40.0);
/// expander.set_ratio(3.0);
/// // 10 dB under the threshold comes out 30 under it
/// assert_eq!(expander.curve(-50.0), -70.0);
/// assert_eq!(expander.curve(-20.0), -20.0);
///
/// let mut speech = vec![0.2f32; 512];
/// expander.process_mono(&mut speech);
/// let turned_down = expander.gain_reduction_db(); // for a meter
/// # assert!(turned_down <= 0.0);
/// ```
#[derive(Debug, Clone)]
pub struct Expander {
    sample_rate: f64,
    delay: Lookahead,
    level: LevelFollower,
    threshold: f32,
    ratio: f32,
    knee: f32,
    range: f32,
    /// How much of the way to go each sample, up and down.
    attack: f32,
    release: f32,
    hold: u32,
    hold_left: u32,
    /// The gain now, in dB (0 or below).
    reduction: f32,
}

fn coefficient(ms: f32, sample_rate: f64) -> f32 {
    (1.0 - (-1.0 / (f64::from(ms.max(0.001)) * 0.001 * sample_rate)).exp()) as f32
}

/// The quietest level it tells apart from silence, in dBFS.
const SILENCE_DB: f32 = -120.0;

impl Expander {
    /// An expander for `channels` channels: threshold -40 dB, ratio 2, knee
    /// 6 dB, range 40 dB, attack 1 ms, hold 20 ms, release 100 ms.
    ///
    /// With `lookahead_ms` of look-ahead (0 for none) it is open before a sound
    /// begins, so not even the very start is softened. Allocates; call off the
    /// audio thread.
    pub fn new(sample_rate: f64, channels: usize, lookahead_ms: f32) -> Self {
        let lookahead = (f64::from(lookahead_ms.max(0.0)) * 0.001 * sample_rate).round() as usize;
        let mut expander = Self {
            sample_rate,
            delay: Lookahead::new(channels, lookahead),
            // holds from peak to peak for notes down to about 50 Hz
            level: LevelFollower::new(20.0, sample_rate),
            threshold: -40.0,
            ratio: 2.0,
            knee: 6.0,
            range: 40.0,
            attack: 1.0,
            release: 1.0,
            hold: 0,
            hold_left: 0,
            reduction: 0.0,
        };
        expander.set_attack_ms(1.0);
        expander.set_hold_ms(20.0);
        expander.set_release_ms(100.0);
        expander
    }

    /// The level below which it turns the sound down, in dBFS.
    pub fn set_threshold_db(&mut self, db: f32) {
        self.threshold = db;
    }

    /// How firmly it does: a sound 10 dB below the threshold comes out this many
    /// times 10 dB below it. 1 does nothing, 1.5 to 3 sounds natural, and 10 is
    /// close to a gate.
    pub fn set_ratio(&mut self, ratio: f32) {
        self.ratio = ratio.max(1.0);
    }

    /// How gradually it sets in, in dB around the threshold (0 is at once).
    pub fn set_knee_db(&mut self, db: f32) {
        self.knee = db.max(0.0);
    }

    /// The most it turns the sound down, in dB (0 or more).
    pub fn set_range_db(&mut self, db: f32) {
        self.range = db.max(0.0);
    }

    /// Time to come 63% of the way back up when the sound returns.
    pub fn set_attack_ms(&mut self, ms: f32) {
        self.attack = coefficient(ms, self.sample_rate);
    }

    /// How long it waits before turning down, so it doesn't flutter in the
    /// middle of a phrase.
    pub fn set_hold_ms(&mut self, ms: f32) {
        self.hold = (f64::from(ms.max(0.0)) * 0.001 * self.sample_rate) as u32;
    }

    /// Time to go 63% of the way down once the sound has fallen.
    pub fn set_release_ms(&mut self, ms: f32) {
        self.release = coefficient(ms, self.sample_rate);
    }

    /// The look-ahead delay in samples: report it to the host.
    pub fn latency(&self) -> usize {
        self.delay.delay()
    }

    /// How much it turns the sound down now, in dB (0 or below).
    pub fn gain_reduction_db(&self) -> f32 {
        self.reduction
    }

    /// The level a steady sound comes out at for the level it goes in at, both
    /// in dB. For drawing the curve.
    pub fn curve(&self, input_db: f32) -> f32 {
        input_db + self.wanted(input_db)
    }

    /// The gain for a steady level, both in dB.
    #[inline]
    fn wanted(&self, level: f32) -> f32 {
        let under = self.threshold - level;
        let half = 0.5 * self.knee;
        let under = if under <= -half {
            0.0
        } else if under < half {
            // a parabola that meets both straight parts without a corner
            (under + half).powi(2) / (2.0 * self.knee)
        } else {
            under
        };
        (-under * (self.ratio - 1.0)).max(-self.range)
    }

    /// Forgets the sound so far and opens up.
    pub fn reset(&mut self) {
        self.delay.clear();
        self.level.reset();
        self.hold_left = 0;
        self.reduction = 0.0;
    }

    /// Processes one frame in place, by its own level.
    #[inline]
    pub fn process_frame(&mut self, frame: &mut [f32]) {
        let peak = peak(frame);
        self.apply(frame, peak);
    }

    /// Processes one frame in place, by the level of `key` (a sidechain frame).
    #[inline]
    pub fn process_frame_keyed(&mut self, frame: &mut [f32], key: &[f32]) {
        self.apply(frame, peak(key));
    }

    pub fn process_stereo(&mut self, left: &mut [f32], right: &mut [f32]) {
        for (l, r) in left.iter_mut().zip(right) {
            let mut frame = [*l, *r];
            self.process_frame(&mut frame);
            [*l, *r] = frame;
        }
    }

    pub fn process_mono(&mut self, samples: &mut [f32]) {
        for x in samples {
            self.process_frame(std::slice::from_mut(x));
        }
    }

    #[inline]
    fn apply(&mut self, frame: &mut [f32], peak: f32) {
        let level = gain_to_db(self.level.follow(peak)).max(SILENCE_DB);
        let wanted = self.wanted(level);
        if wanted >= self.reduction {
            self.hold_left = self.hold;
            self.reduction += (wanted - self.reduction) * self.attack;
        } else if self.hold_left > 0 {
            self.hold_left -= 1;
        } else {
            self.reduction += (wanted - self.reduction) * self.release;
        }
        // arrive, rather than creep closer for ever in numbers so small that
        // they slow the processor down
        if (wanted - self.reduction).abs() < 1e-4 {
            self.reduction = wanted;
        }
        self.delay.exchange(frame);
        let gain = db_to_gain(self.reduction);
        frame.iter_mut().for_each(|x| *x *= gain);
    }
}

/// The loudest sample of a frame. A stray NaN or infinity counts as silence, so
/// it can't stick.
#[inline]
fn peak(frame: &[f32]) -> f32 {
    let peak = frame.iter().fold(0.0f32, |m, x| m.max(x.abs()));
    if peak.is_finite() { peak } else { 0.0 }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fx::{amplitude_at, sine};

    fn loudness(expander: &mut Expander, hz: f32, db: f32) -> f32 {
        let mut x = sine(48_000, hz, db_to_gain(db));
        expander.process_mono(&mut x);
        gain_to_db(amplitude_at(&x[38_400..], hz))
    }

    #[test]
    fn quiet_gets_quieter_by_the_ratio() {
        let mut e = Expander::new(48_000.0, 1, 0.0);
        e.set_ratio(3.0);
        for (input, want) in [
            (-20.0, -20.0),
            (-36.0, -36.0),
            (-45.0, -55.0),
            (-50.0, -70.0),
        ] {
            assert!((e.curve(input) - want).abs() < 1e-3, "{input}");
            e.reset();
            let got = loudness(&mut e, 1_000.0, input);
            assert!((got - want).abs() < 0.5, "{input}: {got} not {want}");
        }
        // no further than the range
        e.set_range_db(12.0);
        assert_eq!(e.curve(-80.0), -92.0);
        // and 1:1 leaves everything alone, even silence
        e.set_ratio(1.0);
        assert_eq!(e.curve(f32::NEG_INFINITY.max(-200.0)), -200.0);
    }

    #[test]
    fn the_curve_has_no_corners() {
        let e = Expander::new(48_000.0, 1, 0.0);
        let mut last = e.curve(-60.0) - e.curve(-60.1);
        for i in -599..-100 {
            let db = i as f32 * 0.1;
            let step = e.curve(db + 0.1) - e.curve(db);
            assert!((step - last).abs() < 0.01, "{db}");
            last = step;
        }
    }

    #[test]
    fn it_holds_then_fades_and_opens_fast() {
        let mut e = Expander::new(48_000.0, 1, 0.0);
        e.set_hold_ms(50.0);
        let mut loud = sine(9_600, 500.0, 0.5);
        e.process_mono(&mut loud);
        assert_eq!(e.gain_reduction_db(), 0.0);
        // the follower takes a while to come down, then it holds 50 ms
        let quiet = db_to_gain(-60.0);
        let mut hush = sine(48_000, 500.0, quiet);
        let mut began = None;
        for (i, x) in hush.iter_mut().enumerate() {
            e.process_frame(std::slice::from_mut(x));
            if e.gain_reduction_db() < -0.01 && began.is_none() {
                began = Some(i);
            }
        }
        assert!(began.is_some_and(|i| i > 2_400), "{began:?}");
        assert!((e.gain_reduction_db() + 20.0).abs() < 0.5);
        // back within a few milliseconds
        e.process_mono(&mut sine(240, 500.0, 0.5));
        assert!(e.gain_reduction_db() > -0.5, "{}", e.gain_reduction_db());
    }

    #[test]
    fn low_notes_do_not_flutter() {
        let mut e = Expander::new(48_000.0, 1, 0.0);
        // just above the threshold, so any dip would show
        let mut x = sine(48_000, 50.0, db_to_gain(-36.0));
        for (i, x) in x.iter_mut().enumerate() {
            e.process_frame(std::slice::from_mut(x));
            assert!(i < 4_800 || e.gain_reduction_db() > -0.5, "{i}");
        }
    }

    #[test]
    fn look_ahead_saves_the_start_and_sides_stay_linked() {
        let start = |lookahead| {
            let mut e = Expander::new(48_000.0, 2, lookahead);
            let quiet = [0.0f32; 48_000];
            e.process_stereo(&mut quiet.clone(), &mut quiet.clone());
            let (mut l, mut r) = ([0.5f32; 960], [0.001f32; 960]);
            e.process_stereo(&mut l, &mut r);
            let first = e.latency();
            assert!((l[first] / r[first] - 500.0).abs() < 0.1);
            l[first]
        };
        assert!(start(0.0) < 0.1);
        assert!(start(6.0) > 0.45);
    }

    #[test]
    fn a_key_drives_it_and_nan_does_not_stick() {
        let mut e = Expander::new(48_000.0, 1, 0.0);
        for _ in 0..48_000 {
            e.process_frame_keyed(&mut [0.5], &[0.0]);
        }
        assert!(e.gain_reduction_db() < -39.0);
        e.process_frame_keyed(&mut [0.5], &[f32::NAN]);
        e.process_frame_keyed(&mut [0.5], &[f32::INFINITY]);
        for _ in 0..4_800 {
            e.process_frame_keyed(&mut [0.5], &[0.5]);
        }
        assert!(e.gain_reduction_db() > -0.01);
    }
}
