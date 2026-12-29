//! A [`DeEsser`].

use crate::dynamics::LevelFollower;
use crate::{Crossover, db_to_gain, fx::flush, gain_to_db};

/// Softens the sharp "s" and "sh" of a voice, and leaves everything else.
///
/// An "s" is nearly all highs, while a sung or spoken vowel is nearly all lows.
/// So this doesn't go by how loud the highs are, but by how they compare with the
/// rest: a whisper and a shout are treated alike, and you don't have to set it
/// again when the singer steps back from the microphone.
///
/// Only the highs are turned down, so the voice doesn't lisp or duck. When there's
/// no "s", the sound keeps its level at every frequency.
///
/// ```
/// use ichos_dsp::DeEsser;
///
/// let mut deesser = DeEsser::new(48_000.0, 1);
/// deesser.set_frequency(5_500.0); // lower for a deep voice
/// deesser.set_range_db(8.0); // up to 8 dB softer
/// let mut voice = vec![0.1f32; 512];
/// deesser.process_mono(&mut voice);
/// let turned_down = deesser.gain_reduction_db(); // for a meter
/// # assert!(turned_down <= 0.0);
/// ```
///
/// Channels are linked (one gain for all), so the stereo image doesn't shift.
/// It adds no latency.
#[derive(Debug, Clone)]
pub struct DeEsser {
    crossover: Crossover,
    channels: usize,
    threshold: f32,
    range: f32,
    listen: bool,
    lows: LevelFollower,
    highs: LevelFollower,
    attack: f32,
    release: f32,
    /// The gain of the highs now, in dB (0 or below).
    reduction: f32,
    /// The lows and highs of each channel of a frame.
    split: Vec<[f32; 2]>,
}

/// Highs below this level, in dBFS, are breath and noise, not an "s".
const FLOOR_DB: f32 = -60.0;
/// How many dB it turns down for each that the highs are over the threshold.
const FIRMNESS: f32 = 0.5;

/// How much of the way to go each sample to be 63% there in `ms`.
fn rate(ms: f64, sample_rate: f64) -> f32 {
    (1.0 - (-1.0 / (ms * 0.001 * sample_rate)).exp()) as f32
}

impl DeEsser {
    /// One for `channels` channels that takes up to 8 dB off above 5.5 kHz.
    /// Allocates; call off the audio thread.
    pub fn new(sample_rate: f64, channels: usize) -> Self {
        let channels = channels.max(1);
        Self {
            crossover: Crossover::new(sample_rate, channels, &[5_500.0]),
            channels,
            threshold: -6.0,
            range: 8.0,
            listen: false,
            // quick to let go, or the vowel before an "s" would hide it
            lows: LevelFollower::new(8.0, sample_rate),
            highs: LevelFollower::new(8.0, sample_rate),
            attack: rate(1.0, sample_rate),
            release: rate(25.0, sample_rate),
            reduction: 0.0,
            split: vec![[0.0; 2]; channels],
        }
    }

    /// Where the highs begin, `2000..=12000` Hz: about 4500 for a deep voice, and
    /// 6500 for a high one. Glides, so you can sweep it while you listen.
    pub fn set_frequency(&mut self, hz: f32) {
        if !hz.is_nan() {
            self.crossover.set_frequency(0, hz.clamp(2_000.0, 12_000.0));
        }
    }

    /// How loud the highs must be against the lows to count as an "s", in dB
    /// (default -6). Lower catches more: at -20 it starts to dull the voice.
    pub fn set_threshold_db(&mut self, db: f32) {
        if !db.is_nan() {
            self.threshold = db;
        }
    }

    /// The most it turns the highs down, in dB (0 or more). 4 to 8 sounds
    /// natural.
    pub fn set_range_db(&mut self, db: f32) {
        self.range = db.max(0.0);
    }

    /// Lets you hear only what it takes away, to set it by ear: you should hear
    /// "s" sounds and nothing else.
    pub fn set_listen(&mut self, on: bool) {
        self.listen = on;
    }

    /// How much it turns the highs down now, in dB (0 or below).
    pub fn gain_reduction_db(&self) -> f32 {
        self.reduction
    }

    /// Forgets the sound so far.
    pub fn reset(&mut self) {
        self.crossover.reset();
        self.lows.reset();
        self.highs.reset();
        self.reduction = 0.0;
    }

    /// Processes one frame in place. Channels past the count given to `new`
    /// pass through.
    #[inline]
    pub fn process_frame(&mut self, frame: &mut [f32]) {
        let used = frame.len().min(self.channels);
        let frame = &mut frame[..used];
        let mut peaks = [0.0f32; 2];
        for (c, (x, split)) in frame.iter().zip(&mut self.split).enumerate() {
            self.crossover.split(c, flush(*x), split);
            for (peak, band) in peaks.iter_mut().zip(split) {
                *peak = peak.max(band.abs());
            }
        }
        let lows = gain_to_db(self.lows.follow(peaks[0]).max(1e-6));
        let highs = gain_to_db(self.highs.follow(peaks[1]).max(1e-6));
        // how far the highs stand out from the rest, beyond what's allowed
        let over = if highs > FLOOR_DB {
            (highs - lows - self.threshold).max(0.0)
        } else {
            0.0
        };
        let wanted = 0.0 - (FIRMNESS * over).min(self.range);
        let rate = if wanted < self.reduction {
            self.attack
        } else {
            self.release
        };
        self.reduction += (wanted - self.reduction) * rate;
        // arrive, rather than creep closer for ever
        if (wanted - self.reduction).abs() < 1e-4 {
            self.reduction = wanted;
        }
        let gain = db_to_gain(self.reduction);
        for (x, [low, high]) in frame.iter_mut().zip(&self.split) {
            *x = if self.listen {
                high * (1.0 - gain)
            } else {
                low + high * gain
            };
        }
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
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fx::{amplitude_at, noise, sine};
    use crate::{FilterMode, Slope, SteepFilter, Svf};

    const SR: f64 = 48_000.0;

    /// A vowel: a buzz at `hz` through the throat's resonances, for "ah" or "ee".
    fn vowel(n: usize, hz: f32, formants: [f32; 3]) -> Vec<f32> {
        let mut throat = formants.map(|f| {
            let mut filter = Svf::new(FilterMode::BandPass);
            filter.set(f, 10.0, SR);
            filter
        });
        (0..n)
            .map(|i| {
                // the vocal cords: a pulse that falls 12 dB per octave
                let t = (i as f32 * hz / SR as f32).fract();
                let pulse = if t < 0.6 { t * t * (0.6 - t) } else { 0.0 } * 10.0;
                let [a, b, c] = &mut throat;
                0.4 * a.process(pulse) + 0.2 * b.process(pulse) + 0.15 * c.process(pulse)
            })
            .collect()
    }

    const AH: [f32; 3] = [700.0, 1_200.0, 2_600.0];
    const EE: [f32; 3] = [300.0, 2_300.0, 3_000.0];

    /// An "s": noise above 5 kHz.
    fn ess(n: usize) -> Vec<f32> {
        let mut filter = SteepFilter::new(FilterMode::HighPass, Slope::Db24);
        filter.set(5_000.0, 0.0, SR);
        noise(n, 5)
            .iter()
            .map(|x| 0.15 * filter.process(*x))
            .collect()
    }

    /// The most it turns down after the first tenth of a second.
    fn deepest(deesser: &mut DeEsser, x: &[f32], loudness: f32) -> f32 {
        let mut deepest = 0.0f32;
        for (i, x) in x.iter().enumerate() {
            deesser.process_frame(&mut [*x * loudness]);
            if i > 4_800 {
                deepest = deepest.min(deesser.gain_reduction_db());
            }
        }
        deepest
    }

    #[test]
    fn it_softens_an_ess_and_leaves_vowels_at_any_level() {
        for loudness in [1.0, 0.1] {
            for hz in [90.0, 150.0, 260.0] {
                for formants in [AH, EE] {
                    let x = vowel(24_000, hz, formants);
                    let got = deepest(&mut DeEsser::new(SR, 1), &x, loudness);
                    assert_eq!(got, 0.0, "{hz} Hz, {formants:?}, {loudness}");
                }
            }
            let got = deepest(&mut DeEsser::new(SR, 1), &ess(24_000), loudness);
            assert!((got + 8.0).abs() < 0.01, "{loudness}: {got}");
        }
    }

    #[test]
    fn it_is_quick_enough_for_words() {
        // "ah", "s" from 200 to 350 ms, "ee"
        let mut word = vowel(9_600, 150.0, AH);
        word.extend(ess(7_200));
        word.extend(vowel(9_600, 150.0, EE));
        let mut deesser = DeEsser::new(SR, 1);
        let gains: Vec<f32> = word
            .iter()
            .map(|x| {
                deesser.process_frame(&mut [*x]);
                deesser.gain_reduction_db()
            })
            .collect();
        assert_eq!(gains[199 * 48], 0.0);
        assert!(gains[205 * 48] < -7.0);
        assert!(gains[425 * 48] > -1.0, "{}", gains[425 * 48]);
    }

    #[test]
    fn only_the_highs_go_and_you_can_hear_what_does() {
        let run = |listen: bool| {
            let mut deesser = DeEsser::new(SR, 1);
            deesser.set_range_db(12.0);
            deesser.set_threshold_db(-10.0);
            deesser.set_listen(listen);
            // a quiet low tone under a loud high one
            let mut x: Vec<f32> = sine(48_000, 500.0, 0.02)
                .iter()
                .zip(sine(48_000, 14_000.0, 0.4))
                .map(|(a, b)| a + b)
                .collect();
            deesser.process_mono(&mut x);
            let x = &x[24_000..];
            (amplitude_at(x, 500.0), amplitude_at(x, 14_000.0))
        };
        let left = 10f32.powf(-12.0 / 20.0);
        let (low, high) = run(false);
        assert!((low / 0.02 - 1.0).abs() < 0.02, "{low}");
        assert!((high / 0.4 - left).abs() < 0.02, "{high}");
        // what it takes away is the rest of the highs, and none of the lows
        let (low, high) = run(true);
        assert!(low < 0.001, "{low}");
        assert!((high / 0.4 - (1.0 - left)).abs() < 0.02, "{high}");
    }

    #[test]
    fn without_an_ess_the_sound_keeps_its_level() {
        for hz in [100.0, 3_000.0, 5_000.0] {
            let mut x = sine(24_000, hz, 0.3);
            let mut deesser = DeEsser::new(SR, 1);
            deesser.set_threshold_db(24.0); // never
            deesser.process_mono(&mut x);
            let got = amplitude_at(&x[14_400..], hz) / 0.3;
            assert!((got - 1.0).abs() < 0.01, "{hz} Hz: {got}");
        }
        // breath below the floor isn't an "s"
        let hiss = deepest(&mut DeEsser::new(SR, 1), &ess(24_000), 0.002);
        assert_eq!(hiss, 0.0);
    }

    #[test]
    fn sides_stay_linked_and_nonsense_is_harmless() {
        let mut deesser = DeEsser::new(SR, 2);
        deesser.set_frequency(f32::NAN);
        deesser.set_frequency(1e9);
        deesser.set_threshold_db(f32::NAN);
        deesser.process_frame(&mut [f32::NAN, f32::INFINITY, 1.0]);
        deesser.reset();
        let mut left = ess(9_600);
        let mut right: Vec<f32> = left.iter().map(|x| x * 0.25).collect();
        deesser.process_stereo(&mut left, &mut right);
        for (l, r) in left.iter().zip(&right) {
            assert!(l.is_finite() && (l - 4.0 * r).abs() < 1e-5);
        }
    }
}
