//! Band-limited wavetable oscillators.
//!
//! A [`Wavetable`] holds one or more single-cycle frames. Each frame is kept
//! once per octave with the harmonics above that octave's limit removed in the
//! frequency domain. The oscillator plays the copy whose harmonics all stay
//! under Nyquist at the current pitch, so no partial ever folds back as an
//! alias. It blends the two nearest frames for smooth morphing and reads with
//! cubic interpolation.
//!
//! ```
//! use ichos_dsp::wavetable::{Wavetable, WavetableOscillator};
//! use std::sync::Arc;
//!
//! // sine → triangle → saw → square, morphable
//! let table = Arc::new(Wavetable::classic(2048));
//! let mut osc = WavetableOscillator::new(table);
//! osc.set_frequency(220.0, 48_000.0);
//! osc.set_position(0.66); // the saw
//! let mut out = [0.0f32; 256];
//! osc.process(&mut out);
//! ```

use crate::fft::{Complex32, Fft};
use std::fmt;
use std::sync::Arc;

/// Why a [`Wavetable`] could not be built.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WavetableError {
    /// Frames must be a power of two from 16 to 32768 samples long.
    InvalidSize(usize),
    /// No frames, or frames of different lengths.
    BadFrames,
}

impl fmt::Display for WavetableError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidSize(n) => write!(f, "wavetable frames of {n} samples: need a power of two in 16..=32768"),
            Self::BadFrames => write!(f, "a wavetable needs at least one frame, all the same length"),
        }
    }
}

impl std::error::Error for WavetableError {}

/// Frames are stored with one sample before and two after, wrapped, so cubic
/// reads never need a modulo.
const GUARD: usize = 3;

/// Single-cycle frames prepared for band-limited playback. Build it off the
/// audio thread and share it between voices with an `Arc`.
#[derive(Debug, Clone)]
pub struct Wavetable {
    size: usize,
    frames: usize,
    /// `levels[octave][frame * (size + GUARD) ..]`; octave 0 has every
    /// harmonic, each next one half as many.
    levels: Vec<Vec<f32>>,
}

impl Wavetable {
    /// From frames of equal power-of-two length. DC is removed; levels are
    /// kept as given (normalize first if you want them matched).
    pub fn from_frames<F: AsRef<[f32]>>(frames: &[F]) -> Result<Self, WavetableError> {
        let size = frames.first().ok_or(WavetableError::BadFrames)?.as_ref().len();
        if frames.iter().any(|f| f.as_ref().len() != size) {
            return Err(WavetableError::BadFrames);
        }
        let mut fft = Fft::new(size).map_err(|_| WavetableError::InvalidSize(size))?;
        let octaves = size.trailing_zeros() as usize; // harmonics N/2, N/4, … 1
        let stride = size + GUARD;
        let mut levels = vec![vec![0.0f32; frames.len() * stride]; octaves];
        let mut spectrum = vec![Complex32::default(); size];
        let mut work = vec![Complex32::default(); size];
        for (f, frame) in frames.iter().enumerate() {
            for (s, &x) in spectrum.iter_mut().zip(frame.as_ref()) {
                *s = Complex32::new(x, 0.0);
            }
            fft.forward(&mut spectrum).map_err(|_| WavetableError::InvalidSize(size))?;
            spectrum[0] = Complex32::default(); // no DC
            for (octave, level) in levels.iter_mut().enumerate() {
                let keep = (size / 2) >> octave;
                for (k, w) in work.iter_mut().enumerate() {
                    // bin k and its mirror n-k are harmonic k
                    let harmonic = k.min(size - k);
                    // (the Nyquist bin is dropped: its phase is ambiguous)
                    *w = if harmonic <= keep && harmonic < size / 2 {
                        spectrum[k]
                    } else {
                        Complex32::default()
                    };
                }
                fft.inverse(&mut work).map_err(|_| WavetableError::InvalidSize(size))?;
                let out = &mut level[f * stride..(f + 1) * stride];
                out[0] = work[size - 1].re;
                for (o, w) in out[1..=size].iter_mut().zip(&work) {
                    *o = w.re;
                }
                out[size + 1] = work[0].re;
                out[size + 2] = work[1].re;
            }
        }
        Ok(Self { size, frames: frames.len(), levels })
    }

    /// Splits a wavetable file's samples (frames end to end, as most
    /// wavetable synths save them) into frames of `size`.
    pub fn from_samples(samples: &[f32], size: usize) -> Result<Self, WavetableError> {
        if size == 0 || samples.len() < size {
            return Err(WavetableError::BadFrames);
        }
        let frames: Vec<&[f32]> = samples.chunks_exact(size).collect();
        Self::from_frames(&frames)
    }

    /// `frames` frames of `size`, each drawn by `f(frame, phase)` with phase
    /// in `0..1`.
    pub fn from_fn(size: usize, frames: usize, f: impl Fn(usize, f32) -> f32) -> Result<Self, WavetableError> {
        let frames: Vec<Vec<f32>> =
            (0..frames).map(|k| (0..size).map(|i| f(k, i as f32 / size as f32)).collect()).collect();
        Self::from_frames(&frames)
    }

    /// One frame from harmonic amplitudes (`amplitudes[0]` is the
    /// fundamental), sine phase.
    pub fn from_harmonics(size: usize, amplitudes: &[f32]) -> Result<Self, WavetableError> {
        Self::from_fn(size, 1, |_, t| {
            amplitudes.iter().enumerate().map(|(h, a)| a * ((h + 1) as f32 * t * std::f32::consts::TAU).sin()).sum()
        })
    }

    /// Four frames to morph through: sine, triangle, saw and square, at
    /// peak 1 before band-limiting (the square then overshoots slightly, as
    /// band-limited squares do). `size` must be a power of two (2048 is typical).
    ///
    /// # Panics
    /// If `size` is not a power of two in `16..=32768`.
    pub fn classic(size: usize) -> Self {
        Self::from_fn(size, 4, |frame, t| match frame {
            0 => (t * std::f32::consts::TAU).sin(),
            1 => 1.0 - 4.0 * ((t + 0.25).fract() - 0.5).abs(),
            2 => 2.0 * (t + 0.5).fract() - 1.0,
            _ => {
                if t < 0.5 {
                    1.0
                } else {
                    -1.0
                }
            }
        })
        .expect("a power-of-two size")
    }

    /// Samples per frame.
    pub fn size(&self) -> usize {
        self.size
    }

    pub fn frames(&self) -> usize {
        self.frames
    }

    /// The octave copy to play at `increment` cycles per sample: the one
    /// with the most harmonics that all stay below Nyquist.
    #[inline]
    fn level_for(&self, increment: f32) -> usize {
        // harmonic h sounds at h × increment, which must stay under 0.5
        (0..self.levels.len())
            .find(|&octave| ((self.size / 2) >> octave) as f32 * increment < 0.5)
            .unwrap_or(self.levels.len() - 1)
    }

    #[inline]
    fn read(&self, level: usize, frame: usize, phase: f32) -> f32 {
        let stride = self.size + GUARD;
        let data = &self.levels[level][frame * stride..(frame + 1) * stride];
        let x = phase * self.size as f32;
        let i = (x as usize).min(self.size - 1);
        let t = x - i as f32;
        let (y0, y1, y2, y3) = (data[i], data[i + 1], data[i + 2], data[i + 3]);
        y1 + 0.5 * t * (y2 - y0 + t * (2.0 * y0 - 5.0 * y1 + 4.0 * y2 - y3 + t * (3.0 * (y1 - y2) + y3 - y0)))
    }
}

/// Plays a [`Wavetable`]: pitch, frame position (morph) and phase.
#[derive(Debug, Clone)]
pub struct WavetableOscillator {
    table: Arc<Wavetable>,
    phase: f64,
    increment: f32,
    level: usize,
    position: f32,
}

impl WavetableOscillator {
    pub fn new(table: Arc<Wavetable>) -> Self {
        Self { table, phase: 0.0, increment: 0.0, level: 0, position: 0.0 }
    }

    /// Swaps the table. The old one is dropped here unless something else
    /// holds it: keep a clone off the audio thread.
    pub fn set_table(&mut self, table: Arc<Wavetable>) {
        self.table = table;
        self.level = self.table.level_for(self.increment);
    }

    pub fn table(&self) -> &Arc<Wavetable> {
        &self.table
    }

    /// Sets the pitch. Frequencies at or above Nyquist are clamped just below it.
    #[inline]
    pub fn set_frequency(&mut self, hz: f32, sample_rate: f32) {
        self.increment = (hz / sample_rate).clamp(0.0, 0.499);
        self.level = self.table.level_for(self.increment);
    }

    /// Where to play in the table, `0..=1` from the first frame to the last,
    /// blending neighbours in between.
    #[inline]
    pub fn set_position(&mut self, position: f32) {
        self.position = position.clamp(0.0, 1.0);
    }

    /// Restarts the cycle at `phase` (`0.0..1.0`).
    pub fn reset(&mut self, phase: f32) {
        self.phase = f64::from(phase).rem_euclid(1.0);
    }

    /// One sample, then advances.
    #[inline]
    pub fn next_sample(&mut self) -> f32 {
        self.next_sample_with_offset(0.0)
    }

    /// One sample read `offset` cycles away from the running phase (phase
    /// modulation, FM-style), then advances.
    #[inline]
    pub fn next_sample_with_offset(&mut self, offset: f32) -> f32 {
        let phase = (self.phase as f32 + offset).rem_euclid(1.0);
        let t = &self.table;
        let out = if t.frames == 1 {
            t.read(self.level, 0, phase)
        } else {
            let x = self.position * (t.frames - 1) as f32;
            let f = (x as usize).min(t.frames - 2);
            let blend = x - f as f32;
            let a = t.read(self.level, f, phase);
            if blend == 0.0 { a } else { a + (t.read(self.level, f + 1, phase) - a) * blend }
        };
        self.phase += f64::from(self.increment);
        if self.phase >= 1.0 {
            self.phase -= 1.0;
        }
        out
    }

    /// Fills `out`.
    pub fn process(&mut self, out: &mut [f32]) {
        for s in out {
            *s = self.next_sample();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Magnitude spectrum of `x` (a power-of-two length), normalized so a
    /// full-scale sine bin is 1.
    fn spectrum(x: &[f32]) -> Vec<f32> {
        let mut fft = Fft::new(x.len()).unwrap();
        let mut data: Vec<Complex32> = x.iter().map(|&s| Complex32::new(s, 0.0)).collect();
        fft.forward(&mut data).unwrap();
        data[..x.len() / 2].iter().map(|c| c.norm() * 2.0 / x.len() as f32).collect()
    }

    #[test]
    fn a_high_saw_has_no_aliases() {
        // a bin-centred 5 kHz saw at 48 kHz: harmonics 1-4 at bins k..4k, the
        // fifth (25 kHz) would fold back to bin n - 5k
        let n = 4096;
        let k = 427;
        let hz = 48_000.0 * k as f32 / n as f32;
        let mut osc = WavetableOscillator::new(Arc::new(Wavetable::classic(2048)));
        osc.set_position(2.0 / 3.0);
        osc.set_frequency(hz, 48_000.0);
        let mut out = vec![0.0; n];
        osc.process(&mut out);
        let mag = spectrum(&out);
        let db = |m: f32| 20.0 * (m / mag[k]).log10();
        for h in 2..=4 {
            let expected = 20.0 * (1.0 / h as f32).log10(); // saw: 1/h
            assert!((db(mag[h * k]) - expected).abs() < 0.2, "harmonic {h}: {} dB", db(mag[h * k]));
        }
        let worst = (0..n / 2).filter(|b| b % k != 0).map(|b| db(mag[b])).fold(f32::MIN, f32::max);
        assert!(worst < -90.0, "everything else (aliases, interpolation) under -90 dB: {worst}");
    }

    #[test]
    fn low_notes_keep_every_harmonic_and_frames_morph() {
        let table = Arc::new(Wavetable::classic(2048));
        assert_eq!(table.level_for(20.0 / 48_000.0), 0, "a 20 Hz saw keeps all 1024 harmonics");
        assert_eq!(table.level_for(0.25), 10, "at Nyquist/2 only the fundamental fits");
        assert_eq!(table.level_for(0.2), 9, "below it, the second harmonic too");
        let mut osc = WavetableOscillator::new(table);
        osc.set_frequency(48_000.0 / 512.0, 48_000.0);
        let mut sine = [0.0; 512];
        osc.process(&mut sine);
        for (i, s) in sine.iter().enumerate() {
            assert!((s - (i as f32 / 512.0 * std::f32::consts::TAU).sin()).abs() < 1e-3);
        }
        // half way between sine and triangle: the average of the two
        osc.reset(0.0);
        osc.set_position(1.0 / 6.0);
        let mut half = [0.0; 512];
        osc.process(&mut half);
        osc.reset(0.0);
        osc.set_position(1.0 / 3.0);
        let mut tri = [0.0; 512];
        osc.process(&mut tri);
        for i in 0..512 {
            assert!((half[i] - (sine[i] + tri[i]) / 2.0).abs() < 1e-4);
        }
    }

    #[test]
    fn building_tables() {
        assert_eq!(Wavetable::from_frames::<Vec<f32>>(&[]).unwrap_err(), WavetableError::BadFrames);
        assert_eq!(Wavetable::from_frames(&[vec![0.0; 100]]).unwrap_err(), WavetableError::InvalidSize(100));
        assert_eq!(Wavetable::from_frames(&[vec![0.0; 64], vec![0.0; 32]]).unwrap_err(), WavetableError::BadFrames);
        let t = Wavetable::from_samples(&vec![0.5; 256 * 3 + 10], 256).unwrap();
        assert_eq!((t.size(), t.frames()), (256, 3));
        // DC is gone: a constant frame plays silence
        let mut osc = WavetableOscillator::new(Arc::new(t));
        osc.set_frequency(100.0, 48_000.0);
        assert!((0..100).all(|_| osc.next_sample().abs() < 1e-6));

        // two harmonics: the second disappears once it would pass Nyquist
        let organ = Arc::new(Wavetable::from_harmonics(1024, &[1.0, 0.5]).unwrap());
        let mut osc = WavetableOscillator::new(organ);
        osc.set_frequency(15_000.0, 48_000.0); // second harmonic at 30 kHz
        let mut out = vec![0.0; 4096];
        osc.process(&mut out);
        let peak = out.iter().fold(0.0f32, |m, s| m.max(s.abs()));
        assert!((peak - 1.0).abs() < 0.02, "only the fundamental: {peak}");
    }

    #[test]
    fn phase_offsets_modulate() {
        let mut osc = WavetableOscillator::new(Arc::new(Wavetable::classic(1024)));
        osc.set_frequency(0.0, 48_000.0);
        assert!((osc.next_sample_with_offset(0.25) - 1.0).abs() < 1e-4, "a quarter cycle into a sine");
        assert!(osc.next_sample_with_offset(-0.75) > 0.999, "wraps negative offsets");
    }
}
