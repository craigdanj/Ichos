//! Loudness the way broadcasters and streaming services measure it (ITU-R
//! BS.1770-4 and EBU R 128), and true peaks.
//!
//! A [`LoudnessMeter`] runs on the audio thread. It measures loudness over the
//! last 0.4 s (momentary) and 3 s (short-term) and since the start
//! (integrated), the loudness range, and the true peak: how high the wave
//! rises between samples once it's played. A [`LoudnessDisplay`] carries the
//! readings to the editor.
//!
//! ```
//! use ichos_dsp::loudness::LoudnessMeter;
//!
//! let mut meter = LoudnessMeter::new(48_000.0, 2);
//! // a second of a 1 kHz tone, 20 dB below full scale
//! let tone: Vec<f32> = (0..48_000)
//!     .map(|i| (i as f32 * 1000.0 / 48_000.0 * std::f32::consts::TAU).sin() * 0.1)
//!     .collect();
//! meter.process(&[&tone, &tone]);
//! let r = meter.readings();
//! assert!((r.integrated + 20.0).abs() < 0.1); // LUFS
//! assert!((r.true_peak_db + 20.0).abs() < 0.1); // dBTP
//! ```

use std::f64::consts::PI;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};

/// Most channels measured.
const MAX_CHANNELS: usize = 8;
/// Quieter than this doesn't count.
const GATE: f64 = -70.0;
/// Steps of the histograms, per LU, and how many.
const STEPS: f64 = 20.0;
const BINS: usize = 2000;
/// Tenths of a second in the longest window.
const SHORT_TERM: usize = 30;
const MOMENTARY: usize = 4;

/// Points worked out per sample to find peaks between them.
const POINTS: usize = 8;
/// Samples that shape each of them.
const TAPS: usize = 24;

/// Finds how high a channel's wave goes between samples.
#[derive(Debug, Clone)]
pub struct TruePeak {
    /// By point, the ones between samples only.
    table: Box<[[f32; TAPS]; POINTS - 1]>,
    /// Twice over, so the latest are in one piece.
    past: [f32; 2 * TAPS],
    at: usize,
}

impl Default for TruePeak {
    fn default() -> Self {
        Self::new()
    }
}

impl TruePeak {
    /// Samples between an input and the peak around it coming out.
    pub const LATENCY: usize = TAPS / 2;

    pub fn new() -> Self {
        let mut table = Box::new([[0.0; TAPS]; POINTS - 1]);
        for (p, row) in table.iter_mut().enumerate() {
            let between = (p + 1) as f64 / POINTS as f64;
            let weights: [f64; TAPS] = std::array::from_fn(|i| {
                let t = i as f64 - (TAPS / 2 - 1) as f64 - between;
                let window = (PI * t / (TAPS + 1) as f64).cos().powi(2);
                (PI * t).sin() / (PI * t) * window
            });
            let sum: f64 = weights.iter().sum();
            *row = weights.map(|w| (w / sum) as f32);
        }
        Self {
            table,
            past: [0.0; 2 * TAPS],
            at: 0,
        }
    }

    pub fn reset(&mut self) {
        self.past = [0.0; 2 * TAPS];
    }

    /// Takes a sample. Gives the highest point, as a size, from the sample
    /// [`LATENCY`](Self::LATENCY) ago to the one after it.
    #[inline]
    pub fn process(&mut self, x: f32) -> f32 {
        self.past[self.at] = x;
        self.past[self.at + TAPS] = x;
        self.at = (self.at + 1) % TAPS;
        let past = &self.past[self.at..self.at + TAPS];
        let mut peak = past[TAPS / 2 - 1].abs().max(past[TAPS / 2].abs());
        for row in self.table.iter() {
            let mut sums = [0.0f32; 8];
            for (x, w) in past.chunks_exact(8).zip(row.chunks_exact(8)) {
                for ((s, x), w) in sums.iter_mut().zip(x).zip(w) {
                    *s += x * w;
                }
            }
            peak = peak.max(sums.iter().sum::<f32>().abs());
        }
        peak
    }
}

/// A second-order filter in 64 bits.
#[derive(Debug, Clone, Copy)]
struct Biquad {
    b: [f64; 3],
    a: [f64; 2],
    s: [f64; 2],
}

impl Biquad {
    #[inline]
    fn process(&mut self, x: f64) -> f64 {
        let y = self.b[0] * x + self.s[0];
        self.s[0] = self.b[1] * x - self.a[0] * y + self.s[1];
        self.s[1] = self.b[2] * x - self.a[1] * y;
        y
    }

    /// What a head does to sound: more highs. The standard gives the filter at
    /// 48 kHz; this is the analog one behind it, for any rate.
    fn head(sample_rate: f64) -> Self {
        let k = (PI * 1_681.974_450_955_533 / sample_rate).tan();
        let q = 0.707_175_236_955_419_6;
        let high = 10f64.powf(3.999_843_853_973_347 / 20.0);
        let band = high.powf(0.499_666_774_154_541_6);
        let a0 = 1.0 + k / q + k * k;
        Self {
            b: [
                (high + band * k / q + k * k) / a0,
                2.0 * (k * k - high) / a0,
                (high - band * k / q + k * k) / a0,
            ],
            a: [2.0 * (k * k - 1.0) / a0, (1.0 - k / q + k * k) / a0],
            s: [0.0; 2],
        }
    }

    /// Fewer lows, as ears hear them.
    fn lows(sample_rate: f64) -> Self {
        let k = (PI * 38.135_470_876_024_44 / sample_rate).tan();
        let q = 0.500_327_037_323_877_3;
        let a0 = 1.0 + k / q + k * k;
        Self {
            b: [1.0, -2.0, 1.0],
            a: [2.0 * (k * k - 1.0) / a0, (1.0 - k / q + k * k) / a0],
            s: [0.0; 2],
        }
    }
}

fn to_lufs(power: f64) -> f64 {
    -0.691 + 10.0 * power.max(1e-30).log10()
}

/// How loud each stretch was, by loudness.
#[derive(Debug, Clone)]
struct Histogram {
    counts: Vec<u32>,
    powers: Vec<f64>,
}

impl Histogram {
    fn new() -> Self {
        Self {
            counts: vec![0; BINS],
            powers: vec![0.0; BINS],
        }
    }

    fn bin(lufs: f64) -> usize {
        (((lufs - GATE) * STEPS).max(0.0) as usize).min(BINS - 1)
    }

    fn add(&mut self, power: f64) {
        let lufs = to_lufs(power);
        if lufs >= GATE {
            self.counts[Self::bin(lufs)] += 1;
            self.powers[Self::bin(lufs)] += power;
        }
    }

    /// The mean power of everything from a bin up, and how many there are.
    fn mean(&self, from: usize) -> Option<(f64, u64)> {
        let count: u64 = self.counts[from..].iter().map(|&c| u64::from(c)).sum();
        let power: f64 = self.powers[from..].iter().sum();
        (count > 0).then_some((power / count as f64, count))
    }

    /// The bin `below` LU under the mean, from which it's counted again.
    fn relative_gate(&self, below: f64) -> Option<usize> {
        self.mean(0).map(|(p, _)| Self::bin(to_lufs(p) - below))
    }
}

/// What a [`LoudnessMeter`] has measured. Before there's anything to measure,
/// loudness is minus infinity.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct LoudnessReadings {
    /// LUFS over the last 0.4 s.
    pub momentary: f32,
    /// LUFS over the last 3 s.
    pub short_term: f32,
    /// LUFS since the start, leaving out silences: the number streaming
    /// services go by.
    pub integrated: f32,
    /// From the quiet parts to the loud ones, in LU.
    pub range: f32,
    /// The highest true peak since the start, in dBTP.
    pub true_peak_db: f32,
}

impl Default for LoudnessReadings {
    fn default() -> Self {
        Self {
            momentary: f32::NEG_INFINITY,
            short_term: f32::NEG_INFINITY,
            integrated: f32::NEG_INFINITY,
            range: 0.0,
            true_peak_db: f32::NEG_INFINITY,
        }
    }
}

/// Measures loudness and true peaks. [`process`](Self::process) is real-time
/// safe.
#[derive(Debug, Clone)]
pub struct LoudnessMeter {
    filters: Vec<[Biquad; 2]>,
    peaks: Vec<TruePeak>,
    weights: [f64; MAX_CHANNELS],
    /// Samples in a tenth of a second, and into this one.
    tenth: usize,
    fill: usize,
    power: f64,
    /// Of the last tenths, in a ring.
    tenths: [f64; SHORT_TERM],
    count: usize,
    blocks: Histogram,
    stretches: Histogram,
    true_peak: f32,
    readings: LoudnessReadings,
}

impl LoudnessMeter {
    /// For `channels` channels, at most 8. Six are taken as 5.1 in the usual
    /// order (left, right, centre, bass, surrounds), eight as 7.1: surrounds
    /// count a little more and the bass channel not at all. Allocates.
    pub fn new(sample_rate: f64, channels: usize) -> Self {
        let channels = channels.clamp(1, MAX_CHANNELS);
        let mut weights = [1.0; MAX_CHANNELS];
        if channels >= 6 {
            weights[3] = 0.0;
            weights[4..].fill(1.41);
        }
        let filters = [Biquad::head(sample_rate), Biquad::lows(sample_rate)];
        Self {
            filters: vec![filters; channels],
            peaks: vec![TruePeak::new(); channels],
            weights,
            tenth: ((sample_rate / 10.0).round() as usize).max(1),
            fill: 0,
            power: 0.0,
            tenths: [0.0; SHORT_TERM],
            count: 0,
            blocks: Histogram::new(),
            stretches: Histogram::new(),
            true_peak: 0.0,
            readings: LoudnessReadings::default(),
        }
    }

    /// How much a channel counts: 1 for one in front, 1.41 for one beside or
    /// behind, 0 for the bass channel.
    pub fn set_channel_weight(&mut self, channel: usize, weight: f32) {
        if let Some(w) = self.weights.get_mut(channel) {
            *w = f64::from(weight);
        }
    }

    /// Starts measuring again. Real-time safe.
    pub fn reset(&mut self) {
        self.filters
            .iter_mut()
            .flatten()
            .for_each(|f| f.s = [0.0; 2]);
        self.peaks.iter_mut().for_each(TruePeak::reset);
        for h in [&mut self.blocks, &mut self.stretches] {
            h.counts.fill(0);
            h.powers.fill(0.0);
        }
        (self.fill, self.power, self.count) = (0, 0.0, 0);
        self.true_peak = 0.0;
        self.readings = LoudnessReadings::default();
    }

    /// Measures a block. Channels beyond the meter's are ignored.
    pub fn process<C: AsRef<[f32]>>(&mut self, channels: &[C]) {
        let frames = channels.iter().map(|c| c.as_ref().len()).min().unwrap_or(0);
        let mut start = 0;
        while start < frames {
            let end = frames.min(start + self.tenth - self.fill);
            for (c, peak) in channels.iter().zip(&mut self.peaks) {
                for &x in &c.as_ref()[start..end] {
                    // one bad sample mustn't spoil it for good
                    let x = if x.is_finite() { x } else { 0.0 };
                    self.true_peak = self.true_peak.max(peak.process(x));
                }
            }
            for ((c, filters), weight) in channels.iter().zip(&mut self.filters).zip(self.weights) {
                let mut sum = 0.0;
                for &x in &c.as_ref()[start..end] {
                    let x = if x.is_finite() { x } else { 0.0 };
                    let y = filters[0].process(f64::from(x));
                    let y = filters[1].process(y);
                    sum += y * y;
                }
                self.power += sum * weight;
            }
            self.fill += end - start;
            start = end;
            if self.fill == self.tenth {
                self.finish_tenth();
            }
        }
        self.readings.true_peak_db = crate::gain_to_db(self.true_peak);
    }

    fn finish_tenth(&mut self) {
        self.tenths[self.count % SHORT_TERM] = self.power / self.tenth as f64;
        self.count += 1;
        (self.fill, self.power) = (0, 0.0);
        let last = |n: usize| {
            let sum: f64 = (1..=n)
                .map(|i| self.tenths[(self.count + SHORT_TERM - i) % SHORT_TERM])
                .sum();
            sum / n as f64
        };
        if self.count >= MOMENTARY {
            let power = last(MOMENTARY);
            self.blocks.add(power);
            self.readings.momentary = to_lufs(power) as f32;
            let gate = self.blocks.relative_gate(10.0);
            if let Some((power, _)) = gate.and_then(|g| self.blocks.mean(g)) {
                self.readings.integrated = to_lufs(power) as f32;
            }
        }
        if self.count >= SHORT_TERM {
            let power = last(SHORT_TERM);
            self.stretches.add(power);
            self.readings.short_term = to_lufs(power) as f32;
            self.readings.range = self.range();
        }
    }

    /// From the quietest tenth part to the loudest twentieth.
    fn range(&self) -> f32 {
        let Some(gate) = self.stretches.relative_gate(20.0) else {
            return 0.0;
        };
        let counts = &self.stretches.counts[gate..];
        let total: u64 = counts.iter().map(|&c| u64::from(c)).sum();
        if total == 0 {
            return 0.0;
        }
        let at = |part: f64| {
            let wanted = ((total - 1) as f64 * part).round() as u64;
            let mut seen = 0;
            counts
                .iter()
                .position(|&c| {
                    seen += u64::from(c);
                    seen > wanted
                })
                .unwrap_or(0) as f64
        };
        ((at(0.95) - at(0.1)) / STEPS) as f32
    }

    pub fn readings(&self) -> LoudnessReadings {
        self.readings
    }
}

/// Carries [`LoudnessReadings`] from the audio thread to the editor, and the
/// wish to start again back. Share one in an `Arc`.
///
/// ```
/// use ichos_dsp::loudness::{LoudnessDisplay, LoudnessMeter};
///
/// let display = LoudnessDisplay::default();
/// let mut meter = LoudnessMeter::new(48_000.0, 1);
/// // in process
/// display.measure(&mut meter, &[[0.1f32; 512]]);
/// // in the editor
/// let peak = display.readings().true_peak_db;
/// assert!((peak + 20.0).abs() < 2.0);
/// display.restart(); // a click on the meter
/// ```
#[derive(Debug)]
pub struct LoudnessDisplay {
    /// In the order of the readings' fields.
    values: [AtomicU32; 5],
    restart: AtomicBool,
}

impl Default for LoudnessDisplay {
    fn default() -> Self {
        let display = Self {
            values: Default::default(),
            restart: AtomicBool::new(false),
        };
        display.show(&LoudnessReadings::default());
        display
    }
}

impl LoudnessDisplay {
    /// Measures a block with `meter` and shows its readings, first starting
    /// again if the editor asked. Audio thread; real-time safe.
    pub fn measure<C: AsRef<[f32]>>(&self, meter: &mut LoudnessMeter, channels: &[C]) {
        if self.restart.swap(false, Ordering::Relaxed) {
            meter.reset();
        }
        meter.process(channels);
        self.show(&meter.readings());
    }

    fn show(&self, r: &LoudnessReadings) {
        let values = [
            r.momentary,
            r.short_term,
            r.integrated,
            r.range,
            r.true_peak_db,
        ];
        for (shown, v) in self.values.iter().zip(values) {
            shown.store(v.to_bits(), Ordering::Relaxed);
        }
    }

    /// The latest readings.
    pub fn readings(&self) -> LoudnessReadings {
        let [momentary, short_term, integrated, range, true_peak_db] =
            std::array::from_fn(|i| f32::from_bits(self.values[i].load(Ordering::Relaxed)));
        LoudnessReadings {
            momentary,
            short_term,
            integrated,
            range,
            true_peak_db,
        }
    }

    /// Asks for everything to be measured afresh.
    pub fn restart(&self) {
        self.restart.store(true, Ordering::Relaxed);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Without true peaks, which take long in a debug build, and one channel
    /// that counts as two.
    fn quick(rate: f64) -> LoudnessMeter {
        let mut meter = LoudnessMeter::new(rate, 1);
        meter.peaks.clear();
        meter.set_channel_weight(0, 2.0);
        meter
    }

    /// A 1 kHz tone: levels in dBFS and seconds.
    fn tones(meter: &mut LoudnessMeter, rate: f64, parts: &[(f64, f64)]) -> LoudnessReadings {
        let mut i = 0u64;
        for &(db, seconds) in parts {
            let level = 10f64.powf(db / 20.0);
            let mut left = (seconds * rate) as usize;
            while left > 0 {
                let block: Vec<f32> = (0..left.min(1000))
                    .map(|_| {
                        i += 1;
                        ((i as f64 * 1000.0 / rate).fract() * 2.0 * PI).sin() as f32 * level as f32
                    })
                    .collect();
                meter.process(&[&block]);
                left -= block.len();
            }
        }
        meter.readings()
    }

    #[test]
    fn filters_are_the_standards_at_48_khz() {
        let (head, lows) = (Biquad::head(48_000.0), Biquad::lows(48_000.0));
        let want = [
            1.535_124_859_586_97,
            -2.691_696_189_406_38,
            1.198_392_810_852_85,
            -1.690_659_293_182_41,
            0.732_480_774_215_85,
            -1.990_047_454_833_98,
            0.990_072_250_366_21,
        ];
        let got = [head.b.as_slice(), &head.a, &lows.a].concat();
        for (a, b) in got.iter().zip(want) {
            assert!((a - b).abs() < 1e-9, "{a} {b}");
        }
    }

    // EBU Tech 3341 lists what a meter must show for these, within 0.1 LU.
    #[test]
    fn passes_the_ebu_loudness_tests() {
        let cases: [&[(f64, f64)]; 5] = [
            &[(-23.0, 20.0)],
            &[(-33.0, 20.0)],
            &[(-36.0, 10.0), (-23.0, 60.0), (-36.0, 10.0)],
            &[
                (-72.0, 10.0),
                (-36.0, 10.0),
                (-23.0, 60.0),
                (-36.0, 10.0),
                (-72.0, 10.0),
            ],
            &[(-26.0, 20.0), (-20.0, 20.1), (-26.0, 20.0)],
        ];
        for (parts, want) in cases.iter().zip([-23.0, -33.0, -23.0, -23.0, -23.0]) {
            let mut meter = quick(48_000.0);
            let r = tones(&mut meter, 48_000.0, parts);
            assert!((r.integrated - want).abs() <= 0.1, "{parts:?}: {r:?}");
        }
        let mut meter = quick(44_100.0);
        let r = tones(&mut meter, 44_100.0, cases[0]);
        for v in [r.momentary, r.short_term, r.integrated] {
            assert!((v + 23.0).abs() <= 0.1, "{r:?}");
        }
    }

    // and EBU Tech 3342 for these, within 1 LU
    #[test]
    fn passes_the_ebu_range_tests() {
        let cases: [(&[(f64, f64)], f32); 4] = [
            (&[(-20.0, 20.0), (-30.0, 20.0)], 10.0),
            (&[(-20.0, 20.0), (-15.0, 20.0)], 5.0),
            (&[(-40.0, 20.0), (-20.0, 20.0)], 20.0),
            (
                &[
                    (-50.0, 20.0),
                    (-35.0, 20.0),
                    (-20.0, 20.0),
                    (-35.0, 20.0),
                    (-50.0, 20.0),
                ],
                15.0,
            ),
        ];
        for (parts, want) in cases {
            let mut meter = quick(48_000.0);
            let r = tones(&mut meter, 48_000.0, parts);
            assert!((r.range - want).abs() <= 1.0, "{parts:?}: {r:?}");
        }
    }

    #[test]
    fn sees_peaks_between_samples() {
        // samples miss the top of these by up to 3 dB; the standard allows a
        // meter to be 0.4 dB under and 0.2 over
        for (divide, phase) in [(4.0, 45.0f64), (6.0, 60.0), (8.0, 67.5), (2.3, 0.0)] {
            let mut meter = LoudnessMeter::new(48_000.0, 1);
            let x: Vec<f32> = (0..4800)
                .map(|i| {
                    // no sudden start
                    let fade = (f64::from(i) / 1000.0).min(1.0);
                    ((f64::from(i) / divide * 2.0 * PI + phase.to_radians()).sin() * 0.5 * fade)
                        as f32
                })
                .collect();
            meter.process(&[&x]);
            let peak = meter.readings().true_peak_db;
            assert!(peak > -6.42 && peak < -5.82, "{divide}: {peak}");
        }
    }

    #[test]
    fn surround_channels_and_restarting() {
        let x: Vec<f32> = (0..48_000).map(|i| (i as f32 * 0.13).sin() * 0.1).collect();
        let zero = vec![0.0; x.len()];
        let only = |channel: usize| {
            let mut meter = LoudnessMeter::new(48_000.0, 6);
            let mut all = [&zero; 6];
            all[channel] = &x;
            meter.process(&all);
            meter.readings().integrated
        };
        assert!((only(4) - only(0) - 1.49).abs() < 0.01);
        assert_eq!(only(3), f32::NEG_INFINITY);

        let display = LoudnessDisplay::default();
        assert_eq!(display.readings(), LoudnessReadings::default());
        let mut meter = LoudnessMeter::new(48_000.0, 1);
        display.measure(&mut meter, &[&x]);
        assert_eq!(display.readings(), meter.readings());
        assert!(display.readings().integrated > -30.0);
        display.restart();
        display.measure(&mut meter, &[&zero[..100]]);
        assert_eq!(display.readings().integrated, f32::NEG_INFINITY);
        meter.process(&[[f32::NAN; 10]]);
        meter.process(&[&x]);
        assert!(meter.readings().integrated.is_finite());
    }
}
