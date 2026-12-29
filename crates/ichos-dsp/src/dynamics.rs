//! Dynamics: a look-ahead brickwall [`Limiter`] and a soft-knee
//! [`Compressor`] with optional look-ahead and an external key.
//!
//! Both link their channels (one gain for all, from the loudest), so the
//! stereo image doesn't shift. Both process a frame (one sample per channel)
//! at a time, with stereo and mono helpers, and never allocate after `new`.
//!
//! ```
//! use ichos_dsp::dynamics::Limiter;
//!
//! let mut limiter = Limiter::new(48_000.0, 2, 5.0); // 5 ms look-ahead
//! limiter.set_ceiling_db(-1.0);
//! let (mut left, mut right) = (vec![1.5f32; 512], vec![-1.5f32; 512]);
//! limiter.process_stereo(&mut left, &mut right);
//! assert!(left.iter().chain(&right).all(|s| s.abs() <= 0.8913)); // -1 dBFS
//! // report limiter.latency() samples to the host
//! ```

use crate::loudness::TruePeak;

/// One delay line per channel, for look-ahead.
#[derive(Debug, Clone)]
pub(crate) struct Lookahead {
    lines: Vec<Vec<f32>>,
    pos: usize,
}

impl Lookahead {
    pub(crate) fn new(channels: usize, delay: usize) -> Self {
        Self {
            lines: vec![vec![0.0; delay + 1]; channels.max(1)],
            pos: 0,
        }
    }

    pub(crate) fn delay(&self) -> usize {
        self.lines[0].len() - 1
    }

    /// Writes `frame` in and replaces it with the frame `delay` samples old.
    #[inline]
    pub(crate) fn exchange(&mut self, frame: &mut [f32]) {
        let len = self.lines[0].len();
        let read = (self.pos + 1) % len;
        for (line, x) in self.lines.iter_mut().zip(frame.iter_mut()) {
            line[self.pos] = *x;
            *x = line[read];
        }
        self.pos = read;
    }

    pub(crate) fn clear(&mut self) {
        self.lines.iter_mut().for_each(|l| l.fill(0.0));
    }
}

/// The smallest of the last `capacity` values, in O(1) per sample (a
/// monotonic queue on a fixed ring).
#[derive(Debug, Clone)]
struct MinHold {
    values: Vec<f32>,
    times: Vec<u64>,
    head: usize,
    len: usize,
    now: u64,
}

impl MinHold {
    fn new(capacity: usize) -> Self {
        Self {
            values: vec![0.0; capacity],
            times: vec![0; capacity],
            head: 0,
            len: 0,
            now: 0,
        }
    }

    #[inline]
    fn push(&mut self, value: f32) -> f32 {
        let cap = self.values.len();
        // drop the front once it has left the window (this leaves room to push)
        while self.len > 0 && self.now - self.times[self.head] >= cap as u64 {
            self.head = (self.head + 1) % cap;
            self.len -= 1;
        }
        // drop larger values from the back: they can never be the minimum again
        while self.len > 0 && self.values[(self.head + self.len - 1) % cap] >= value {
            self.len -= 1;
        }
        let back = (self.head + self.len) % cap;
        self.values[back] = value;
        self.times[back] = self.now;
        self.len += 1;
        self.now += 1;
        self.values[self.head]
    }

    fn clear(&mut self) {
        self.len = 0;
        self.now = 0;
    }
}

/// A moving average over a fixed window.
#[derive(Debug, Clone)]
struct BoxAverage {
    values: Vec<f32>,
    pos: usize,
    sum: f64,
}

impl BoxAverage {
    fn new(len: usize, fill: f32) -> Self {
        Self {
            values: vec![fill; len],
            pos: 0,
            sum: f64::from(fill) * len as f64,
        }
    }

    #[inline]
    fn push(&mut self, value: f32) -> f32 {
        self.sum += f64::from(value) - f64::from(self.values[self.pos]);
        self.values[self.pos] = value;
        self.pos = (self.pos + 1) % self.values.len();
        if self.pos == 0 {
            // re-add from scratch once a lap so rounding can't build up
            self.sum = self.values.iter().map(|&v| f64::from(v)).sum();
        }
        (self.sum / self.values.len() as f64) as f32
    }

    fn reset(&mut self, fill: f32) {
        self.values.fill(fill);
        self.sum = f64::from(fill) * self.values.len() as f64;
    }
}

fn coefficient(ms: f32, sample_rate: f64) -> f32 {
    let samples = f64::from(ms.max(0.0)) * 0.001 * sample_rate;
    if samples < 1.0 {
        0.0
    } else {
        (-1.0 / samples).exp() as f32
    }
}

/// How loud a wave is, bridging the gaps between its peaks: it jumps up to each
/// new peak and falls slowly from there.
#[derive(Debug, Clone)]
pub(crate) struct LevelFollower {
    level: f32,
    fall: f32,
}

impl LevelFollower {
    /// One that falls 63% of the way in `ms`.
    pub(crate) fn new(ms: f32, sample_rate: f64) -> Self {
        let mut follower = Self {
            level: 0.0,
            fall: 0.0,
        };
        follower.set_fall_ms(ms, sample_rate);
        follower
    }

    pub(crate) fn set_fall_ms(&mut self, ms: f32, sample_rate: f64) {
        self.fall = coefficient(ms, sample_rate);
    }

    /// The level now that a sample of `size` (0 or more) has come.
    #[inline]
    pub(crate) fn follow(&mut self, size: f32) -> f32 {
        self.level = size.max(self.level * self.fall);
        self.level
    }

    pub(crate) fn reset(&mut self) {
        self.level = 0.0;
    }
}

fn db_to_gain(db: f32) -> f32 {
    10f32.powf(db / 20.0)
}

/// A brickwall limiter that sees peaks coming: no sample leaves louder than
/// the ceiling, and the gain glides down over the look-ahead time instead of
/// jumping, so there's no clipping distortion.
///
/// How: the gain each sample needs is held at its minimum over the look-ahead
/// window, released exponentially, then averaged over the same window, while
/// the audio is delayed by it. Every value in the average is at most what the
/// coming peak needs, so the average is too.
#[derive(Debug, Clone)]
pub struct Limiter {
    sample_rate: f64,
    delay: Lookahead,
    hold: MinHold,
    smooth: BoxAverage,
    ceiling: f32,
    release: f32,
    released: f32,
    gain: f32,
    safety: u64,
    /// By channel, if peaks between samples count too.
    true_peaks: Vec<TruePeak>,
    /// The peak before the latest sample, which the one after it belongs to
    /// as well.
    before: f32,
}

impl Limiter {
    /// A limiter for `channels` channels looking `lookahead_ms` ahead (1–5 ms
    /// is usual; more is smoother on bass). Allocates; call off the audio thread.
    pub fn new(sample_rate: f64, channels: usize, lookahead_ms: f32) -> Self {
        Self::build(sample_rate, channels, lookahead_ms, false)
    }

    /// A limiter that also keeps the wave *between* samples under the ceiling,
    /// as mastering for streaming asks for (a ceiling of -1 dB is usual).
    /// Without it, sound at the ceiling can rise above it by a few dB when it's
    /// played or turned into an MP3. Give it a look-ahead of 1 ms or more.
    pub fn true_peak(sample_rate: f64, channels: usize, lookahead_ms: f32) -> Self {
        Self::build(sample_rate, channels, lookahead_ms, true)
    }

    fn build(sample_rate: f64, channels: usize, lookahead_ms: f32, between: bool) -> Self {
        let lookahead = (f64::from(lookahead_ms.max(0.0)) * 0.001 * sample_rate).round() as usize;
        let window = lookahead + 1;
        // finding those peaks takes a few samples more
        let extra = if between { TruePeak::LATENCY } else { 0 };
        let mut limiter = Self {
            sample_rate,
            delay: Lookahead::new(channels, lookahead + extra),
            hold: MinHold::new(window),
            smooth: BoxAverage::new(window, 1.0),
            ceiling: 1.0,
            release: 0.0,
            released: 1.0,
            gain: 1.0,
            safety: 0,
            true_peaks: vec![TruePeak::new(); if between { channels.max(1) } else { 0 }],
            before: 0.0,
        };
        limiter.set_release_ms(100.0);
        limiter
    }

    /// The loudest a sample may leave, in dBFS.
    pub fn set_ceiling_db(&mut self, db: f32) {
        self.ceiling = db_to_gain(db.min(24.0));
    }

    /// How long the gain takes to recover (to 63%) after a peak has passed.
    pub fn set_release_ms(&mut self, ms: f32) {
        self.release = coefficient(ms, self.sample_rate);
    }

    /// The delay the look-ahead adds, in samples: report it to the host.
    pub fn latency(&self) -> usize {
        self.delay.delay()
    }

    /// The gain being applied now, in dB (0 or below).
    pub fn gain_reduction_db(&self) -> f32 {
        20.0 * self.gain.log10()
    }

    pub fn reset(&mut self) {
        self.delay.clear();
        self.hold.clear();
        self.smooth.reset(1.0);
        self.released = 1.0;
        self.gain = 1.0;
        self.true_peaks.iter_mut().for_each(TruePeak::reset);
        self.before = 0.0;
    }

    /// Limits one frame (a sample per channel) in place.
    #[inline]
    pub fn process_frame(&mut self, frame: &mut [f32]) {
        let peak = if self.true_peaks.is_empty() {
            frame.iter().fold(0.0f32, |m, x| m.max(x.abs()))
        } else {
            // the peak is somewhere between two samples: both turn down
            let each = frame.iter().zip(&mut self.true_peaks);
            let after = each.fold(0.0f32, |m, (x, peak)| m.max(peak.process(*x)));
            after.max(std::mem::replace(&mut self.before, after))
        };
        let needed = if peak > self.ceiling {
            self.ceiling / peak
        } else {
            1.0
        };
        let held = self.hold.push(needed);
        // down at once (the average provides the attack), up at the release rate
        self.released = if held < self.released {
            held
        } else {
            held + (self.released - held) * self.release
        };
        self.gain = self.smooth.push(self.released).min(1.0);
        self.delay.exchange(frame);
        for x in frame.iter_mut() {
            let y = *x * self.gain;
            // the gain already guarantees this; rounding in the average aside
            if y.abs() > self.ceiling {
                self.safety += 1;
                *x = y.clamp(-self.ceiling, self.ceiling);
            } else {
                *x = y;
            }
        }
    }

    pub fn process_stereo(&mut self, left: &mut [f32], right: &mut [f32]) {
        for (l, r) in left.iter_mut().zip(right.iter_mut()) {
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
}

/// How a [`Compressor`] measures level.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
#[non_exhaustive]
pub enum Detector {
    /// Sample peaks: tight control of transients.
    #[default]
    Peak,
    /// Mean square over about 10 ms: follows loudness, gentler on transients.
    Rms,
}

/// A feed-forward compressor with a soft knee, separate attack and release
/// in the dB domain, make-up gain, optional look-ahead and an external key
/// (sidechain).
#[derive(Debug, Clone)]
pub struct Compressor {
    sample_rate: f64,
    delay: Lookahead,
    threshold: f32,
    ratio: f32,
    knee: f32,
    attack: f32,
    release: f32,
    makeup: f32,
    detector: Detector,
    rms: f32,
    rms_coef: f32,
    /// Smoothed gain change in dB (0 or below).
    reduction: f32,
}

impl Compressor {
    /// A compressor for `channels` channels, delaying the audio by
    /// `lookahead_ms` (0 for none) so it can react before a transient lands.
    /// Allocates; call off the audio thread.
    pub fn new(sample_rate: f64, channels: usize, lookahead_ms: f32) -> Self {
        let lookahead = (f64::from(lookahead_ms.max(0.0)) * 0.001 * sample_rate).round() as usize;
        let mut c = Self {
            sample_rate,
            delay: Lookahead::new(channels, lookahead),
            threshold: -18.0,
            ratio: 4.0,
            knee: 6.0,
            attack: 0.0,
            release: 0.0,
            makeup: 1.0,
            detector: Detector::Peak,
            rms: 0.0,
            rms_coef: coefficient(10.0, sample_rate),
            reduction: 0.0,
        };
        c.set_attack_ms(10.0);
        c.set_release_ms(120.0);
        c
    }

    pub fn set_threshold_db(&mut self, db: f32) {
        self.threshold = db;
    }

    /// Input dB over the threshold per output dB: 4 is 4:1; infinity limits.
    pub fn set_ratio(&mut self, ratio: f32) {
        self.ratio = ratio.max(1.0);
    }

    /// Width of the soft knee in dB, centred on the threshold (0 is hard).
    pub fn set_knee_db(&mut self, db: f32) {
        self.knee = db.max(0.0);
    }

    /// Time to 63% of a new, deeper gain reduction.
    pub fn set_attack_ms(&mut self, ms: f32) {
        self.attack = coefficient(ms, self.sample_rate);
    }

    /// Time to recover 63% of the way once the level drops.
    pub fn set_release_ms(&mut self, ms: f32) {
        self.release = coefficient(ms, self.sample_rate);
    }

    pub fn set_makeup_db(&mut self, db: f32) {
        self.makeup = db_to_gain(db);
    }

    pub fn set_detector(&mut self, detector: Detector) {
        self.detector = detector;
    }

    /// The look-ahead delay in samples: report it to the host.
    pub fn latency(&self) -> usize {
        self.delay.delay()
    }

    /// The gain reduction now, in dB (0 or below; make-up not included).
    pub fn gain_reduction_db(&self) -> f32 {
        self.reduction
    }

    /// The static curve: output level for a steady input level, both in dB
    /// (before make-up). For drawing the transfer curve.
    pub fn curve(&self, input_db: f32) -> f32 {
        let over = input_db - self.threshold;
        let slope = 1.0 / self.ratio - 1.0;
        if 2.0 * over < -self.knee {
            input_db
        } else if 2.0 * over.abs() <= self.knee && self.knee > 0.0 {
            // quadratic through the knee: continuous level and slope
            let x = over + self.knee / 2.0;
            input_db + slope * x * x / (2.0 * self.knee)
        } else {
            self.threshold + over / self.ratio
        }
    }

    pub fn reset(&mut self) {
        self.delay.clear();
        self.rms = 0.0;
        self.reduction = 0.0;
    }

    /// Compresses one frame in place, keyed by its own level.
    #[inline]
    pub fn process_frame(&mut self, frame: &mut [f32]) {
        let level = frame.iter().fold(0.0f32, |m, x| m.max(x.abs()));
        self.apply(frame, level);
    }

    /// Compresses one frame in place, keyed by `key` (a sidechain frame).
    #[inline]
    pub fn process_frame_keyed(&mut self, frame: &mut [f32], key: &[f32]) {
        let level = key.iter().fold(0.0f32, |m, x| m.max(x.abs()));
        self.apply(frame, level);
    }

    pub fn process_stereo(&mut self, left: &mut [f32], right: &mut [f32]) {
        for (l, r) in left.iter_mut().zip(right.iter_mut()) {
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
        let level_db = match self.detector {
            Detector::Peak => 20.0 * peak.max(1e-9).log10(),
            Detector::Rms => {
                self.rms = peak * peak + (self.rms - peak * peak) * self.rms_coef;
                10.0 * self.rms.max(1e-18).log10()
            }
        };
        let target = self.curve(level_db) - level_db;
        let coef = if target < self.reduction {
            self.attack
        } else {
            self.release
        };
        self.reduction = target + (self.reduction - target) * coef;
        let gain = db_to_gain(self.reduction) * self.makeup;
        self.delay.exchange(frame);
        frame.iter_mut().for_each(|x| *x *= gain);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn burst(len: usize, from: usize, to: usize, amplitude: f32) -> Vec<f32> {
        (0..len)
            .map(|i| {
                if (from..to).contains(&i) {
                    amplitude * (i as f32 * 0.07).sin()
                } else {
                    0.0
                }
            })
            .collect()
    }

    #[test]
    fn min_hold_and_average() {
        let mut hold = MinHold::new(3);
        let out: Vec<f32> = [5.0, 3.0, 4.0, 6.0, 7.0, 8.0, 1.0]
            .iter()
            .map(|&v| hold.push(v))
            .collect();
        assert_eq!(out, [5.0, 3.0, 3.0, 3.0, 4.0, 6.0, 1.0]);
        let mut avg = BoxAverage::new(4, 1.0);
        assert_eq!(avg.push(0.0), 0.75);
        assert_eq!((0..3).map(|_| avg.push(0.0)).last(), Some(0.0));
    }

    #[test]
    fn the_ceiling_holds_without_clipping() {
        let mut limiter = Limiter::new(48_000.0, 2, 2.0);
        limiter.set_ceiling_db(-1.0);
        let ceiling = db_to_gain(-1.0);
        // +12 dB bursts, a lone spike and quiet passages
        let mut left = burst(48_000, 4_000, 20_000, 4.0);
        left[30_000] = 8.0;
        let mut right: Vec<f32> = left.iter().map(|x| -0.5 * x).collect();
        limiter.process_stereo(&mut left, &mut right);
        let peak = left
            .iter()
            .chain(&right)
            .fold(0.0f32, |m, x| m.max(x.abs()));
        assert!(peak <= ceiling, "{peak}");
        assert!(peak > ceiling * 0.99, "and pushed right up to it: {peak}");
        assert_eq!(
            limiter.safety, 0,
            "the gain alone kept it there, no hard clip"
        );
        // the gain changed smoothly: never more than the look-ahead ramp allows
        let mut limiter = Limiter::new(48_000.0, 1, 2.0);
        let mut spike = vec![0.0f32; 400];
        spike[200] = 10.0;
        let mut gains = Vec::new();
        for x in spike.iter_mut() {
            limiter.process_frame(std::slice::from_mut(x));
            gains.push(limiter.gain);
        }
        let worst = gains
            .windows(2)
            .map(|w| (w[1] - w[0]).abs())
            .fold(0.0f32, f32::max);
        assert!(
            worst <= 0.9 / 96.0 + 1e-6,
            "a ramp over 97 samples, not a jump: {worst}"
        );
        assert!(
            (spike[200 + 96] - 1.0).abs() < 1e-5,
            "the spike arrives at the ceiling, on time"
        );
    }

    #[test]
    fn quiet_audio_passes_delayed_and_untouched() {
        let mut limiter = Limiter::new(48_000.0, 1, 1.0);
        assert_eq!(limiter.latency(), 48);
        let input = burst(1_000, 0, 1_000, 0.5);
        let mut out = input.clone();
        limiter.process_mono(&mut out);
        assert_eq!(&out[48..], &input[..1_000 - 48]);
        assert_eq!(limiter.gain_reduction_db(), 0.0);
    }

    #[test]
    fn the_gain_recovers_at_the_release_rate() {
        let mut limiter = Limiter::new(48_000.0, 1, 1.0);
        limiter.set_release_ms(50.0);
        let mut x = burst(48_000, 0, 4_800, 2.0);
        limiter.process_mono(&mut x[..4_800]);
        let deepest = limiter.gain_reduction_db();
        assert!(deepest < -5.5, "{deepest}");
        // 50 ms after the hold ends: 63% of the way back
        limiter.process_mono(&mut x[4_800..4_800 + 48 + 2_400]);
        let recovered = 1.0 - limiter.gain / db_to_gain(deepest);
        let expected = 1.0 - db_to_gain(deepest);
        assert!(
            ((1.0 - limiter.gain) / expected - (-1.0f32).exp()).abs() < 0.03,
            "{recovered}"
        );
    }

    #[test]
    fn the_compressor_curve_and_knee() {
        let mut c = Compressor::new(48_000.0, 1, 0.0);
        c.set_threshold_db(-20.0);
        c.set_ratio(4.0);
        c.set_knee_db(0.0);
        assert_eq!(c.curve(-30.0), -30.0);
        assert_eq!(c.curve(0.0), -15.0);
        c.set_knee_db(10.0);
        assert_eq!(c.curve(-26.0), -26.0, "below the knee");
        assert_eq!(c.curve(-10.0), -17.5, "above it");
        assert!(
            (c.curve(-20.0) - (-20.0 - 0.9375)).abs() < 1e-4,
            "in it: a gentle bend"
        );
        // continuous at the knee's edges
        for edge in [-25.0, -15.0] {
            assert!((c.curve(edge - 1e-3) - c.curve(edge + 1e-3)).abs() < 1e-2);
        }
        c.set_ratio(f32::INFINITY);
        c.set_knee_db(0.0);
        assert_eq!(c.curve(6.0), -20.0, "infinite ratio limits");
    }

    #[test]
    fn steady_tones_settle_on_the_curve_at_the_attack_rate() {
        let mut c = Compressor::new(48_000.0, 1, 0.0);
        c.set_threshold_db(-20.0);
        c.set_ratio(4.0);
        c.set_knee_db(0.0);
        c.set_attack_ms(5.0);
        // a square wave at -10 dBFS: peak level is constant
        let a = db_to_gain(-10.0);
        let mut x: Vec<f32> = (0..24_000)
            .map(|i| if i / 50 % 2 == 0 { a } else { -a })
            .collect();
        c.process_mono(&mut x[..240]);
        let after_attack = c.gain_reduction_db();
        assert!(
            (after_attack / -7.5 - (1.0 - (-1.0f32).exp())).abs() < 0.02,
            "63% in 5 ms: {after_attack}"
        );
        c.process_mono(&mut x[240..]);
        assert!((c.gain_reduction_db() + 7.5).abs() < 1e-3);
        let out_db = 20.0 * x[23_999].abs().log10();
        assert!(
            (out_db + 17.5).abs() < 1e-2,
            "-10 in, -17.5 out at 4:1 over -20: {out_db}"
        );
        // make-up adds on top
        c.set_makeup_db(7.5);
        let mut y = [a];
        c.process_mono(&mut y);
        assert!((y[0] - a).abs() < 1e-4);
    }

    #[test]
    fn a_key_ducks_the_signal_and_lookahead_catches_the_transient() {
        let mut c = Compressor::new(48_000.0, 1, 0.0);
        c.set_threshold_db(-30.0);
        c.set_ratio(10.0);
        c.set_attack_ms(0.0);
        let mut frame = [0.1f32];
        c.process_frame_keyed(&mut frame, &[1.0]);
        assert!(
            frame[0] < 0.01,
            "a loud key pulls the quiet signal down: {}",
            frame[0]
        );

        // with look-ahead, a step is already turned down when it comes out
        let mut c = Compressor::new(48_000.0, 1, 1.0);
        c.set_threshold_db(-20.0);
        c.set_attack_ms(0.2);
        c.set_ratio(20.0);
        let mut x = vec![0.0f32; 200];
        x[100..].fill(1.0);
        c.process_mono(&mut x);
        assert_eq!(c.latency(), 48);
        assert!(
            x[148] < 0.5,
            "the first loud sample out is already reduced: {}",
            x[148]
        );
        let mut rms = Compressor::new(48_000.0, 1, 0.0);
        rms.set_detector(Detector::Rms);
        let mut y = vec![0.5f32; 4_800];
        rms.process_mono(&mut y);
        assert!(rms.gain_reduction_db() < -1.0 && y.iter().all(|s| s.is_finite()));
    }

    #[test]
    fn true_peak_limiting_holds_between_samples_too() {
        // noise and tones whose samples miss their tops, much too loud
        let mut seed = 5u32;
        let mut noise = || {
            seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            (seed >> 8) as f32 / (1u32 << 23) as f32 - 1.0
        };
        let (mut last, mut left) = (0.0, Vec::new());
        for i in 0..30_000 {
            last += (noise() * 2.0 - last) * 0.5;
            left.push(last * (1.0 + (i as f32 * 0.0007).sin()));
        }
        let right: Vec<f32> = (0..30_000)
            .map(|i| (i as f32 * std::f32::consts::FRAC_PI_2 + 0.785).sin() * 1.6)
            .collect();
        let peak = |limiter: &mut Limiter, left: &[f32]| {
            let (mut l, mut r) = (left.to_vec(), right.clone());
            limiter.set_ceiling_db(-1.0);
            limiter.process_stereo(&mut l, &mut r);
            let mut meter = crate::LoudnessMeter::new(48_000.0, 2);
            meter.process(&[&l, &r]);
            meter.readings().true_peak_db
        };
        assert!(peak(&mut Limiter::new(48_000.0, 2, 5.0), &right) > 1.0);
        for lookahead in [1.5, 5.0] {
            for left in [&left, &right] {
                let db = peak(&mut Limiter::true_peak(48_000.0, 2, lookahead), left);
                assert!(db < -0.9 && db > -1.6, "{lookahead}: {db}");
            }
        }
    }

    #[test]
    fn true_peak_limiting_leaves_quiet_sound_alone() {
        let mut limiter = Limiter::true_peak(48_000.0, 1, 2.0);
        let latency = limiter.latency();
        assert_eq!(latency, 96 + TruePeak::LATENCY);
        let x: Vec<f32> = (0..2000).map(|i| (i as f32 * 0.2).sin() * 0.7).collect();
        let mut y = x.clone();
        limiter.process_mono(&mut y);
        assert_eq!(y[latency..], x[..2000 - latency]);
        // and a spike is met by the gain already down
        let mut spike = vec![0.01f32; 1000];
        spike[500] = 4.0;
        limiter.reset();
        limiter.process_mono(&mut spike);
        assert!(
            (spike[500 + latency] - 1.0).abs() < 0.1,
            "{}",
            spike[500 + latency]
        );
    }
}
