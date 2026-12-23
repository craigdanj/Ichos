//! Finding the pitch of a single note, for tuners.

use crate::db_to_gain;

/// The signal is averaged down to about this rate before the search.
const MIN_RATE: f32 = 12_000.0;
/// ...or to this many samples per period of the highest pitch, if more.
const MIN_PERIOD: f32 = 8.0;

/// Works out the pitch of a single note, for a tuner or to follow a voice.
///
/// It uses the YIN method (de Cheveigné and Kawahara, 2002): find how far
/// the signal must be shifted to match itself best. Unlike picking the
/// loudest frequency, that finds the right octave when a harmonic is
/// stronger than the fundamental, as on a bass or a guitar's low strings.
///
/// Give it samples with [`push`](Self::push) and ask for the pitch as often
/// as you show it. Nothing allocates after `new`, but a search costs far
/// more than a block of audio usually should: run it on the editor's
/// thread, fed through an [`audio_tap`](crate::audio_tap).
///
/// ```
/// use ichos_dsp::PitchDetector;
///
/// let mut detector = PitchDetector::new(48_000.0, 50.0, 1_400.0); // a guitar
/// for i in 0..4_800 {
///     detector.push(0.3 * (std::f32::consts::TAU * 110.0 * i as f32 / 48_000.0).sin());
/// }
/// let hz = detector.detect().unwrap();
/// assert!((hz - 110.0).abs() < 0.1);
/// ```
#[derive(Debug, Clone)]
pub struct PitchDetector {
    sample_rate: f64,
    min_hz: f32,
    max_hz: f32,
    /// Samples averaged into one before the search.
    decimation: usize,
    sum: f32,
    count: usize,
    /// The decimated signal, written twice, half the buffer apart, so the
    /// latest half is always in one piece.
    history: Vec<f32>,
    pos: usize,
    /// Samples written, up to a full history.
    filled: usize,
    min_lag: usize,
    max_lag: usize,
    /// YIN's normalised difference at each lag.
    diff: Vec<f32>,
    threshold: f32,
    min_level: f32,
}

impl PitchDetector {
    /// A detector for notes from `min_hz` to `max_hz`. Allocates.
    ///
    /// A lower `min_hz` needs more signal before it can answer (two periods)
    /// and a longer search, so ask for no more than the instrument plays:
    /// about 25 to 500 Hz for a bass, 50 to 1400 Hz for a guitar.
    pub fn new(sample_rate: f64, min_hz: f32, max_hz: f32) -> Self {
        let sample_rate = sample_rate.max(1.0);
        let min_hz = min_hz.max(1.0);
        let max_hz = max_hz.max(min_hz);
        let target = MIN_RATE.max(MIN_PERIOD * max_hz);
        let decimation = ((sample_rate as f32 / target) as usize).max(1);
        let rate = sample_rate as f32 / decimation as f32;
        // one lag of room either side, to interpolate at the ends
        let min_lag = ((rate / max_hz) as usize).max(2);
        let max_lag = ((rate / min_hz).ceil() as usize + 1).max(min_lag + 1);
        Self {
            sample_rate,
            min_hz,
            max_hz,
            decimation,
            sum: 0.0,
            count: 0,
            history: vec![0.0; 2 * (2 * max_lag + 1)],
            pos: 0,
            filled: 0,
            min_lag,
            max_lag,
            diff: vec![0.0; max_lag + 2],
            threshold: 0.15,
            min_level: db_to_gain(-60.0),
        }
    }

    /// The sample rate it was made for.
    pub fn sample_rate(&self) -> f64 {
        self.sample_rate
    }

    /// How unclear a pitch may be, from 0 (a perfectly repeating wave) up.
    /// The default, 0.15, suits a tuner; higher answers more often, on
    /// noisier signals, and gets more wrong.
    pub fn set_threshold(&mut self, threshold: f32) {
        self.threshold = threshold.clamp(0.001, 1.0);
    }

    /// The RMS level, in dBFS, below which there is no pitch (-60 at first).
    pub fn set_min_level_db(&mut self, db: f32) {
        self.min_level = db_to_gain(db);
    }

    /// Forgets the signal so far.
    pub fn reset(&mut self) {
        self.sum = 0.0;
        self.count = 0;
        self.pos = 0;
        self.filled = 0;
    }

    /// Adds a sample. Real-time safe.
    #[inline]
    pub fn push(&mut self, x: f32) {
        // averaging is a rough low-pass, enough ahead of a search that
        // looks at whole periods
        self.sum += if x.is_finite() { x } else { 0.0 };
        self.count += 1;
        if self.count == self.decimation {
            let half = self.history.len() / 2;
            let y = self.sum / self.decimation as f32;
            self.history[self.pos] = y;
            self.history[self.pos + half] = y;
            self.pos = (self.pos + 1) % half;
            self.filled = (self.filled + 1).min(half);
            self.sum = 0.0;
            self.count = 0;
        }
    }

    /// The pitch in Hz of the last two periods of the lowest note, or `None`
    /// for silence, noise, chords and anything else without one clear pitch.
    pub fn detect(&mut self) -> Option<f32> {
        let len = self.history.len() / 2;
        if self.filled < len {
            return None;
        }
        let x = &self.history[self.pos..self.pos + len];
        let mean = x.iter().sum::<f32>() / len as f32;
        let power = x.iter().map(|s| (s - mean) * (s - mean)).sum::<f32>() / len as f32;
        if power.sqrt() < self.min_level {
            return None;
        }

        // how much the signal differs from itself `lag` samples later,
        // relative to the average over the shorter lags
        let window = self.max_lag;
        self.diff[0] = 1.0;
        let mut total = 0.0f32;
        for lag in 1..=self.max_lag + 1 {
            let d: f32 = x[..window]
                .iter()
                .zip(&x[lag..lag + window])
                .map(|(a, b)| (a - b) * (a - b))
                .sum();
            total += d;
            self.diff[lag] = if total > 0.0 {
                d * lag as f32 / total
            } else {
                1.0
            };
        }

        // the first clear dip, followed to its bottom: later ones are
        // whole numbers of periods, an octave or more too low
        let diff = &self.diff;
        let mut lag = (self.min_lag..=self.max_lag).find(|&lag| diff[lag] < self.threshold)?;
        while lag < self.max_lag && diff[lag + 1] < diff[lag] {
            lag += 1;
        }
        let rate = self.sample_rate as f32 / self.decimation as f32;
        let mut period = lag as f32 + bottom(diff[lag - 1], diff[lag], diff[lag + 1]);
        // a whole number of periods later there's another dip, and the same
        // error in finding it is shared between them
        let times = (self.max_lag as f32 / period) as usize;
        for n in 2..=times {
            let near = (period * n as f32).round() as usize;
            if near > self.max_lag || diff[near] >= 2.0 * self.threshold {
                break;
            }
            let Some(at) = (near - 1..=(near + 1).min(self.max_lag))
                .find(|&l| diff[l] <= diff[l - 1] && diff[l] <= diff[l + 1])
            else {
                break;
            };
            period = (at as f32 + bottom(diff[at - 1], diff[at], diff[at + 1])) / n as f32;
        }
        let hz = rate / period;
        (self.min_hz..=self.max_hz).contains(&hz).then_some(hz)
    }
}

/// Where between three points a parabola through them is lowest, as an
/// offset from the middle one.
fn bottom(a: f32, b: f32, c: f32) -> f32 {
    let curve = a - 2.0 * b + c;
    if curve > 1e-12 {
        (0.5 * (a - c) / curve).clamp(-1.0, 1.0)
    } else {
        0.0
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::f32::consts::TAU;

    /// A tone of `harmonics` levels at `hz`, half a second long.
    fn detect(sr: f64, range: (f32, f32), hz: f32, harmonics: &[f32]) -> Option<f32> {
        let mut d = PitchDetector::new(sr, range.0, range.1);
        for i in 0..(sr * 0.5) as usize {
            let t = (i as f64 * f64::from(hz) / sr).fract() as f32;
            d.push(
                harmonics
                    .iter()
                    .enumerate()
                    .map(|(h, a)| a * (TAU * (h + 1) as f32 * t).sin())
                    .sum(),
            );
        }
        d.detect()
    }

    const BASS: (f32, f32) = (25.0, 500.0);
    const GUITAR: (f32, f32) = (50.0, 1_400.0);

    fn assert_finds(range: (f32, f32), hz: f32, harmonics: &[f32], max_cents: f32) {
        for sr in [44_100.0, 48_000.0, 88_200.0, 96_000.0, 192_000.0] {
            let found = detect(sr, range, hz, harmonics)
                .unwrap_or_else(|| panic!("no pitch for {hz} Hz at {sr}"));
            let cents = 1200.0 * (found / hz).log2();
            assert!(
                cents.abs() < max_cents,
                "{hz} Hz at {sr}: {found} Hz, {cents} cents out"
            );
        }
    }

    #[test]
    fn finds_open_strings_with_a_louder_second_harmonic() {
        for hz in [30.87, 41.2, 55.0, 73.42, 98.0, 130.81] {
            assert_finds(BASS, hz, &[0.2, 0.3, 0.1], 1.0);
        }
        for hz in [82.41, 110.0, 146.83, 196.0, 246.94, 329.63] {
            assert_finds(GUITAR, hz, &[0.2, 0.3, 0.1], 1.0);
        }
    }

    #[test]
    fn finds_high_notes_too() {
        for hz in [440.0, 659.26, 880.0, 1_174.66, 1_318.51] {
            assert_finds(GUITAR, hz, &[0.3, 0.1], 2.0);
        }
    }

    #[test]
    fn silence_and_noise_have_no_pitch() {
        let mut d = PitchDetector::new(48_000.0, 50.0, 1_400.0);
        assert_eq!(d.detect(), None, "nothing pushed yet");
        (0..48_000).for_each(|_| d.push(0.0));
        assert_eq!(d.detect(), None);
        // an offset isn't a sound
        (0..48_000).for_each(|_| d.push(0.5));
        assert_eq!(d.detect(), None);
        let mut noise = crate::Noise::new(crate::NoiseColor::White, 48_000.0);
        (0..48_000).for_each(|_| d.push(0.3 * noise.next_sample()));
        assert_eq!(d.detect(), None);
    }

    #[test]
    fn the_level_and_reset_are_obeyed() {
        let mut d = PitchDetector::new(48_000.0, 50.0, 1_400.0);
        let play = |d: &mut PitchDetector| {
            (0..9_600).for_each(|i| d.push(0.01 * (TAU * 200.0 * i as f32 / 48_000.0).sin()));
        };
        play(&mut d);
        assert!(d.detect().is_some());
        d.set_min_level_db(-40.0); // the tone's RMS is -43 dBFS
        assert_eq!(d.detect(), None);
        d.set_min_level_db(-60.0);
        d.reset();
        assert_eq!(d.detect(), None);
        play(&mut d);
        assert!(d.detect().is_some());
    }

    #[test]
    fn notes_outside_the_range_arent_reported_as_themselves() {
        let found = detect(48_000.0, (100.0, 400.0), 60.0, &[0.3]);
        assert_eq!(found, None);
    }
}
