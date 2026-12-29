//! A [`TransientShaper`].

use crate::{Smoother, db_to_gain, gain_to_db};

/// Gives hits more or less punch, and what rings after them more or less length.
///
/// A compressor reacts to how loud a sound is. This reacts to how fast its level
/// changes, so there's no threshold to set: a soft tap on a snare is shaped just
/// as a hard one is.
///
/// More attack brings a drum forward in a mix without making it louder overall,
/// and less pushes it back. More sustain draws out the room and the ring of a
/// drum, and less dries it up.
///
/// How: it follows the level twice, once quickly and once lazily. While a hit
/// lands, the quick one runs ahead, and how far says how much of a hit it is.
/// Likewise a third follower that lets go slowly stays behind as the sound dies
/// away, and that marks the sustain.
///
/// ```
/// use ichos_dsp::TransientShaper;
///
/// let mut shaper = TransientShaper::new(48_000.0);
/// shaper.set_attack_db(6.0); // hits up to 6 dB louder
/// shaper.set_sustain_db(-9.0); // and drier
/// let (mut left, mut right) = (vec![0.5f32; 512], vec![0.5f32; 512]);
/// shaper.process_stereo(&mut left, &mut right);
/// assert!(shaper.change_db() > 0.0); // for a meter
/// ```
///
/// Channels are linked (one gain for all, from the loudest), so the stereo
/// image doesn't shift. It adds no latency. Louder attacks can go over full
/// scale: follow it with a [`Limiter`](crate::Limiter) if that matters.
#[derive(Debug, Clone)]
pub struct TransientShaper {
    attack_db: f32,
    sustain_db: f32,
    s_attack: Smoother,
    s_sustain: Smoother,
    /// The peak of this stretch so far, that of the stretch before, how many
    /// samples of it are left and how many there are.
    peak: f32,
    last_peak: f32,
    left: u32,
    stretch: u32,
    /// Catches every peak at once and lets go in step with the sound.
    quick: Follower,
    /// Comes up late, so `quick` is ahead of it during a hit.
    lazy: Follower,
    /// Lets go late, so it stays above `quick` while a sound dies away.
    lingering: Follower,
    /// The gain now, in dB, evened out over a millisecond.
    change: f32,
    even: f32,
}

/// Follows a level in dB, up and down at speeds of its own.
#[derive(Debug, Clone, Copy)]
struct Follower {
    level: f32,
    rise: f32,
    fall: f32,
}

impl Follower {
    #[inline]
    fn follow(&mut self, db: f32) -> f32 {
        let rate = if db > self.level {
            self.rise
        } else {
            self.fall
        };
        self.level += (db - self.level) * rate;
        self.level
    }
}

/// How much of the way to go each sample to be 63% there in `ms`.
fn rate(ms: f64, sample_rate: f64) -> f32 {
    (1.0 - (-1.0 / (ms * 0.001 * sample_rate)).exp()) as f32
}

/// Below this level, in dBFS, it's noise and no longer counts as a sound dying
/// away.
const FLOOR_DB: f32 = -80.0;
/// How far, in dB, two followers must part for half the effect.
const HALF_WAY_DB: f32 = 4.0;
/// How far, in dB, the lazy follower may fall behind. So a hit out of silence is
/// shaped for as long as one in the middle of a groove.
const FURTHEST_DB: f32 = 20.0;
/// The level is the peak of this stretch and the last, in ms. One always holds a
/// peak of a wave of 40 Hz or more. Without this the gain would rise and fall
/// with every wave of a low note, and distort it.
const STRETCH_MS: f64 = 12.5;

impl TransientShaper {
    /// One that changes nothing until you set it.
    pub fn new(sample_rate: f64) -> Self {
        let sample_rate = sample_rate.max(1_000.0);
        let still = Follower {
            level: FLOOR_DB,
            rise: 1.0,
            fall: 1.0,
        };
        let mut smoother = Smoother::new(20.0);
        smoother.set_sample_rate(sample_rate);
        Self {
            attack_db: 0.0,
            sustain_db: 0.0,
            s_attack: smoother.clone(),
            s_sustain: smoother,
            peak: 0.0,
            last_peak: 0.0,
            left: 0,
            stretch: (STRETCH_MS * 0.001 * sample_rate) as u32,
            quick: Follower {
                fall: rate(8.0, sample_rate),
                ..still
            },
            lazy: Follower {
                rise: rate(12.0, sample_rate),
                ..still
            },
            lingering: Follower {
                fall: rate(300.0, sample_rate),
                ..still
            },
            change: 0.0,
            even: rate(0.5, sample_rate),
        }
    }

    /// How much louder (above 0) or softer (below) the start of each hit gets at
    /// most, `-24..=24` dB.
    pub fn set_attack_db(&mut self, db: f32) {
        if !db.is_nan() {
            self.attack_db = db.clamp(-24.0, 24.0);
        }
    }

    /// How much louder (above 0) or softer (below) what rings after a hit gets
    /// at most, `-24..=24` dB.
    pub fn set_sustain_db(&mut self, db: f32) {
        if !db.is_nan() {
            self.sustain_db = db.clamp(-24.0, 24.0);
        }
    }

    /// The gain now, in dB: above 0 it makes the sound louder. For a meter.
    pub fn change_db(&self) -> f32 {
        self.change
    }

    /// Forgets the sound so far.
    pub fn reset(&mut self) {
        for f in [&mut self.quick, &mut self.lazy, &mut self.lingering] {
            f.level = FLOOR_DB;
        }
        self.peak = 0.0;
        self.last_peak = 0.0;
        self.left = 0;
        self.change = 0.0;
        self.s_attack.reset(self.attack_db);
        self.s_sustain.reset(self.sustain_db);
    }

    /// Follows a frame's peak and returns the gain for it.
    #[inline]
    fn advance(&mut self, peak: f32) -> f32 {
        self.s_attack.set_target(self.attack_db);
        self.s_sustain.set_target(self.sustain_db);
        let (attack, sustain) = (self.s_attack.next_sample(), self.s_sustain.next_sample());
        // a NaN or infinity counts as silence, so it can't stick
        let peak = if peak.is_finite() { peak } else { 0.0 };
        if self.left == 0 {
            self.left = self.stretch;
            self.last_peak = self.peak;
            self.peak = 0.0;
        }
        self.left -= 1;
        self.peak = self.peak.max(peak);
        let level = gain_to_db(self.peak.max(self.last_peak)).max(FLOOR_DB);
        let quick = self.quick.follow(level);
        // the others follow the quick one, not the wave itself, so the gaps
        // between its peaks don't look like the sound dying away
        self.lazy.level = self.lazy.level.max(quick - FURTHEST_DB);
        let hit = quick - self.lazy.follow(quick);
        let ringing = self.lingering.follow(quick) - quick;
        // the further apart, the more effect, but never more than asked for
        let share = |db: f32| {
            let db = db.max(0.0);
            db / (db + HALF_WAY_DB)
        };
        let wanted = attack * share(hit) + sustain * share(ringing);
        self.change += (wanted - self.change) * self.even;
        db_to_gain(self.change)
    }

    /// Shapes one frame in place.
    #[inline]
    pub fn process_frame(&mut self, frame: &mut [f32]) {
        let gain = self.advance(frame.iter().fold(0.0f32, |m, x| m.max(x.abs())));
        frame.iter_mut().for_each(|x| *x *= gain);
    }

    pub fn process_stereo(&mut self, left: &mut [f32], right: &mut [f32]) {
        for (l, r) in left.iter_mut().zip(right) {
            let gain = self.advance(l.abs().max(r.abs()));
            *l *= gain;
            *r *= gain;
        }
    }

    pub fn process_mono(&mut self, samples: &mut [f32]) {
        for x in samples {
            *x *= self.advance(x.abs());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fx::sine;

    /// A drum: a tone that dies away.
    fn drum(loudness: f32) -> Vec<f32> {
        sine(24_000, 180.0, loudness)
            .iter()
            .enumerate()
            .map(|(i, x)| x * (-(i as f32) / 3_840.0).exp())
            .collect()
    }

    fn shaper(attack: f32, sustain: f32) -> TransientShaper {
        let mut t = TransientShaper::new(48_000.0);
        t.set_attack_db(attack);
        t.set_sustain_db(sustain);
        t.reset();
        t
    }

    /// The gain in dB at every sample.
    fn gains(mut t: TransientShaper, x: &[f32]) -> Vec<f32> {
        x.iter()
            .map(|v| {
                t.process_frame(&mut [*v]);
                t.change_db()
            })
            .collect()
    }

    /// The gain this many ms in.
    fn at(gains: &[f32], ms: usize) -> f32 {
        gains[ms * 48]
    }

    #[test]
    fn attack_shapes_the_hit_and_sustain_the_rest() {
        let punch = gains(shaper(12.0, 0.0), &drum(0.8));
        assert!(at(&punch, 3) > 9.0 && at(&punch, 10) > 7.0);
        assert!(at(&punch, 60).abs() < 0.1, "{}", at(&punch, 60));
        let ring = gains(shaper(0.0, 12.0), &drum(0.8));
        assert!(at(&ring, 10).abs() < 0.1);
        assert!(at(&ring, 60) > 3.0 && at(&ring, 200) > 8.0);
        // below 0 it's the other way round
        assert!(at(&gains(shaper(-12.0, 0.0), &drum(0.8)), 3) < -9.0);
        assert!(at(&gains(shaper(0.0, -12.0), &drum(0.8)), 200) < -8.0);
        // and never more than asked for
        assert!(punch.iter().chain(&ring).all(|g| (0.0..=12.0).contains(g)));
    }

    #[test]
    fn soft_hits_are_shaped_like_loud_ones() {
        let loud = gains(shaper(9.0, 6.0), &drum(0.8));
        let soft = gains(shaper(9.0, 6.0), &drum(0.05));
        for ms in [1, 5, 20, 50, 100, 150] {
            assert!((at(&loud, ms) - at(&soft, ms)).abs() < 0.2, "{ms} ms");
        }
    }

    #[test]
    fn steady_sound_is_left_alone() {
        // even low notes, whose waves are long
        for hz in [41.0, 60.0, 1_000.0] {
            let gains = gains(shaper(12.0, 12.0), &sine(48_000, hz, 0.5));
            let most = gains[24_000..].iter().fold(0.0f32, |m, g| m.max(g.abs()));
            assert!(most < 0.05, "{hz} Hz: {most}");
        }
        // set to nothing, it does nothing
        let mut x = drum(0.8);
        shaper(0.0, 0.0).process_mono(&mut x);
        assert_eq!(x, drum(0.8));
    }

    #[test]
    fn sides_stay_linked_and_nonsense_is_harmless() {
        let mut t = shaper(12.0, -12.0);
        t.set_attack_db(f32::NAN); // keeps the old one
        let (mut left, mut right) = (drum(0.8), drum(0.2));
        t.process_stereo(&mut left, &mut right);
        for (l, r) in left.iter().zip(&right) {
            assert!((l - 4.0 * r).abs() < 1e-5);
        }
        t.process_frame(&mut [f32::NAN, 1.0]);
        t.process_frame(&mut [f32::INFINITY, 1.0]);
        let mut x = drum(0.8);
        t.process_mono(&mut x);
        assert!(x.iter().all(|v| v.is_finite()));
    }
}
