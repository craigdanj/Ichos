//! A noise [`Gate`] with hysteresis and hold.

use crate::db_to_gain;

/// A noise gate: silences the signal while it's below a threshold.
///
/// Two things keep it from chattering as a note dies away: it closes a few
/// dB below the level it opens at (hysteresis), and it waits a moment before
/// closing (hold). The gain fades both ways, so neither edge clicks.
///
/// Channels are linked (one gain for all, from the loudest), so the stereo
/// image doesn't shift.
///
/// ```
/// use ichos_dsp::Gate;
///
/// let mut gate = Gate::new(48_000.0);
/// gate.set_threshold_db(-50.0);
/// gate.set_release_ms(30.0);
/// let mut hiss = [0.0005f32; 512]; // -66 dBFS
/// gate.process_mono(&mut hiss);
/// assert!(!gate.is_open());
/// assert_eq!(hiss[511], 0.0);
/// ```
#[derive(Debug, Clone)]
pub struct Gate {
    sample_rate: f64,
    threshold_db: f32,
    hysteresis_db: f32,
    /// The levels it opens and closes at, linear.
    open_level: f32,
    close_level: f32,
    /// The gain when closed, linear.
    floor: f32,
    /// Per-sample coefficients: how much of the way to go each sample.
    attack: f32,
    release: f32,
    detector_fall: f32,
    hold: u32,
    // state
    detector: f32,
    hold_left: u32,
    open: bool,
    gain: f32,
}

/// The per-sample step of a one-pole that covers 63% of the way in `ms`.
fn coefficient(ms: f32, sample_rate: f64) -> f32 {
    if ms <= 0.0 {
        return 1.0;
    }
    (1.0 - (-1.0 / (f64::from(ms) * 0.001 * sample_rate)).exp()) as f32
}

impl Gate {
    /// A closed gate: threshold -60 dB, hysteresis 6 dB, attack 0.5 ms, hold
    /// 20 ms, release 15 ms, and silence when closed.
    pub fn new(sample_rate: f64) -> Self {
        let mut gate = Self {
            sample_rate,
            threshold_db: -60.0,
            hysteresis_db: 6.0,
            open_level: 0.0,
            close_level: 0.0,
            floor: 0.0,
            attack: 1.0,
            release: 1.0,
            detector_fall: 1.0,
            hold: 0,
            detector: 0.0,
            hold_left: 0,
            open: false,
            gain: 0.0,
        };
        gate.update_levels();
        gate.set_attack_ms(0.5);
        gate.set_hold_ms(20.0);
        gate.set_release_ms(15.0);
        gate.set_detector_release_ms(5.0);
        gate
    }

    fn update_levels(&mut self) {
        self.open_level = db_to_gain(self.threshold_db);
        self.close_level = db_to_gain(self.threshold_db - self.hysteresis_db);
    }

    /// The peak level the gate opens at, in dBFS.
    pub fn set_threshold_db(&mut self, db: f32) {
        if db != self.threshold_db {
            self.threshold_db = db;
            self.update_levels();
        }
    }

    /// How far below the threshold the level must fall for the gate to close.
    pub fn set_hysteresis_db(&mut self, db: f32) {
        self.hysteresis_db = db.max(0.0);
        self.update_levels();
    }

    /// Time to open 63% of the way.
    pub fn set_attack_ms(&mut self, ms: f32) {
        self.attack = coefficient(ms, self.sample_rate);
    }

    /// How long it stays open after the level falls below where it closes.
    pub fn set_hold_ms(&mut self, ms: f32) {
        self.hold = (f64::from(ms.max(0.0)) * 0.001 * self.sample_rate) as u32;
    }

    /// Time to close 63% of the way. It has fallen 60 dB after about 6.9
    /// times this.
    pub fn set_release_ms(&mut self, ms: f32) {
        self.release = coefficient(ms, self.sample_rate);
    }

    /// How slowly the level detector falls between the peaks of the wave.
    /// Longer stops low notes from dipping under the threshold every cycle.
    pub fn set_detector_release_ms(&mut self, ms: f32) {
        self.detector_fall = coefficient(ms, self.sample_rate);
    }

    /// How much a closed gate turns the signal down, in dB (0 or below).
    /// Negative infinity, the default, is silence; -12 only softens it.
    pub fn set_range_db(&mut self, db: f32) {
        self.floor = db_to_gain(db.min(0.0));
    }

    pub fn is_open(&self) -> bool {
        self.open
    }

    /// The gain now, from the closed gain (0 by default) to 1. For a light
    /// or meter.
    pub fn gain(&self) -> f32 {
        self.gain
    }

    /// Closes the gate at once.
    pub fn reset(&mut self) {
        self.detector = 0.0;
        self.hold_left = 0;
        self.open = false;
        self.gain = self.floor;
    }

    /// Gates one sample.
    #[inline]
    pub fn process(&mut self, x: f32) -> f32 {
        x * self.advance(x.abs())
    }

    /// Gates one frame in place, by its own level.
    #[inline]
    pub fn process_frame(&mut self, frame: &mut [f32]) {
        let gain = self.advance(peak(frame));
        frame.iter_mut().for_each(|x| *x *= gain);
    }

    /// Gates one frame in place, by the level of `key` (a sidechain frame).
    #[inline]
    pub fn process_frame_keyed(&mut self, frame: &mut [f32], key: &[f32]) {
        let gain = self.advance(peak(key));
        frame.iter_mut().for_each(|x| *x *= gain);
    }

    pub fn process_mono(&mut self, samples: &mut [f32]) {
        for x in samples {
            *x = self.process(*x);
        }
    }

    pub fn process_stereo(&mut self, left: &mut [f32], right: &mut [f32]) {
        for (l, r) in left.iter_mut().zip(right) {
            let gain = self.advance(l.abs().max(r.abs()));
            *l *= gain;
            *r *= gain;
        }
    }

    /// Follows `level` for one sample and returns the gain.
    #[inline]
    fn advance(&mut self, level: f32) -> f32 {
        // a stray NaN or infinity mustn't stick in the detector
        let level = if level.is_finite() { level } else { 0.0 };
        if level > self.detector {
            self.detector = level;
        } else {
            self.detector += (level - self.detector) * self.detector_fall;
        }
        if self.detector >= self.open_level {
            self.open = true;
            self.hold_left = self.hold;
        } else if self.detector < self.close_level {
            if self.hold_left > 0 {
                self.hold_left -= 1;
            } else {
                self.open = false;
            }
        }
        let (target, rate) = if self.open {
            (1.0, self.attack)
        } else {
            (self.floor, self.release)
        };
        self.gain += (target - self.gain) * rate;
        self.gain
    }
}

#[inline]
fn peak(frame: &[f32]) -> f32 {
    frame.iter().fold(0.0f32, |m, x| m.max(x.abs()))
}

#[cfg(test)]
mod tests {
    use super::*;

    const SR: f64 = 48_000.0;

    /// Feeds a steady level and returns how many samples until it opens or
    /// closes, up to a second.
    fn until(gate: &mut Gate, level: f32, open: bool) -> Option<usize> {
        (0..48_000).find(|_| {
            gate.process(level);
            gate.is_open() == open
        })
    }

    fn gate() -> Gate {
        let mut g = Gate::new(SR);
        g.set_threshold_db(-40.0);
        g
    }

    #[test]
    fn hysteresis_leaves_a_band_where_nothing_changes() {
        let mut g = gate();
        let between = db_to_gain(-43.0); // under the threshold, over the close level
        assert_eq!(until(&mut g, between, true), None, "opened too low");
        assert_eq!(until(&mut g, db_to_gain(-39.0), true), Some(0));
        assert_eq!(until(&mut g, between, false), None, "closed too high");
        assert!(until(&mut g, db_to_gain(-47.0), false).is_some());
    }

    #[test]
    fn hold_keeps_it_open_for_the_time_asked() {
        let closes_after = |hold| {
            let mut g = gate();
            g.set_detector_release_ms(0.0);
            g.set_hold_ms(hold);
            g.process(1.0);
            until(&mut g, 0.0, false).unwrap()
        };
        assert_eq!(closes_after(0.0), 0);
        assert_eq!(closes_after(10.0), 480);
        assert_eq!(closes_after(50.0), 2_400);
    }

    #[test]
    fn a_dying_note_closes_it_once() {
        let mut g = gate();
        let (mut was, mut changes) = (false, 0);
        for i in 0..96_000 {
            let t = i as f32 / SR as f32;
            g.process(0.5 * (-4.0 * t).exp() * (std::f32::consts::TAU * 82.4 * t).sin());
            changes += usize::from(g.is_open() != was);
            was = g.is_open();
        }
        assert_eq!(changes, 2, "opens once and closes once");
    }

    #[test]
    fn attack_and_release_take_the_time_asked() {
        for sr in [44_100.0, 96_000.0] {
            let mut g = Gate::new(sr);
            g.set_attack_ms(2.0);
            g.set_hold_ms(0.0);
            g.set_detector_release_ms(0.0);
            g.set_release_ms(10.0);
            for _ in 0..(0.002 * sr) as usize {
                g.process(1.0);
            }
            assert!((g.gain() - 0.632).abs() < 0.01, "attack {}", g.gain());
            (0..sr as usize).for_each(|_| _ = g.process(1.0));
            for _ in 0..(0.01 * sr) as usize {
                g.process(0.0);
            }
            assert!((g.gain() - 0.368).abs() < 0.01, "release {}", g.gain());
        }
    }

    #[test]
    fn range_sets_how_far_it_closes() {
        let mut g = gate();
        g.set_range_db(-12.0);
        g.reset();
        let quiet = db_to_gain(-60.0);
        let out = g.process(quiet);
        assert!((out / quiet - db_to_gain(-12.0)).abs() < 1e-6);
    }

    #[test]
    fn stereo_is_linked_and_a_key_can_open_it() {
        let mut g = gate();
        let (mut l, mut r) = (vec![0.5f32; 4_800], vec![0.001f32; 4_800]);
        g.process_stereo(&mut l, &mut r);
        assert!((l[4_799] / 0.5 - r[4_799] / 0.001).abs() < 1e-4);
        assert!(r[4_799] > 0.000_99, "the loud side opens both");

        let mut g = gate();
        let mut frame = [0.5f32, 0.5];
        (0..100).for_each(|_| g.process_frame_keyed(&mut frame, &[0.0]));
        assert_eq!(frame, [0.0, 0.0], "a silent key keeps it shut");
        g.process_frame_keyed(&mut frame, &[1.0]);
        assert!(g.is_open());
    }

    #[test]
    fn bad_samples_dont_stick() {
        let mut g = gate();
        g.process(f32::NAN);
        g.process(f32::INFINITY);
        assert_eq!(g.process(0.0), 0.0);
        assert!(!g.is_open());
    }
}
