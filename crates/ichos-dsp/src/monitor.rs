//! Getting audio to the GUI: level meters, oscilloscopes and spectrum analysers.
//!
//! The audio thread writes; the GUI reads at its own frame rate. Nothing here
//! locks, and the audio-thread side never allocates. The GUI side is plain
//! data (dB values, sample windows, spectra), so any GUI library can draw it;
//! `ichos-egui` has ready-made widgets.
//!
//! * [`LevelMeter`]: peak and RMS per channel since the GUI last looked. Share
//!   it in an `Arc`; [`MeterBallistics`] turns the readings into a
//!   meter display (falling peaks, peak hold, clip lights).
//! * [`audio_tap`]: a stream of samples from the audio thread to the GUI,
//!   which feeds a [`Scope`] (triggered waveform) or a [`Spectrum`] (FFT).
//!
//! ```
//! use ichos_dsp::monitor::{LevelMeter, Spectrum, audio_tap};
//! use std::sync::Arc;
//!
//! let meter = Arc::new(LevelMeter::new(2));
//! let (mut tap, mut reader) = audio_tap(2, 8192);
//! let mut spectrum = Spectrum::new(2048, 48_000.0);
//!
//! // audio thread, after processing a block
//! let (l, r) = (vec![0.5f32; 256], vec![0.25f32; 256]);
//! meter.write(&[&l, &r]);
//! tap.write(&[&l, &r]);
//!
//! // GUI thread, each frame
//! let levels = meter.take();
//! assert_eq!(levels[0].peak, 0.5);
//! reader.drain(|frame| spectrum.push((frame[0] + frame[1]) * 0.5));
//! ```

use crate::Complex32;
use realfft::{RealFftPlanner, RealToComplex};
use std::collections::VecDeque;
use std::fmt;
use std::sync::Arc;
use std::sync::atomic::{AtomicU32, AtomicU64, Ordering};

/// The most channels a tap or meter carries.
pub const MAX_MONITOR_CHANNELS: usize = 8;

/// Linear level to dB, with silence at `-inf`.
fn db(x: f32) -> f32 {
    if x > 0.0 {
        20.0 * x.log10()
    } else {
        f32::NEG_INFINITY
    }
}

#[derive(Debug, Default)]
struct ChannelLevel {
    /// Highest |sample| since the last read, as `f32` bits (non-negative
    /// floats order like their bits, so `fetch_max` works).
    peak: AtomicU32,
    /// Sum of squares since the last read, as `f64` bits.
    sum_sq: AtomicU64,
    count: AtomicU32,
}

/// One channel's level since the previous [`LevelMeter::take`], linear.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct Level {
    pub peak: f32,
    pub rms: f32,
    /// Samples measured. 0 when the audio thread wrote nothing.
    pub samples: u32,
}

/// Peak and RMS levels from the audio thread to the GUI, lock-free.
#[derive(Debug)]
pub struct LevelMeter {
    channels: Vec<ChannelLevel>,
}

impl LevelMeter {
    /// A meter for `channels` channels (at most 8). Allocates.
    pub fn new(channels: usize) -> Self {
        Self {
            channels: (0..channels.clamp(1, MAX_MONITOR_CHANNELS))
                .map(|_| ChannelLevel::default())
                .collect(),
        }
    }

    pub fn channels(&self) -> usize {
        self.channels.len()
    }

    /// Measures a block. Audio thread; real-time safe. Extra channels are ignored.
    pub fn write<C: AsRef<[f32]>>(&self, channels: &[C]) {
        for (level, samples) in self.channels.iter().zip(channels) {
            let samples = samples.as_ref();
            if samples.is_empty() {
                continue;
            }
            let (mut peak, mut sum) = (0.0f32, 0.0f64);
            for &x in samples {
                let a = x.abs();
                if a.is_finite() {
                    peak = peak.max(a);
                    sum += (a as f64) * (a as f64);
                }
            }
            level.peak.fetch_max(peak.to_bits(), Ordering::Relaxed);
            // f64 add as a compare-exchange loop (works on every Rust ≥ 1.85)
            let mut bits = level.sum_sq.load(Ordering::Relaxed);
            while let Err(now) = level.sum_sq.compare_exchange_weak(
                bits,
                (f64::from_bits(bits) + sum).to_bits(),
                Ordering::Relaxed,
                Ordering::Relaxed,
            ) {
                bits = now;
            }
            level
                .count
                .fetch_add(samples.len() as u32, Ordering::Relaxed);
        }
    }

    /// Each channel's level since the last call, and starts measuring afresh.
    /// GUI thread.
    pub fn take(&self) -> Vec<Level> {
        self.channels
            .iter()
            .map(|c| {
                let peak = f32::from_bits(c.peak.swap(0, Ordering::Relaxed));
                let sum = f64::from_bits(c.sum_sq.swap(0, Ordering::Relaxed));
                let samples = c.count.swap(0, Ordering::Relaxed);
                let rms = if samples > 0 {
                    (sum / samples as f64).sqrt() as f32
                } else {
                    0.0
                };
                Level { peak, rms, samples }
            })
            .collect()
    }
}

/// What a meter shows for one channel, in dB (`-inf` for silence).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct MeterReading {
    /// The bar: jumps up at once, falls back at the release rate.
    pub peak_db: f32,
    /// The average level, smoothed (300 ms).
    pub rms_db: f32,
    /// The highest recent peak, held for a moment, then falling.
    pub hold_db: f32,
    /// A sample reached 0 dBFS since [`MeterBallistics::reset_clip`].
    pub clipped: bool,
}

impl Default for MeterReading {
    fn default() -> Self {
        Self {
            peak_db: f32::NEG_INFINITY,
            rms_db: f32::NEG_INFINITY,
            hold_db: f32::NEG_INFINITY,
            clipped: false,
        }
    }
}

/// Meter behaviour for the GUI: peaks that fall back smoothly (20 dB/s),
/// a peak-hold line (1.5 s), RMS averaged over 300 ms, and a clip light that
/// stays on until reset. Feed it [`LevelMeter::take`] once per frame.
#[derive(Debug, Clone)]
pub struct MeterBallistics {
    readings: Vec<MeterReading>,
    /// Mean square, smoothed.
    mean_sq: Vec<f32>,
    held_for: Vec<f32>,
    pub release_db_per_s: f32,
    pub hold_s: f32,
    pub rms_window_s: f32,
}

impl MeterBallistics {
    pub fn new(channels: usize) -> Self {
        Self {
            readings: vec![MeterReading::default(); channels],
            mean_sq: vec![0.0; channels],
            held_for: vec![0.0; channels],
            release_db_per_s: 20.0,
            hold_s: 1.5,
            rms_window_s: 0.3,
        }
    }

    /// Advances by `dt` seconds with the levels measured over that time.
    pub fn update(&mut self, levels: &[Level], dt: f32) {
        let dt = dt.max(0.0);
        let fall = self.release_db_per_s * dt;
        let smooth = 1.0 - (-dt / self.rms_window_s.max(1e-3)).exp();
        for (i, r) in self.readings.iter_mut().enumerate() {
            let level = levels.get(i).copied().unwrap_or_default();
            let peak = db(level.peak);
            r.peak_db = peak.max(r.peak_db - fall);
            if level.peak >= 1.0 {
                r.clipped = true;
            }
            if level.samples > 0 {
                self.mean_sq[i] += (level.rms * level.rms - self.mean_sq[i]) * smooth;
            } else {
                self.mean_sq[i] -= self.mean_sq[i] * smooth;
            }
            r.rms_db = db(self.mean_sq[i].sqrt());
            if peak >= r.hold_db {
                r.hold_db = peak;
                self.held_for[i] = 0.0;
            } else {
                self.held_for[i] += dt;
                if self.held_for[i] > self.hold_s {
                    r.hold_db -= fall;
                }
            }
        }
    }

    pub fn readings(&self) -> &[MeterReading] {
        &self.readings
    }

    /// Turns the clip lights off (usually on a click).
    pub fn reset_clip(&mut self) {
        for r in &mut self.readings {
            r.clipped = false;
        }
    }
}

/// The audio thread's end of an [`audio_tap`].
pub struct TapWriter {
    samples: rtrb::Producer<f32>,
    channels: usize,
    dropped: Arc<AtomicU64>,
}

/// The GUI's end of an [`audio_tap`].
pub struct TapReader {
    samples: rtrb::Consumer<f32>,
    channels: usize,
    dropped: Arc<AtomicU64>,
}

impl fmt::Debug for TapWriter {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("TapWriter")
            .field("channels", &self.channels)
            .finish_non_exhaustive()
    }
}

impl fmt::Debug for TapReader {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("TapReader")
            .field("channels", &self.channels)
            .finish_non_exhaustive()
    }
}

/// A lock-free stream of `channels`-channel audio (at most 8) from the audio
/// thread to the GUI, holding up to `capacity_frames` frames (a few frames of
/// GUI time: 8192 is plenty). Allocates: call off the audio thread.
pub fn audio_tap(channels: usize, capacity_frames: usize) -> (TapWriter, TapReader) {
    let channels = channels.clamp(1, MAX_MONITOR_CHANNELS);
    let (tx, rx) = rtrb::RingBuffer::new(channels * capacity_frames.max(1));
    let dropped = Arc::new(AtomicU64::new(0));
    (
        TapWriter {
            samples: tx,
            channels,
            dropped: dropped.clone(),
        },
        TapReader {
            samples: rx,
            channels,
            dropped,
        },
    )
}

impl TapWriter {
    /// Sends a block (planar channel slices). Audio thread; real-time safe.
    /// When the GUI has fallen behind (or its window is closed) and the block
    /// doesn't fit, it's dropped, never waited for. Missing channels send silence.
    pub fn write<C: AsRef<[f32]>>(&mut self, channels: &[C]) {
        let frames = channels.iter().map(|c| c.as_ref().len()).min().unwrap_or(0);
        if frames == 0 {
            return;
        }
        let ch = self.channels;
        match self.samples.write_chunk_uninit(frames * ch) {
            Ok(chunk) => {
                let samples = (0..frames * ch)
                    .map(|i| channels.get(i % ch).map_or(0.0, |c| c.as_ref()[i / ch]));
                chunk.fill_from_iter(samples);
            }
            Err(_) => {
                self.dropped.fetch_add(frames as u64, Ordering::Relaxed);
            }
        }
    }
}

impl TapReader {
    pub fn channels(&self) -> usize {
        self.channels
    }

    /// Hands every waiting frame (one sample per channel) to `each`, oldest first.
    pub fn drain(&mut self, mut each: impl FnMut(&[f32])) {
        let available = self.samples.slots() / self.channels * self.channels;
        let Ok(chunk) = self.samples.read_chunk(available) else {
            return;
        };
        let mut frame = [0.0f32; MAX_MONITOR_CHANNELS];
        let mut n = 0;
        let (a, b) = chunk.as_slices();
        for &x in a.iter().chain(b) {
            frame[n] = x;
            n += 1;
            if n == self.channels {
                each(&frame[..n]);
                n = 0;
            }
        }
        chunk.commit_all();
    }

    /// Frames the audio thread had to drop because the GUI wasn't reading.
    pub fn dropped_frames(&self) -> u64 {
        self.dropped.load(Ordering::Relaxed)
    }
}

/// An oscilloscope's memory: the most recent audio, with a window that
/// starts on a rising zero crossing so periodic waves stand still.
#[derive(Debug, Clone)]
pub struct Scope {
    history: Vec<VecDeque<f32>>,
    len: usize,
}

impl Scope {
    /// Shows `len` frames of `channels` channels.
    pub fn new(channels: usize, len: usize) -> Self {
        let len = len.max(2);
        Self {
            history: vec![VecDeque::with_capacity(2 * len); channels.max(1)],
            len,
        }
    }

    pub fn len(&self) -> usize {
        self.len
    }

    pub fn is_empty(&self) -> bool {
        self.history[0].is_empty()
    }

    /// Adds one frame.
    pub fn push(&mut self, frame: &[f32]) {
        for (c, h) in self.history.iter_mut().enumerate() {
            if h.len() == 2 * self.len {
                h.pop_front();
            }
            h.push_back(frame.get(c).copied().unwrap_or(0.0));
        }
    }

    /// The window to draw: per channel, `len` samples (fewer at first),
    /// starting at the latest rising zero crossing of channel 0 that still
    /// leaves a whole window, or simply the latest samples if there's none.
    pub fn window(&self) -> Vec<Vec<f32>> {
        let h = &self.history[0];
        let total = h.len();
        let len = self.len.min(total);
        let latest = total - len;
        let start = (1..=latest)
            .rev()
            .find(|&p| h[p - 1] < 0.0 && h[p] >= 0.0)
            .unwrap_or(latest);
        self.history
            .iter()
            .map(|h| h.range(start..start + len).copied().collect())
            .collect()
    }
}

/// A spectrum analyser: Hann-windowed FFTs of the most recent audio with 75%
/// overlap, in dB where a full-scale sine reads 0 dB, smoothed so it falls
/// back gently. Feed it with [`push`](Self::push); read the bins or
/// log-spaced [`bands`](Self::bands) for drawing. GUI thread.
pub struct Spectrum {
    size: usize,
    sample_rate: f32,
    fft: Arc<dyn RealToComplex<f32>>,
    window: Vec<f32>,
    /// The last `size` samples, a ring.
    input: Vec<f32>,
    write: usize,
    since_fft: usize,
    time: Vec<f32>,
    spec: Vec<Complex32>,
    scratch: Vec<Complex32>,
    db: Vec<f32>,
    /// dB per second the display may fall.
    pub release_db_per_s: f32,
    /// Lowest level shown (and the starting value).
    pub floor_db: f32,
}

impl fmt::Debug for Spectrum {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Spectrum")
            .field("size", &self.size)
            .field("sample_rate", &self.sample_rate)
            .finish_non_exhaustive()
    }
}

impl Spectrum {
    /// An analyser with `size`-point FFTs (a power of two, 64..=32768;
    /// 2048–8192 suits most displays).
    pub fn new(size: usize, sample_rate: f64) -> Self {
        let sample_rate = sample_rate as f32;
        let size = size.clamp(64, 32768).next_power_of_two();
        let fft = RealFftPlanner::<f32>::new().plan_fft_forward(size);
        let window: Vec<f32> = (0..size)
            .map(|i| 0.5 - 0.5 * (std::f32::consts::TAU * i as f32 / size as f32).cos())
            .collect();
        let floor_db = -120.0;
        Self {
            scratch: vec![Complex32::default(); fft.get_scratch_len()],
            spec: vec![Complex32::default(); size / 2 + 1],
            time: vec![0.0; size],
            fft,
            window,
            input: vec![0.0; size],
            write: 0,
            since_fft: 0,
            db: vec![floor_db; size / 2 + 1],
            size,
            sample_rate,
            release_db_per_s: 60.0,
            floor_db,
        }
    }

    pub fn size(&self) -> usize {
        self.size
    }

    pub fn set_sample_rate(&mut self, sample_rate: f64) {
        let sample_rate = sample_rate as f32;
        self.sample_rate = sample_rate;
    }

    pub fn sample_rate(&self) -> f64 {
        f64::from(self.sample_rate)
    }

    /// Adds a (mono) sample; runs an FFT every `size / 4` samples.
    pub fn push(&mut self, x: f32) {
        self.input[self.write] = if x.is_finite() { x } else { 0.0 };
        self.write = (self.write + 1) % self.size;
        self.since_fft += 1;
        if self.since_fft >= self.size / 4 {
            self.since_fft = 0;
            self.analyse();
        }
    }

    fn analyse(&mut self) {
        for i in 0..self.size {
            self.time[i] = self.input[(self.write + i) % self.size] * self.window[i];
        }
        let _ = self
            .fft
            .process_with_scratch(&mut self.time, &mut self.spec, &mut self.scratch);
        // a full-scale sine's bin has magnitude sum(window) / 2
        let scale = 2.0 / (self.size as f32 * 0.5);
        let hop_s = (self.size / 4) as f32 / self.sample_rate.max(1.0);
        let fall = self.release_db_per_s * hop_s;
        for (d, c) in self.db.iter_mut().zip(&self.spec) {
            let level = db(c.norm() * scale).max(self.floor_db);
            *d = level.max(*d - fall);
        }
    }

    /// Level per FFT bin, in dB; bin `i` is at [`bin_hz`](Self::bin_hz)`(i)`.
    pub fn bins_db(&self) -> &[f32] {
        &self.db
    }

    pub fn bin_hz(&self, bin: usize) -> f32 {
        bin as f32 * self.sample_rate / self.size as f32
    }

    /// `count` log-spaced bands from `min_hz` to `max_hz` (capped at Nyquist),
    /// as `(centre Hz, dB)`: each band's loudest bin, or the level interpolated
    /// between bins where bands are narrower than bins.
    pub fn bands(&self, count: usize, min_hz: f32, max_hz: f32) -> Vec<(f32, f32)> {
        let nyquist = self.sample_rate * 0.5;
        let (lo, hi) = (
            min_hz.max(1.0),
            max_hz.min(nyquist).max(min_hz.max(1.0) * 1.001),
        );
        let ratio = (hi / lo).powf(1.0 / count.max(1) as f32);
        let per_hz = self.size as f32 / self.sample_rate;
        let last = self.db.len() - 1;
        (0..count)
            .map(|b| {
                let (f0, f1) = (lo * ratio.powi(b as i32), lo * ratio.powi(b as i32 + 1));
                let centre = (f0 * f1).sqrt();
                let (b0, b1) = (
                    (f0 * per_hz).ceil() as usize,
                    (f1 * per_hz).floor() as usize,
                );
                let level = if b1 >= b0 && b0 <= last {
                    self.db[b0..=b1.min(last)]
                        .iter()
                        .copied()
                        .fold(f32::NEG_INFINITY, f32::max)
                } else {
                    let x = (centre * per_hz).min(last as f32);
                    let (i, t) = (x.floor() as usize, x.fract());
                    let next = self.db[(i + 1).min(last)];
                    self.db[i] + (next - self.db[i]) * t
                };
                (centre, level)
            })
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn meter_reports_peak_and_rms_since_last_read() {
        let meter = LevelMeter::new(2);
        meter.write(&[&[0.5f32, -0.8, 0.1][..], &[0.0; 3]]);
        meter.write(&[&[0.2f32][..], &[1.0f32][..]]);
        let levels = meter.take();
        assert_eq!(levels[0].peak, 0.8);
        assert_eq!(levels[0].samples, 4);
        let rms = ((0.25 + 0.64 + 0.01 + 0.04) / 4.0f64).sqrt() as f32;
        assert!((levels[0].rms - rms).abs() < 1e-6);
        assert_eq!(levels[1].peak, 1.0);
        assert_eq!(meter.take()[0], Level::default(), "reading starts afresh");
    }

    #[test]
    fn ballistics_fall_hold_and_latch_clips() {
        let mut b = MeterBallistics::new(1);
        b.update(
            &[Level {
                peak: 1.0,
                rms: 0.5,
                samples: 100,
            }],
            0.01,
        );
        let r = b.readings()[0];
        assert_eq!((r.peak_db, r.hold_db, r.clipped), (0.0, 0.0, true));
        // a second of silence: the bar falls 20 dB, the hold stays
        for _ in 0..100 {
            b.update(&[Level::default()], 0.01);
        }
        let r = b.readings()[0];
        assert!((r.peak_db + 20.0).abs() < 0.1, "{}", r.peak_db);
        assert_eq!(r.hold_db, 0.0);
        assert!(r.clipped);
        for _ in 0..100 {
            b.update(&[Level::default()], 0.01);
        }
        assert!(b.readings()[0].hold_db < 0.0, "the hold falls after 1.5 s");
        b.reset_clip();
        assert!(!b.readings()[0].clipped);
    }

    #[test]
    fn tap_carries_frames_in_order_and_drops_when_full() {
        let (mut tx, mut rx) = audio_tap(2, 4);
        tx.write(&[&[1.0f32, 2.0][..], &[-1.0f32, -2.0][..]]);
        tx.write(&[&[3.0f32, 4.0, 5.0][..], &[-3.0f32, -4.0, -5.0][..]]); // doesn't fit
        assert_eq!(rx.dropped_frames(), 3);
        let mut got = Vec::new();
        rx.drain(|f| got.push((f[0], f[1])));
        assert_eq!(got, vec![(1.0, -1.0), (2.0, -2.0)]);
        tx.write(&[&[6.0f32][..]]); // a missing channel is silence
        rx.drain(|f| got.push((f[0], f[1])));
        assert_eq!(got.last(), Some(&(6.0, 0.0)));
    }

    #[test]
    fn scope_window_starts_on_a_rising_zero_crossing() {
        let mut scope = Scope::new(1, 100);
        for i in 0..1000 {
            scope.push(&[(i as f32 * 0.3 + 1.0).sin()]);
        }
        let w = &scope.window()[0];
        assert_eq!(w.len(), 100);
        assert!(
            w[0] >= 0.0 && w[0] < 0.3,
            "starts at the crossing: {}",
            w[0]
        );
        assert!(w[1] > w[0], "rising");
    }

    #[test]
    fn spectrum_finds_a_sine_at_its_level() {
        let sr = 48_000.0f32;
        let mut s = Spectrum::new(4096, f64::from(sr));
        let hz = 1000.0;
        // 3 s, so the start-up transient has fallen out of the smoothed display
        for i in 0..144_000 {
            s.push(0.5 * (std::f32::consts::TAU * hz * i as f32 / sr).sin());
        }
        let (peak_bin, peak_db) =
            s.bins_db()
                .iter()
                .enumerate()
                .fold((0, f32::NEG_INFINITY), |(bi, bv), (i, &v)| {
                    if v > bv { (i, v) } else { (bi, bv) }
                });
        assert!((s.bin_hz(peak_bin) - hz).abs() < sr / 4096.0);
        assert!(
            (peak_db + 6.02).abs() < 1.5,
            "half scale is -6 dB: {peak_db}"
        );
        // far from the sine: down at the floor (Hann sidelobes)
        assert!(s.bins_db()[peak_bin * 4] < -80.0);
        let bands = s.bands(60, 20.0, 20_000.0);
        assert_eq!(bands.len(), 60);
        let loudest = bands.iter().fold(
            (0.0, f32::NEG_INFINITY),
            |a, &b| if b.1 > a.1 { b } else { a },
        );
        assert!(loudest.0 > 850.0 && loudest.0 < 1200.0, "{loudest:?}");
    }
}
