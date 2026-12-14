//! Pitch shifting and time stretching with a phase-locked phase vocoder.
//!
//! Both work frame by frame on the short-time spectrum. Each frame the
//! spectral peaks are found and every bin is assigned to its nearest peak.
//! A peak's phase is advanced by its true instantaneous frequency (measured
//! from a second analysis a short hop earlier), and the bins around it keep
//! their phase *relative to the peak* (identity phase locking, after
//! Laroche and Dolson). The plain phase vocoder advances every bin on its
//! own, which smears each partial across its bins and gives the familiar
//! washy, "phasey" sound. Locking keeps each partial's shape.
//!
//! - [`PitchShifter`] time-stretches by the pitch ratio, then resamples
//!   by the same ratio through a band-limited sinc kernel: duration is
//!   unchanged, and it works on a live stream at a fixed latency.
//! - [`TimeStretch`] reads its input at a different rate from the output:
//!   pitch is unchanged. It pulls input from a closure as it needs it, so
//!   it can play from a sample buffer or a stream. Phases are reset at
//!   onsets (a sudden rise in energy), so attacks stay sharp instead of
//!   being smeared: from an onset until it has crossed the analysis window,
//!   every frame places it at the same output time.
//!
//! Measured at 48 kHz with 2048-sample frames:
//!
//! - Sine tones come out within 0.01% of the target frequency and 0.05 dB
//!   of their level, everything else below −60 dB, for shifts within an
//!   octave and stretches from 0.25 to 8 (two octaves of shift: −50 dB).
//! - Clicks keep over 99% of their energy within ±2.7 ms of their peak at
//!   every stretch from 0.5 to 4, and a tone sustained underneath moves by
//!   less than 0.7 dB.
//! - The time stretcher reads exactly `output / stretch` input samples.
//!
//! Frame size trades time resolution
//! for frequency resolution: 2048 at 48 kHz (23 Hz bins) suits most
//! material, 4096 suits low bass, 1024 suits drums.
//!
//! ```
//! use ichos_dsp::pitch::PitchShifter;
//!
//! let mut shifter = PitchShifter::new(2048).unwrap();
//! shifter.set_semitones(7.0);
//! let mut buf = vec![0.0f32; 512];
//! shifter.process_block(&mut buf);
//! ```

use std::f64::consts::{PI, TAU};
use std::fmt;
use std::sync::Arc;

use realfft::{ComplexToReal, RealFftPlanner, RealToComplex};

use crate::fft::{Complex32, FftError};

/// Frames overlap this many times: enough for clean phase advance.
const OVERLAP: usize = 8;

/// Wraps a phase to (−π, π].
#[inline]
fn wrap(x: f64) -> f64 {
    x - TAU * ((x + PI) / TAU).floor()
}

/// One frame's per-bin analysis and peak bookkeeping, shared by both.
#[derive(Debug, Clone)]
struct Frame {
    mag: Vec<f64>,
    phase: Vec<f64>,
    /// instantaneous frequency, radians per sample
    freq: Vec<f64>,
    peaks: Vec<usize>,
    /// output phase each bin had last frame
    out_phase: Vec<f64>,
}

impl Frame {
    fn new(bins: usize) -> Self {
        Self {
            mag: vec![0.0; bins],
            phase: vec![0.0; bins],
            freq: vec![0.0; bins],
            peaks: Vec::with_capacity(bins / 2 + 1),
            out_phase: vec![0.0; bins],
        }
    }

    /// Magnitudes and phases of `spectrum`, instantaneous frequencies from
    /// the phase `hop` samples earlier (`earlier`), and the peaks.
    fn analyse(&mut self, spectrum: &[Complex32], earlier: &[f64], hop: f64, size: usize) {
        for (k, c) in spectrum.iter().enumerate() {
            self.mag[k] = f64::from(c.norm());
            self.phase[k] = f64::from(c.arg());
            let expected = TAU * k as f64 / size as f64;
            self.freq[k] = expected + wrap(self.phase[k] - earlier[k] - expected * hop) / hop;
        }
        let floor = self.mag.iter().cloned().fold(0.0, f64::max) * 1e-5;
        self.peaks.clear();
        let n = self.mag.len();
        for k in 0..n {
            let m = self.mag[k];
            let above = |j: usize| self.mag[j] < m || (self.mag[j] == m && j > k);
            if m > floor
                && (k < 1 || above(k - 1))
                && (k < 2 || above(k - 2))
                && (k + 1 >= n || above(k + 1))
                && (k + 2 >= n || above(k + 2))
            {
                self.peaks.push(k);
            }
        }
    }

    /// The bins belonging to peak `i`: halfway to its neighbours.
    fn region(&self, i: usize) -> (usize, usize) {
        let p = self.peaks[i];
        let lo = if i == 0 {
            0
        } else {
            (self.peaks[i - 1] + p) / 2 + 1
        };
        let hi = if i + 1 == self.peaks.len() {
            self.mag.len()
        } else {
            (p + self.peaks[i + 1]) / 2 + 1
        };
        (lo, hi)
    }
}

/// Zero crossings each side of the resampling kernel.
const ZEROS: usize = 16;
/// Kernel table entries per zero crossing.
const STEPS: usize = 512;
/// Kaiser window shape: about −90 dB stop band.
const BETA: f64 = 9.0;
/// Passband edge as a fraction of the (lower) Nyquist.
const CUTOFF: f64 = 0.92;

/// Zeroth-order modified Bessel function, for the Kaiser window.
fn bessel_i0(x: f64) -> f64 {
    let (mut sum, mut term, mut k) = (1.0, 1.0, 1.0);
    while term > 1e-12 * sum {
        term *= (x / (2.0 * k)).powi(2);
        sum += term;
        k += 1.0;
    }
    sum
}

/// Real-time pitch shifter: same duration, new pitch.
///
/// The input is time-stretched by the pitch ratio, then read back faster
/// or slower by the same ratio through a Kaiser-windowed sinc resampler
/// (16 zero crossings each side, about −90 dB stop band) whose cutoff
/// follows the ratio, so shifting up doesn't alias. Input and output stay
/// in step at any ratio, so the latency is fixed.
pub struct PitchShifter {
    stretch: TimeStretch,
    ratio: f64,
    kernel: Vec<f32>,
    /// input waiting for the stretcher
    fifo: Vec<f32>,
    fifo_read: usize,
    fifo_len: usize,
    /// the stretcher's output, by absolute index
    ring: Vec<f32>,
    written: u64,
    chunk: Vec<f32>,
    /// position in the stretcher's output of the next output sample
    read: f64,
    prime: usize,
}

impl fmt::Debug for PitchShifter {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("PitchShifter")
            .field("size", &self.stretch.size)
            .field("ratio", &self.ratio)
            .finish()
    }
}

/// Stretcher output kept for the resampler (a power of two).
const RING: usize = 4096;

impl PitchShifter {
    /// Frames of `size` samples (a power of two, 256 to 32768). Allocates;
    /// call off the audio thread.
    pub fn new(size: usize) -> Result<Self, FftError> {
        let stretch = TimeStretch::new(size)?;
        let kernel = (0..=ZEROS * STEPS)
            .map(|i| {
                let t = i as f64 / STEPS as f64;
                let sinc = if i == 0 {
                    1.0
                } else {
                    (PI * t).sin() / (PI * t)
                };
                let r = t / ZEROS as f64;
                (sinc * bessel_i0(BETA * (1.0 - r * r).max(0.0).sqrt()) / bessel_i0(BETA)) as f32
            })
            .collect();
        // the stretcher reads up to a frame and its largest analysis hop
        // ahead, and the resampler up to its kernel's reach at 4×
        let prime = size + size / 2 + 4 * ZEROS + 8;
        let hop = stretch.hop;
        let mut p = Self {
            stretch,
            ratio: 1.0,
            kernel,
            fifo: vec![0.0; 2 * prime + size],
            fifo_read: 0,
            fifo_len: 0,
            ring: vec![0.0; RING],
            written: 0,
            chunk: vec![0.0; hop],
            read: 0.0,
            prime,
        };
        p.reset();
        Ok(p)
    }

    /// Pitch ratio, 0.25 to 4 (2 is an octave up). Changes take effect at
    /// the stretcher's next frame.
    pub fn set_ratio(&mut self, ratio: f32) {
        self.ratio = f64::from(ratio).clamp(MIN_STRETCH, 4.0);
        self.stretch.set_stretch(self.ratio as f32);
    }

    /// Shift in semitones, −24 to +24.
    pub fn set_semitones(&mut self, semitones: f32) {
        self.set_ratio(2f32.powf(semitones.clamp(-24.0, 24.0) / 12.0));
    }

    pub fn ratio(&self) -> f32 {
        self.ratio as f32
    }

    /// Input to output delay in samples.
    pub fn latency(&self) -> usize {
        // the primed input, less the hop the stretcher's first frame skips
        self.prime - self.stretch.hop
    }

    /// Clears everything; output restarts after the latency.
    pub fn reset(&mut self) {
        self.stretch.reset();
        self.fifo.fill(0.0);
        self.fifo_read = 0;
        self.fifo_len = self.prime;
        self.ring.fill(0.0);
        self.written = 0;
        self.read = 0.0;
    }

    /// Shifts `buf` in place.
    pub fn process_block(&mut self, buf: &mut [f32]) {
        let cap = self.fifo.len();
        for s in buf {
            let at = (self.fifo_read + self.fifo_len) % cap;
            self.fifo[at] = *s;
            self.fifo_len = (self.fifo_len + 1).min(cap);
            // reach of the kernel in stretcher samples
            let scale = (1.0 / self.ratio).min(1.0) * CUTOFF;
            let reach = ZEROS as f64 / scale;
            while (self.written as f64) < self.read + reach + 2.0 {
                let Self {
                    stretch,
                    chunk,
                    fifo,
                    fifo_read,
                    fifo_len,
                    ..
                } = self;
                stretch.render(chunk, || {
                    if *fifo_len == 0 {
                        return 0.0;
                    }
                    let x = fifo[*fifo_read];
                    *fifo_read = (*fifo_read + 1) % cap;
                    *fifo_len -= 1;
                    x
                });
                for &x in self.chunk.iter() {
                    self.ring[(self.written as usize) % RING] = x;
                    self.written += 1;
                }
            }
            *s = self.resample(scale, reach);
            self.read += self.ratio;
        }
    }

    /// The stretcher's output at `self.read`, band-limited to `scale` of
    /// Nyquist.
    fn resample(&self, scale: f64, reach: f64) -> f32 {
        let centre = self.read;
        let first = (centre - reach).ceil().max(0.0) as u64;
        let last = (centre + reach).floor() as u64;
        let mut sum = 0.0f64;
        for i in first..=last.min(self.written.saturating_sub(1)) {
            let t = (i as f64 - centre).abs() * scale * STEPS as f64;
            let k = t as usize;
            if k >= ZEROS * STEPS {
                continue;
            }
            let frac = t - k as f64;
            let h = f64::from(self.kernel[k]) * (1.0 - frac) + f64::from(self.kernel[k + 1]) * frac;
            sum += h * f64::from(self.ring[(i as usize) % RING]);
        }
        (sum * scale) as f32
    }
}

/// Streaming time stretcher: same pitch, new duration.
pub struct TimeStretch {
    size: usize,
    /// synthesis hop
    hop: usize,
    /// analysis hop for the instantaneous frequency
    diff: usize,
    stretch: f64,
    analysis: Vec<f32>,
    synthesis: Vec<f32>,
    fwd: Arc<dyn RealToComplex<f32>>,
    inv: Arc<dyn ComplexToReal<f32>>,
    time: Vec<f32>,
    spectrum: Vec<Complex32>,
    scratch: Vec<Complex32>,
    frame: Frame,
    earlier: Vec<f64>,
    /// input samples held, the first at absolute index `base`
    input: Vec<f32>,
    held: usize,
    base: u64,
    /// absolute input position of the next frame's start
    position: f64,
    acc: Vec<f32>,
    ready: Vec<f32>,
    read: usize,
    energy: f64,
    /// frames left in which phases are taken from the input relative to
    /// the onset's anchor
    onset: usize,
    /// output time of the next frame, in samples
    out_time: f64,
    /// output minus input time at the last onset
    anchor: f64,
    started: bool,
}

impl fmt::Debug for TimeStretch {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("TimeStretch")
            .field("size", &self.size)
            .field("stretch", &self.stretch)
            .finish()
    }
}

/// Largest stretch slow-down / speed-up.
const MIN_STRETCH: f64 = 0.25;
const MAX_STRETCH: f64 = 8.0;

impl TimeStretch {
    /// Frames of `size` samples (a power of two, 256 to 32768). Allocates;
    /// call off the audio thread.
    pub fn new(size: usize) -> Result<Self, FftError> {
        if !size.is_power_of_two() || !(256..=32768).contains(&size) {
            return Err(FftError::InvalidSize(size));
        }
        let hop = size / OVERLAP;
        let analysis: Vec<f32> = (0..size)
            .map(|i| (0.5 - 0.5 * (TAU * i as f64 / size as f64).cos()) as f32)
            .collect();
        let synthesis: Vec<f32> = (0..size)
            .map(|i| {
                let sum: f64 = (0..OVERLAP)
                    .map(|k| f64::from(analysis[(i + k * hop) % size]).powi(2))
                    .sum();
                (f64::from(analysis[i]) / sum / size as f64) as f32
            })
            .collect();
        let mut planner = RealFftPlanner::<f32>::new();
        let fwd = planner.plan_fft_forward(size);
        let inv = planner.plan_fft_inverse(size);
        let scratch = vec![Complex32::default(); fwd.get_scratch_len().max(inv.get_scratch_len())];
        let bins = size / 2 + 1;
        // room for the frame, the difference hop, and the largest analysis hop
        let capacity = size + hop + (hop as f64 / MIN_STRETCH) as usize + 1;
        Ok(Self {
            size,
            hop,
            diff: hop,
            stretch: 1.0,
            analysis,
            synthesis,
            fwd,
            inv,
            time: vec![0.0; size],
            spectrum: vec![Complex32::default(); bins],
            scratch,
            frame: Frame::new(bins),
            earlier: vec![0.0; bins],
            input: vec![0.0; capacity],
            held: 0,
            base: 0,
            position: hop as f64,
            acc: vec![0.0; size],
            ready: vec![0.0; hop],
            read: hop,
            energy: 0.0,
            onset: 0,
            out_time: 0.0,
            anchor: 0.0,
            started: false,
        })
    }

    /// Output duration over input duration, 0.25 to 8 (2 plays at half
    /// speed). Changes take effect at the next frame.
    pub fn set_stretch(&mut self, stretch: f32) {
        self.stretch = f64::from(stretch).clamp(MIN_STRETCH, MAX_STRETCH);
    }

    pub fn stretch(&self) -> f32 {
        self.stretch as f32
    }

    /// Input samples consumed so far, counting from where the first frame
    /// starts reading.
    pub fn input_position(&self) -> f64 {
        self.position - self.hop as f64
    }

    /// Restarts from silence; the next input pulled is treated as the start.
    pub fn reset(&mut self) {
        self.held = 0;
        self.base = 0;
        self.position = self.hop as f64;
        self.acc.fill(0.0);
        self.read = self.hop;
        self.energy = 0.0;
        self.onset = 0;
        self.out_time = 0.0;
        self.anchor = 0.0;
        self.started = false;
    }

    /// Fills `out`, pulling input samples from `source` as they are needed
    /// (about `out.len() / stretch` of them, a frame ahead).
    pub fn render(&mut self, out: &mut [f32], mut source: impl FnMut() -> f32) {
        for s in out {
            if self.read == self.hop {
                self.frame(&mut source);
                self.read = 0;
            }
            *s = self.ready[self.read];
            self.read += 1;
        }
    }

    /// Analyses `size` samples starting at absolute input index `start`
    /// into `self.spectrum`.
    fn analyse(&mut self, start: u64) {
        let offset = (start - self.base) as usize;
        for ((t, x), w) in self
            .time
            .iter_mut()
            .zip(&self.input[offset..offset + self.size])
            .zip(&self.analysis)
        {
            *t = x * w;
        }
        let _ =
            self.fwd
                .process_with_scratch(&mut self.time, &mut self.spectrum, &mut self.scratch);
    }

    fn frame(&mut self, source: &mut impl FnMut() -> f32) {
        let start = self.position.round() as u64;
        let earliest = start - self.diff as u64;
        // drop what no frame needs any more, then pull what this one needs
        if earliest > self.base {
            let drop = ((earliest - self.base) as usize).min(self.held);
            self.input.copy_within(drop..self.held, 0);
            self.held -= drop;
            self.base += drop as u64;
        }
        while self.base + (self.held as u64) < start + self.size as u64 {
            self.input[self.held] = source();
            self.held += 1;
        }
        // the frame a short hop earlier gives each bin's true frequency
        self.analyse(earliest);
        for (e, c) in self.earlier.iter_mut().zip(&self.spectrum) {
            *e = f64::from(c.arg());
        }
        self.analyse(start);
        let size = self.size;
        let analysis_hop = self.hop as f64 / self.stretch;
        // how far this frame's output lies from its input
        let offset = self.out_time - start as f64;
        let Self {
            frame,
            spectrum,
            earlier,
            diff,
            hop,
            energy,
            onset,
            anchor,
            started,
            ..
        } = self;
        frame.analyse(spectrum, earlier, *diff as f64, size);
        // Onsets: energy doubling within a hop. Advancing phases frame by
        // frame would place an attack at a different output time in every
        // frame it passes through (input and output hops differ), smearing
        // it. Instead, from the onset until it has crossed the window, each
        // phase is the input's plus its frequency times the offset gained
        // since the onset: every frame puts the attack at the same output
        // time, and steady partials stay coherent.
        let now: f64 = frame.mag.iter().map(|m| m * m).sum();
        let rising = now > 2.0 * *energy && now > 1e-12;
        *energy = now;
        if !*started || (rising && *onset == 0) {
            *anchor = offset;
            *onset = (size as f64 / analysis_hop).ceil() as usize + 1;
            *started = true;
        }
        let gained = offset - *anchor;
        let anchored = *onset > 0;
        *onset = onset.saturating_sub(1);
        if anchored {
            // each bin by its own frequency: an attack is broadband, and its
            // bins' frequencies are what place it in time
            for k in 0..frame.out_phase.len() {
                frame.out_phase[k] = frame.phase[k] + frame.freq[k] * gained;
            }
        } else {
            for i in 0..frame.peaks.len() {
                let p = frame.peaks[i];
                let theta = frame.out_phase[p] + frame.freq[p] * *hop as f64;
                let (lo, hi) = frame.region(i);
                for k in lo..hi {
                    frame.out_phase[k] = theta + frame.phase[k] - frame.phase[p];
                }
            }
        }
        for (k, c) in spectrum.iter_mut().enumerate() {
            *c = Complex32::from_polar(frame.mag[k] as f32, frame.out_phase[k] as f32);
        }
        let last = spectrum.len() - 1;
        spectrum[0].im = 0.0;
        spectrum[last].im = 0.0;
        let _ =
            self.inv
                .process_with_scratch(&mut self.spectrum, &mut self.time, &mut self.scratch);
        if anchored {
            // Rotating phases by the offset gained shifts the attack
            // circularly: once it would move out of the frame it wraps round
            // to the other end. That stretch belongs before (or after) this
            // frame, so it is cleared.
            let wrap = (gained.abs().round() as usize).min(size);
            if gained > 0.0 {
                self.time[size - wrap..].fill(0.0);
            } else {
                self.time[..wrap].fill(0.0);
            }
        }
        for ((a, t), w) in self.acc.iter_mut().zip(&self.time).zip(&self.synthesis) {
            *a += t * w;
        }
        self.ready.copy_from_slice(&self.acc[..self.hop]);
        self.acc.copy_within(self.hop.., 0);
        let tail = self.size - self.hop;
        self.acc[tail..].fill(0.0);
        self.position += self.hop as f64 / self.stretch;
        self.out_time += self.hop as f64;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fft::Fft;

    const SR: f64 = 48_000.0;

    /// (frequency of the strongest component, its level in dB, the level of
    /// everything else relative to it in dB) of `x`, from a long
    /// Blackman–Harris windowed FFT with peak interpolation.
    fn analyse(x: &[f32]) -> (f64, f64, f64) {
        let n = 32_768;
        let x = &x[x.len() - n..];
        let w = |i: usize| {
            let t = TAU * i as f64 / n as f64;
            0.35875 - 0.48829 * t.cos() + 0.14128 * (2.0 * t).cos() - 0.01168 * (3.0 * t).cos()
        };
        let mut d: Vec<Complex32> = x
            .iter()
            .enumerate()
            .map(|(i, s)| Complex32::new((f64::from(*s) * w(i)) as f32, 0.0))
            .collect();
        Fft::new(n).unwrap().forward(&mut d).unwrap();
        let p: Vec<f64> = d[..n / 2].iter().map(|c| f64::from(c.norm_sqr())).collect();
        let k = (2..n / 2 - 2)
            .max_by(|&a, &b| p[a].total_cmp(&p[b]))
            .unwrap();
        let (a, b, c) = (p[k - 1].ln(), p[k].ln(), p[k + 1].ln());
        let frac = 0.5 * (a - c) / (a - 2.0 * b + c);
        let freq = (k as f64 + frac) * SR / n as f64;
        // the window's main lobe is ±4 bins
        let main: f64 = p[k - 4..=k + 4].iter().sum();
        let rest: f64 = p.iter().sum::<f64>() - main;
        let level = 10.0 * (main / (0.35875f64.powi(2) * n as f64 * n as f64 / 4.0 * 1.0)).log10();
        (freq, level, 10.0 * (rest / main).log10())
    }

    fn sine(hz: f64, n: usize) -> Vec<f32> {
        (0..n)
            .map(|i| (0.5 * (TAU * hz * i as f64 / SR).sin()) as f32)
            .collect()
    }

    fn noise(n: usize) -> Vec<f32> {
        let mut seed = 5u32;
        (0..n)
            .map(|_| {
                seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
                (seed >> 8) as f32 / (1u32 << 24) as f32 - 0.5
            })
            .collect()
    }

    /// Stretches a source made by `f(input index)` into `n` output samples.
    fn stretched(stretch: f32, n: usize, mut f: impl FnMut(usize) -> f32) -> (Vec<f32>, f64) {
        let mut ts = TimeStretch::new(2048).unwrap();
        ts.set_stretch(stretch);
        let mut i = 0;
        let mut out = vec![0.0f32; n];
        ts.render(&mut out, || {
            i += 1;
            f(i - 1)
        });
        (out, ts.input_position())
    }

    #[test]
    fn pitch_shifts_are_exact_and_clean() {
        let reference = analyse(&sine(440.0, 96_000)).1;
        for ratio in [0.25f32, 0.5, 0.8909, 1.1225, 1.5, 2.0, 4.0] {
            for hz in [110.0, 440.0, 1234.5, 3000.0] {
                if hz * f64::from(ratio) > 20_000.0 || hz * f64::from(ratio) < 40.0 {
                    continue;
                }
                let mut ps = PitchShifter::new(2048).unwrap();
                ps.set_ratio(ratio);
                let mut buf = sine(hz, 96_000);
                ps.process_block(&mut buf);
                let (f, level, rest) = analyse(&buf);
                let err = (f / (hz * f64::from(ratio)) - 1.0).abs();
                assert!(
                    err < 1e-4,
                    "×{ratio} {hz} Hz: frequency off by {:.4}%",
                    err * 100.0
                );
                assert!(
                    (level - reference).abs() < 0.05,
                    "×{ratio} {hz} Hz: level {:.2} dB",
                    level - reference
                );
                // within an octave everything else stays below −60 dB; two
                // octaves out, sidebands reach −54 dB in the treble
                let limit = if (0.5..=2.0).contains(&ratio) {
                    -60.0
                } else {
                    -50.0
                };
                assert!(
                    rest < limit,
                    "×{ratio} {hz} Hz: everything else at {rest:.1} dB"
                );
            }
        }
        // a major third shifted up a fifth: both notes move, little else
        let mut ps = PitchShifter::new(2048).unwrap();
        ps.set_ratio(1.5);
        let mut buf: Vec<f32> = (0..96_000)
            .map(|i| {
                let t = i as f64 / SR;
                (0.3 * (TAU * 440.0 * t).sin() + 0.3 * (TAU * 554.37 * t).sin()) as f32
            })
            .collect();
        ps.process_block(&mut buf);
        let n = 32_768;
        let w = |i: usize| {
            let t = TAU * i as f64 / n as f64;
            0.35875 - 0.48829 * t.cos() + 0.14128 * (2.0 * t).cos() - 0.01168 * (3.0 * t).cos()
        };
        let mut d: Vec<Complex32> = buf[buf.len() - n..]
            .iter()
            .enumerate()
            .map(|(i, s)| Complex32::new((f64::from(*s) * w(i)) as f32, 0.0))
            .collect();
        Fft::new(n).unwrap().forward(&mut d).unwrap();
        let p: Vec<f64> = d[..n / 2].iter().map(|c| f64::from(c.norm_sqr())).collect();
        let bin = |hz: f64| (hz * n as f64 / SR).round() as usize;
        let notes: f64 = [660.0, 831.555]
            .iter()
            .map(|&h| p[bin(h) - 5..=bin(h) + 5].iter().sum::<f64>())
            .sum();
        let rest = 10.0 * ((p.iter().sum::<f64>() - notes) / notes).log10();
        assert!(rest < -45.0, "chord: everything else at {rest:.1} dB");
    }

    #[test]
    fn pitch_latency_is_what_it_says() {
        for size in [1024, 2048, 4096] {
            let mut ps = PitchShifter::new(size).unwrap();
            let x = noise(48_000);
            let mut y = x.clone();
            ps.process_block(&mut y);
            let corr = |l: usize| {
                x[..30_000]
                    .iter()
                    .zip(&y[l..l + 30_000])
                    .map(|(p, q)| f64::from(*p) * f64::from(*q))
                    .sum::<f64>()
            };
            let best = (0..12_000)
                .max_by(|&a, &b| corr(a).total_cmp(&corr(b)))
                .unwrap();
            assert_eq!(best, ps.latency(), "size {size}");
        }
    }

    #[test]
    fn ratio_changes_every_block_stay_smooth() {
        let mut ps = PitchShifter::new(1024).unwrap();
        let mut buf = sine(300.0, 96_000);
        for (j, block) in buf.chunks_mut(64).enumerate() {
            ps.set_semitones(12.0 * (j as f32 * 0.01).sin());
            ps.process_block(block);
        }
        let peak = buf.iter().fold(0.0f32, |m, s| m.max(s.abs()));
        assert!(peak < 0.52, "peak {peak}");
        // no clicks: sample-to-sample steps stay within a 1.2 kHz sine's
        let step = buf
            .windows(2)
            .map(|w| (w[1] - w[0]).abs())
            .fold(0.0f32, f32::max);
        assert!(step < 0.5 * TAU as f32 * 1200.0 / 48_000.0, "step {step}");
    }

    #[test]
    fn stretching_keeps_pitch_and_level() {
        let reference = analyse(&sine(440.0, 96_000)).1;
        for stretch in [0.25f32, 0.5, 0.8, 1.5, 2.0, 4.0, 8.0] {
            for hz in [110.0, 440.0, 3000.0] {
                let src = sine(hz, 800_000);
                let (out, used) = stretched(stretch, 96_000, |i| src[i]);
                let (f, level, rest) = analyse(&out);
                assert!((f / hz - 1.0).abs() < 1e-4, "×{stretch} {hz} Hz: {f:.3} Hz");
                assert!(
                    (level - reference).abs() < 0.05,
                    "×{stretch} {hz} Hz: level {:.2} dB",
                    level - reference
                );
                assert!(
                    rest < -60.0,
                    "×{stretch} {hz} Hz: everything else at {rest:.1} dB"
                );
                assert!(
                    (used - 96_000.0 / f64::from(stretch)).abs() < 1.0,
                    "×{stretch}: read {used}"
                );
            }
        }
    }

    #[test]
    fn attacks_stay_sharp() {
        // clicks every 4800 input samples: each stretched click keeps its
        // energy within ±128 samples (2.7 ms) of its peak
        for stretch in [0.5f32, 0.8, 1.5, 2.0, 4.0] {
            let (out, _) = stretched(stretch, 96_000, |i| if i % 4800 == 0 { 1.0 } else { 0.0 });
            let period = (4800.0 * stretch) as usize;
            for k in 2..96_000 / period {
                let seg = &out[k * period - period / 2..k * period + period / 2];
                let peak = (0..seg.len())
                    .max_by(|&a, &b| seg[a].abs().total_cmp(&seg[b].abs()))
                    .unwrap();
                let all: f32 = seg.iter().map(|s| s * s).sum();
                let near: f32 = seg[peak.saturating_sub(128)..(peak + 128).min(seg.len())]
                    .iter()
                    .map(|s| s * s)
                    .sum();
                assert!(
                    near / all > 0.99,
                    "×{stretch} click {k}: {:.3} near the peak",
                    near / all
                );
            }
        }
        // a steady tone under the clicks barely moves
        for stretch in [0.5f32, 2.0] {
            let (out, _) = stretched(stretch, 96_000, |i| {
                (0.3 * (TAU * 440.0 * i as f64 / SR).sin()) as f32
                    + if i % 9600 == 4800 { 1.0 } else { 0.0 }
            });
            let amps: Vec<f64> = out[12_000..90_000]
                .chunks(1024)
                .map(|c| {
                    let (mut re, mut im) = (0.0f64, 0.0f64);
                    for (j, s) in c.iter().enumerate() {
                        let ph = TAU * 440.0 * j as f64 / SR;
                        re += f64::from(*s) * ph.cos();
                        im += f64::from(*s) * ph.sin();
                    }
                    2.0 * (re * re + im * im).sqrt() / c.len() as f64
                })
                .collect();
            let (lo, hi) = amps
                .iter()
                .fold((f64::MAX, f64::MIN), |(a, b), &x| (a.min(x), b.max(x)));
            assert!(
                20.0 * (hi / lo).log10() < 0.7,
                "×{stretch}: tone moves {:.2} dB",
                20.0 * (hi / lo).log10()
            );
        }
    }
}
