//! Band-limited wavetable oscillators.
//!
//! A [`Wavetable`] holds one or more single-cycle frames. Each frame is kept
//! as a set of band-limited levels a third of an octave apart (and one for
//! every harmonic count below 16), with the harmonics above each level's
//! limit removed in the frequency domain. The oscillator plays the richest
//! level whose harmonics all stay under Nyquist at the current pitch, so no
//! partial ever folds back as an alias and every note keeps its harmonics to
//! within a third of an octave of Nyquist: above 19 kHz at 48 kHz, where
//! octave-spaced levels lose everything above 14 kHz on some notes.
//!
//! Each level is stored with at least 16 samples per cycle of its highest
//! harmonic (512 to 4096 samples per frame), so cubic reads stay within
//! −85 dB of the exact waveform from C2 up. That costs about 218 KB per
//! 2048-sample frame: a 256-frame table takes about 56 MB.
//!
//! The oscillator blends the two nearest frames for smooth morphing. For
//! phase modulation or warps, [`WavetableOscillator::set_phase_modulation`]
//! and [`WavetableOscillator::set_spread`] leave room above the played
//! harmonics, so the sidebands they make stay under Nyquist too.
//!
//! [`WavetableOscillator::set_warp`] bends, syncs or mirrors the phase the
//! table is read at, and each warp leaves itself room the same way. Bend is
//! a smooth warp and stays alias-free (−90 dB on a saw at 2 kHz). Sync and
//! mirror put jumps and corners in the wave, which make harmonics without
//! end; each edge is band-limited as it happens with a [`MinBlep`] (jumps in
//! value and the first three derivatives, no latency), and sync and mirror
//! keep the table's harmonics to a third of the sample rate so those
//! corrections have room to work. Measured worst aliases at 48 kHz, over
//! sync ratios to 12 and sine, triangle, saw and square frames: −67 to
//! −143 dB at 500 Hz (a saw −69 to −93), −48 to −103 dB at 2 kHz (a saw −48
//! to −64), 25 to 100 dB better than uncorrected.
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
//! osc.render(&mut out);
//! ```

use crate::MinBlep;
use crate::fft::{Complex32, Fft};
use std::fmt;
use std::sync::Arc;

/// Why a [`Wavetable`] could not be built.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum WavetableError {
    /// Frames must be a power of two from 16 to 32768 samples long.
    InvalidSize(usize),
    /// No frames, or frames of different lengths.
    BadFrames,
}

impl fmt::Display for WavetableError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidSize(n) => write!(
                f,
                "wavetable frames of {n} samples: need a power of two in 16..=32768"
            ),
            Self::BadFrames => write!(
                f,
                "a wavetable needs at least one frame, all the same length"
            ),
        }
    }
}

impl std::error::Error for WavetableError {}

/// Frames are stored with one sample before and two after, wrapped, so cubic
/// reads never need a modulo.
const GUARD: usize = 3;

/// Samples stored per cycle of a level's highest harmonic, at least. Cubic
/// reads of a harmonic stored this finely leave interpolation images far
/// below the signal (see the tests).
const STORAGE: usize = 16;
/// Shortest stored level: the top levels keep few harmonics, but their
/// fundamental still needs many samples per cycle.
const MIN_LEN: usize = 512;
/// Longest stored level, unless the frames are longer still.
const MAX_LEN: usize = 4096;
/// Below this many harmonics, a level for every count: a third-octave step
/// would skip the only harmonic left in the top octave of hearing.
const EVERY_COUNT_BELOW: usize = 16;

/// One band-limited copy of every frame.
#[derive(Debug, Clone)]
struct Level {
    /// Highest harmonic kept.
    harmonics: usize,
    /// Samples per stored cycle (a power of two).
    len: usize,
    /// `frames × (len + GUARD)` samples.
    data: Vec<f32>,
}

/// Single-cycle frames prepared for band-limited playback. Build it off the
/// audio thread and share it between voices with an `Arc`.
#[derive(Debug, Clone)]
pub struct Wavetable {
    size: usize,
    frames: usize,
    /// Richest first: a third of an octave apart down to
    /// [`EVERY_COUNT_BELOW`] harmonics, then every count down to one.
    levels: Vec<Level>,
}

/// Harmonic counts of the levels for frames of `size`: a third of an octave
/// apart from the most a frame holds, then every count below 16.
fn level_harmonics(size: usize) -> Vec<usize> {
    let top = size / 2 - 1; // the Nyquist bin's phase is ambiguous: dropped
    let mut counts: Vec<usize> = (0..)
        .map(|k| (top as f64 * 2f64.powf(-f64::from(k) / 3.0)).round() as usize)
        .take_while(|&h| h > EVERY_COUNT_BELOW)
        .collect();
    counts.dedup();
    counts.extend((1..=EVERY_COUNT_BELOW.min(top)).rev());
    counts
}

/// Samples per stored cycle of a level keeping `harmonics` of frames of `size`.
fn level_len(harmonics: usize, size: usize) -> usize {
    (harmonics * STORAGE)
        .next_power_of_two()
        .clamp(MIN_LEN, MAX_LEN.max(size))
}

impl Wavetable {
    /// From frames of equal power-of-two length. DC is removed; levels are
    /// kept as given (normalize first if you want them matched).
    pub fn from_frames<F: AsRef<[f32]>>(frames: &[F]) -> Result<Self, WavetableError> {
        let size = frames
            .first()
            .ok_or(WavetableError::BadFrames)?
            .as_ref()
            .len();
        if frames.iter().any(|f| f.as_ref().len() != size) {
            return Err(WavetableError::BadFrames);
        }
        let mut fft = Fft::new(size).map_err(|_| WavetableError::InvalidSize(size))?;
        let mut levels: Vec<Level> = level_harmonics(size)
            .into_iter()
            .map(|harmonics| {
                let len = level_len(harmonics, size);
                Level {
                    harmonics,
                    len,
                    data: vec![0.0; frames.len() * (len + GUARD)],
                }
            })
            .collect();
        let mut plans: Vec<(usize, Fft)> = Vec::new();
        let mut spectrum = vec![Complex32::default(); size];
        for (f, frame) in frames.iter().enumerate() {
            for (s, &x) in spectrum.iter_mut().zip(frame.as_ref()) {
                *s = Complex32::new(x, 0.0);
            }
            fft.forward(&mut spectrum)
                .map_err(|_| WavetableError::InvalidSize(size))?;
            for level in &mut levels {
                let n = level.len;
                if !plans.iter().any(|(len, _)| *len == n) {
                    plans.push((n, Fft::new(n).map_err(|_| WavetableError::InvalidSize(n))?));
                }
                let plan = &mut plans
                    .iter_mut()
                    .find(|(len, _)| *len == n)
                    .expect("planned above")
                    .1;
                // harmonic k sits in bin k and its mirror; the inverse is scaled
                // by 1/n, so rescale for the change of length
                let scale = n as f32 / size as f32;
                let mut work = vec![Complex32::default(); n];
                for k in 1..=level.harmonics {
                    work[k] = spectrum[k] * scale;
                    work[n - k] = spectrum[size - k] * scale;
                }
                plan.inverse(&mut work)
                    .map_err(|_| WavetableError::InvalidSize(n))?;
                let out = &mut level.data[f * (n + GUARD)..(f + 1) * (n + GUARD)];
                out[0] = work[n - 1].re;
                for (o, w) in out[1..=n].iter_mut().zip(&work) {
                    *o = w.re;
                }
                out[n + 1] = work[0].re;
                out[n + 2] = work[1].re;
            }
        }
        Ok(Self {
            size,
            frames: frames.len(),
            levels,
        })
    }

    /// A wavetable file's samples (mono, frames end to end, as wavetable
    /// synths save them), laid out the way they are usually meant:
    ///
    /// - frames of `frame_size` when given (read it from the file with
    ///   [`clm_frame_size`]);
    /// - otherwise frames of 2048 when the length divides evenly, the common
    ///   layout;
    /// - otherwise, a file of at most 4096 samples is one single cycle;
    /// - and anything longer is cut into 2048-sample frames.
    ///
    /// Frames that are not a power of two long (a 600-sample cycle, say) are
    /// resampled exactly through their spectrum to the next power of two, so
    /// every harmonic keeps its level. More than `max_frames` frames are
    /// thinned evenly, keeping the first and the last.
    ///
    /// With `ichos-io`, reading a file is:
    ///
    /// ```text
    /// let bytes = std::fs::read(path)?;
    /// let (_, channels) = WavReader::parse(&bytes)?;
    /// let mono: Vec<f32> = (0..channels[0].len())
    ///     .map(|i| channels.iter().map(|c| c[i]).sum::<f32>() / channels.len() as f32)
    ///     .collect();
    /// let table = Wavetable::from_file(&mono, clm_frame_size(&bytes), 256)?;
    /// ```
    pub fn from_file(
        samples: &[f32],
        frame_size: Option<usize>,
        max_frames: usize,
    ) -> Result<Self, WavetableError> {
        const COMMON: usize = 2048;
        if samples.len() < 16 || max_frames == 0 {
            return Err(WavetableError::BadFrames);
        }
        let len = match frame_size {
            Some(n) if (16..=samples.len()).contains(&n) => n,
            _ if samples.len() % COMMON == 0 => COMMON,
            _ if samples.len() <= 2 * COMMON => samples.len(),
            _ => COMMON,
        };
        let count = samples.len() / len;
        let picks: Vec<usize> = if count > max_frames {
            if max_frames == 1 {
                vec![0]
            } else {
                (0..max_frames)
                    .map(|i| i * (count - 1) / (max_frames - 1))
                    .collect()
            }
        } else {
            (0..count).collect()
        };
        let frames: Vec<&[f32]> = picks
            .iter()
            .map(|&f| &samples[f * len..(f + 1) * len])
            .collect();
        if len.is_power_of_two() && len <= 32768 {
            return Self::from_frames(&frames);
        }
        let size = len.next_power_of_two().clamp(16, 32768);
        let resampled: Vec<Vec<f32>> = frames.iter().map(|f| resample_cycle(f, size)).collect();
        Self::from_frames(&resampled)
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
    pub fn from_fn(
        size: usize,
        frames: usize,
        f: impl Fn(usize, f32) -> f32,
    ) -> Result<Self, WavetableError> {
        let frames: Vec<Vec<f32>> = (0..frames)
            .map(|k| (0..size).map(|i| f(k, i as f32 / size as f32)).collect())
            .collect();
        Self::from_frames(&frames)
    }

    /// One frame from harmonic amplitudes (`amplitudes[0]` is the
    /// fundamental), sine phase.
    pub fn from_harmonics(size: usize, amplitudes: &[f32]) -> Result<Self, WavetableError> {
        Self::from_fn(size, 1, |_, t| {
            amplitudes
                .iter()
                .enumerate()
                .map(|(h, a)| a * ((h + 1) as f32 * t * std::f32::consts::TAU).sin())
                .sum()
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

    /// The level to play at `increment` cycles per sample: the one with the
    /// most harmonics that all stay below Nyquist.
    #[inline]
    fn level_for(&self, increment: f32) -> usize {
        // harmonic h sounds at h × increment, which must stay under 0.5
        self.richest(|h| h as f32 * increment < 0.5)
    }

    /// The richest level whose highest harmonic passes `fits`.
    #[inline]
    fn richest(&self, fits: impl Fn(usize) -> bool) -> usize {
        self.levels
            .iter()
            .position(|l| fits(l.harmonics))
            .unwrap_or(self.levels.len() - 1)
    }

    /// Highest harmonic played at `increment` cycles per sample.
    pub fn harmonics_at(&self, increment: f32) -> usize {
        self.levels[self.level_for(increment)].harmonics
    }

    #[inline]
    fn read(&self, level: usize, frame: usize, phase: f32) -> f32 {
        let l = &self.levels[level];
        let stride = l.len + GUARD;
        let data = &l.data[frame * stride..(frame + 1) * stride];
        let x = phase * l.len as f32;
        let i = (x as usize).min(l.len - 1);
        let t = x - i as f32;
        let (y0, y1, y2, y3) = (data[i], data[i + 1], data[i + 2], data[i + 3]);
        y1 + 0.5
            * t
            * (y2 - y0
                + t * (2.0 * y0 - 5.0 * y1 + 4.0 * y2 - y3 + t * (3.0 * (y1 - y2) + y3 - y0)))
    }
}

/// One cycle resampled to `size` samples through its spectrum: every
/// harmonic both lengths can hold keeps its amplitude and phase.
fn resample_cycle(cycle: &[f32], size: usize) -> Vec<f32> {
    use rustfft::FftPlanner;
    let n = cycle.len();
    let mut planner = FftPlanner::<f32>::new();
    let mut spectrum: Vec<Complex32> = cycle.iter().map(|&x| Complex32::new(x, 0.0)).collect();
    planner.plan_fft_forward(n).process(&mut spectrum);
    // harmonics below both Nyquists (an exact Nyquist bin has no phase to keep)
    let keep = (n.min(size) - 1) / 2;
    let mut out = vec![Complex32::default(); size];
    out[0] = spectrum[0];
    for k in 1..=keep {
        out[k] = spectrum[k];
        out[size - k] = spectrum[n - k];
    }
    planner.plan_fft_inverse(size).process(&mut out);
    out.iter().map(|c| c.re / n as f32).collect()
}

/// The frame size a wavetable `.wav` file declares in its `clm ` chunk (the
/// `<!>2048 …` text Serum and other synths write), if it has one.
pub fn clm_frame_size(wav: &[u8]) -> Option<usize> {
    if wav.len() < 12 || &wav[0..4] != b"RIFF" || &wav[8..12] != b"WAVE" {
        return None;
    }
    let mut at = 12;
    while at + 8 <= wav.len() {
        let len = u32::from_le_bytes([wav[at + 4], wav[at + 5], wav[at + 6], wav[at + 7]]) as usize;
        let body = &wav[at + 8..(at + 8).saturating_add(len).min(wav.len())];
        if &wav[at..at + 4] == b"clm " {
            let text = body.strip_prefix(b"<!>")?;
            let digits = text.iter().take_while(|b| b.is_ascii_digit()).count();
            return std::str::from_utf8(&text[..digits])
                .ok()?
                .parse()
                .ok()
                .filter(|n| (16..=65_536).contains(n));
        }
        at = at
            .saturating_add(8)
            .saturating_add(len)
            .saturating_add(len & 1);
    }
    None
}

/// How high, in cycles per sample, sync and mirror let the table's
/// harmonics go once sped up, and sync the restarted cycle itself. A wave
/// with harmonics near Nyquist jumps in every derivative at once when
/// restarted or turned, more than any edge correction can follow; a third
/// of the sample rate leaves the corrections room to work (30 dB less
/// aliasing on a synced saw than at Nyquist) and still sounds to 22 kHz,
/// as the edges themselves fill the top octave.
const EDGE_ROOM: f32 = 0.33;

/// The sync ratio actually played: the restarted cycle's own pitch is kept
/// below [`EDGE_ROOM`] × the sample rate, so a sync sweep stops rising at
/// the top instead of folding.
#[inline]
fn sync_ratio(ratio: f32, increment: f32) -> f32 {
    ratio.min(EDGE_ROOM / increment.max(1e-9)).max(1.0)
}

/// A reshaping of the phase a [`WavetableOscillator`] reads its table at.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
#[non_exhaustive]
pub enum Warp {
    #[default]
    None,
    /// Squeezes one half of the cycle and stretches the other (phase
    /// distortion), smoothly: −1 to 1, 0 is no change. The read phase is
    /// φ − (0.95·amount/2π)·sin 2πφ.
    Bend(f32),
    /// Hard sync: the table restarts every cycle but runs this many times
    /// faster (1 to 16), as if synced to a master at the note's pitch. The
    /// faster cycle is kept below a third of the sample rate.
    Sync(f32),
    /// Plays the cycle forwards then backwards, each at twice the speed:
    /// a saw becomes a triangle, a one-sided wave becomes symmetric.
    Mirror,
}

/// Plays a [`Wavetable`]: pitch, frame position (morph) and phase.
#[derive(Debug, Clone)]
pub struct WavetableOscillator {
    table: Arc<Wavetable>,
    phase: f64,
    increment: f32,
    level: usize,
    position: f32,
    room: Room,
    warp: Warp,
    /// band-limit the warps' edges (on unless measuring)
    correct: bool,
    edges: MinBlep,
}

/// Room left above the played harmonics for modulation.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Room {
    None,
    /// Harmonics may be pushed up to this many times their frequency.
    Spread(f32),
    /// Phase modulation by a sine: index per harmonic (radians) and the
    /// modulator's frequency over the pitch.
    Phase {
        index: f32,
        ratio: f32,
    },
}

impl WavetableOscillator {
    /// The first oscillator made builds the shared [`MinBlep`] tables:
    /// make it off the audio thread.
    pub fn new(table: Arc<Wavetable>) -> Self {
        Self {
            table,
            phase: 0.0,
            increment: 0.0,
            level: 0,
            position: 0.0,
            room: Room::None,
            warp: Warp::None,
            correct: true,
            edges: MinBlep::new(),
        }
    }

    /// Swaps the table. The old one is dropped here unless something else
    /// holds it: keep a clone off the audio thread.
    pub fn set_table(&mut self, table: Arc<Wavetable>) {
        self.table = table;
        self.choose_level();
    }

    pub fn table(&self) -> &Arc<Wavetable> {
        &self.table
    }

    /// Sets the pitch. Frequencies at or above Nyquist are clamped just below it.
    #[inline]
    pub fn set_frequency(&mut self, hz: f32, sample_rate: f64) {
        let sample_rate = sample_rate as f32;
        self.increment = (hz / sample_rate).clamp(0.0, 0.499);
        self.choose_level();
    }

    /// Leaves room for modulation that pushes harmonics up to `spread`
    /// times their own frequency (phase warps, sync, FM): only harmonics that
    /// stay under Nyquist even then are played. `1.0`, the default, plays
    /// every harmonic that fits the plain pitch.
    pub fn set_spread(&mut self, spread: f32) {
        self.room = if spread > 1.0 {
            Room::Spread(spread)
        } else {
            Room::None
        };
        self.choose_level();
    }

    /// Leaves room for phase modulation through
    /// [`next_sample_with_offset`](Self::next_sample_with_offset) by a sine
    /// of `depth` cycles at `ratio` times the pitch, so the modulation cannot
    /// fold back as aliases. Harmonic h gets a modulation index of
    /// x = 2π·h·`depth`, which spreads it into sidebands `ratio` × the pitch
    /// apart; only harmonics whose sidebands are under −60 dB by Nyquist
    /// (beyond x + 2·x^⅓ + 2 of them, a little past Carson's rule) are
    /// played. For other modulators, pass the depth and ratio of their
    /// strongest, highest component. `depth` 0 plays every harmonic that fits.
    ///
    /// Deep modulation of a high note can leave no harmonic that fits; the
    /// fundamental alone is played then, and oversampling is the remedy.
    pub fn set_phase_modulation(&mut self, depth: f32, ratio: f32) {
        let index = std::f32::consts::TAU * depth.abs();
        self.room = if index > 0.0 && ratio != 0.0 {
            Room::Phase {
                index,
                ratio: ratio.abs(),
            }
        } else {
            Room::None
        };
        self.choose_level();
    }

    /// Reshapes the phase the table is read at (see [`Warp`]). Leaves the
    /// room the warp needs above the played harmonics, on top of any from
    /// [`set_spread`](Self::set_spread) or
    /// [`set_phase_modulation`](Self::set_phase_modulation). Cheap enough to
    /// change per block; a changing sync ratio or bend should be set at
    /// least every 64 samples or so for smooth sweeps.
    pub fn set_warp(&mut self, warp: Warp) {
        self.warp = match warp {
            Warp::Bend(a) => Warp::Bend(a.clamp(-1.0, 1.0)),
            Warp::Sync(r) => Warp::Sync(r.clamp(1.0, 16.0)),
            w => w,
        };
        self.choose_level();
    }

    pub fn warp(&self) -> Warp {
        self.warp
    }

    fn choose_level(&mut self) {
        let inc = self.increment;
        let warp = match self.warp {
            Warp::None => 0,
            Warp::Bend(a) => self.table.richest(|h| {
                // exactly a phase modulation by a sine at the pitch
                let x = h as f32 * 0.95 * a.abs();
                (h as f32 + x + 2.0 * x.cbrt() + 2.0) * inc < 0.5
            }),
            Warp::Sync(r) => {
                let r = sync_ratio(r, inc);
                self.table.richest(|h| h as f32 * inc * r < EDGE_ROOM)
            }
            Warp::Mirror => self.table.richest(|h| h as f32 * inc * 2.0 < EDGE_ROOM),
        };
        self.level = warp.max(match self.room {
            Room::None => self.table.level_for(inc),
            Room::Spread(spread) => self.table.richest(|h| h as f32 * inc * spread < 0.5),
            Room::Phase { index, ratio } => self.table.richest(|h| {
                let x = h as f32 * index;
                (h as f32 + ratio * (x + 2.0 * x.cbrt() + 2.0)) * inc < 0.5
            }),
        });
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
        let phi = self.phase as f32;
        let dt = self.increment;
        let out = match self.warp {
            Warp::None => self.read(phi + offset),
            Warp::Bend(a) => {
                let psi =
                    phi - 0.95 * a / std::f32::consts::TAU * (std::f32::consts::TAU * phi).sin();
                self.read(psi + offset)
            }
            Warp::Sync(r) => self.read((phi * sync_ratio(r, dt)).fract() + offset),
            Warp::Mirror => self.read(
                if phi < 0.5 {
                    2.0 * phi
                } else {
                    2.0 - 2.0 * phi
                } + offset,
            ),
        } + self.edges.next_sample();
        let before = self.phase;
        self.phase += f64::from(dt);
        if self.correct && dt > 0.0 {
            self.edges_between(before, offset);
        }
        if self.phase >= 1.0 {
            self.phase -= 1.0;
        }
        out
    }

    /// Band-limits the edge the warp puts between the phases `before` and
    /// now, if there is one: sync's restart at the end of the cycle,
    /// mirror's turns at its middle and end.
    #[inline]
    fn edges_between(&mut self, before: f64, offset: f32) {
        let dt = self.increment;
        let crossed = |at: f64| before < at && self.phase >= at;
        let (edge, jumps) = match self.warp {
            Warp::Sync(r) if crossed(1.0) => {
                let r = sync_ratio(r, dt);
                // from the end of the last part-cycle back to the start,
                // the table running r × dt cycles per sample
                let (a, b) = (
                    self.derivatives(offset, r * dt),
                    self.derivatives(r.fract() + offset, r * dt),
                );
                (1.0, [a[0] - b[0], a[1] - b[1], a[2] - b[2], a[3] - b[3]])
            }
            Warp::Mirror => {
                // the direction turns: the odd derivatives flip sign
                let at = if crossed(0.5) {
                    0.5
                } else if crossed(1.0) {
                    1.0
                } else {
                    return;
                };
                let d = self.derivatives(offset, 2.0 * dt);
                let sign = if at == 0.5 { -2.0 } else { 2.0 };
                (at, [0.0, sign * d[1], 0.0, sign * d[3]])
            }
            _ => return,
        };
        let since = ((self.phase - edge) / f64::from(dt)) as f32;
        self.edges.add(since, jumps);
    }

    /// The table's value and first three derivatives at `phase`, in time
    /// samples for a read running `rate` cycles per sample: 4th-order
    /// central differences a fifth of a sample apart.
    #[inline]
    fn derivatives(&self, phase: f32, rate: f32) -> [f32; 4] {
        let h = 0.2;
        let e = h * rate;
        let f: [f32; 7] = std::array::from_fn(|i| self.read(phase + (i as f32 - 3.0) * e));
        [
            f[3],
            (f[1] - f[5] + 8.0 * (f[4] - f[2])) / (12.0 * h),
            (16.0 * (f[4] + f[2]) - 30.0 * f[3] - f[5] - f[1]) / (12.0 * h * h),
            (f[0] - f[6] + 8.0 * (f[5] - f[1]) + 13.0 * (f[2] - f[4])) / (8.0 * h * h * h),
        ]
    }

    /// The table at `phase`, blending the two nearest frames.
    #[inline]
    fn read(&self, phase: f32) -> f32 {
        let phase = phase.rem_euclid(1.0);
        let t = &self.table;
        if t.frames == 1 {
            t.read(self.level, 0, phase)
        } else {
            let x = self.position * (t.frames - 1) as f32;
            let f = (x as usize).min(t.frames - 2);
            let blend = x - f as f32;
            let a = t.read(self.level, f, phase);
            if blend == 0.0 {
                a
            } else {
                a + (t.read(self.level, f + 1, phase) - a) * blend
            }
        }
    }

    /// Fills `out`.
    pub fn render(&mut self, out: &mut [f32]) {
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
        data[..x.len() / 2]
            .iter()
            .map(|c| c.norm() * 2.0 / x.len() as f32)
            .collect()
    }

    /// Every note keeps harmonics up to within a third of an octave of
    /// Nyquist (an octave-spaced table drops to 14 kHz on some notes), and
    /// reads them accurately: the output against the exact sum of the
    /// harmonics it keeps, a saw from C1 to C8 at 48 kHz.
    #[test]
    fn every_note_keeps_the_top_octave_and_reads_it_accurately() {
        let amps: Vec<f32> = (1..=1023).map(|k| 1.0 / k as f32).collect();
        let table = Arc::new(Wavetable::from_harmonics(2048, &amps).unwrap());
        for note in 24..=108 {
            let hz = 440.0 * 2f32.powf((note as f32 - 69.0) / 12.0);
            let h = table.harmonics_at(hz / 48_000.0);
            let top = h as f32 * hz;
            assert!(
                top < 24_000.0,
                "note {note}: harmonic {h} at {top} Hz passes Nyquist"
            );
            assert!(
                top > 19_000.0 || h == 1023,
                "note {note}: only {top} Hz kept"
            );
            if note % 3 != 0 {
                continue;
            }
            let mut osc = WavetableOscillator::new(table.clone());
            osc.set_frequency(hz, 48_000.0);
            let (mut err, mut sig) = (0.0f64, 0.0f64);
            for i in 0..4000 {
                let ph = (f64::from(osc.increment) * i as f64).fract();
                let exact: f64 = (1..=h)
                    .map(|k| (std::f64::consts::TAU * k as f64 * ph).sin() / k as f64)
                    .sum();
                err += (f64::from(osc.next_sample()) - exact).powi(2);
                sig += exact * exact;
            }
            let db = 10.0 * (err / sig).log10();
            let limit = if note < 36 { -70.0 } else { -85.0 };
            assert!(db < limit, "note {note}: reads within {db:.1} dB");
        }
        // what that costs: a 2048-sample frame keeps ~218 KB of levels
        let floats: usize = table.levels.iter().map(|l| l.len + GUARD).sum();
        assert!(
            floats * 4 < 230 * 1024,
            "{} KB per frame",
            floats * 4 / 1024
        );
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
        osc.render(&mut out);
        let mag = spectrum(&out);
        let db = |m: f32| 20.0 * (m / mag[k]).log10();
        for h in 2..=4 {
            let expected = 20.0 * (1.0 / h as f32).log10(); // saw: 1/h
            assert!(
                (db(mag[h * k]) - expected).abs() < 0.2,
                "harmonic {h}: {} dB",
                db(mag[h * k])
            );
        }
        let worst = (0..n / 2)
            .filter(|b| b % k != 0)
            .map(|b| db(mag[b]))
            .fold(f32::MIN, f32::max);
        assert!(
            worst < -90.0,
            "everything else (aliases, interpolation) under -90 dB: {worst}"
        );
    }

    #[test]
    fn low_notes_keep_every_harmonic_and_frames_morph() {
        let table = Arc::new(Wavetable::classic(2048));
        assert_eq!(
            table.harmonics_at(20.0 / 48_000.0),
            1023,
            "a 20 Hz saw keeps every harmonic"
        );
        assert_eq!(
            table.harmonics_at(0.25),
            1,
            "at Nyquist/2 only the fundamental fits"
        );
        assert_eq!(
            table.harmonics_at(0.2),
            2,
            "below it, the second harmonic too"
        );
        assert_eq!(table.harmonics_at(0.1), 4, "and every count under 16");
        let mut osc = WavetableOscillator::new(table);
        osc.set_frequency(48_000.0 / 512.0, 48_000.0);
        let mut sine = [0.0; 512];
        osc.render(&mut sine);
        for (i, s) in sine.iter().enumerate() {
            assert!((s - (i as f32 / 512.0 * std::f32::consts::TAU).sin()).abs() < 1e-3);
        }
        // half way between sine and triangle: the average of the two
        osc.reset(0.0);
        osc.set_position(1.0 / 6.0);
        let mut half = [0.0; 512];
        osc.render(&mut half);
        osc.reset(0.0);
        osc.set_position(1.0 / 3.0);
        let mut tri = [0.0; 512];
        osc.render(&mut tri);
        for i in 0..512 {
            assert!((half[i] - (sine[i] + tri[i]) / 2.0).abs() < 1e-4);
        }
    }

    #[test]
    fn building_tables() {
        assert_eq!(
            Wavetable::from_frames::<Vec<f32>>(&[]).unwrap_err(),
            WavetableError::BadFrames
        );
        assert_eq!(
            Wavetable::from_frames(&[vec![0.0; 100]]).unwrap_err(),
            WavetableError::InvalidSize(100)
        );
        assert_eq!(
            Wavetable::from_frames(&[vec![0.0; 64], vec![0.0; 32]]).unwrap_err(),
            WavetableError::BadFrames
        );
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
        osc.render(&mut out);
        let peak = out.iter().fold(0.0f32, |m, s| m.max(s.abs()));
        assert!((peak - 1.0).abs() < 0.02, "only the fundamental: {peak}");
    }

    /// Aliases and the highest true component of a bin-centred saw at bin
    /// `k` of 4096, phase-modulated by a sine of `depth` cycles at its own
    /// pitch; `room` leaves room for it. Every true component lands on a
    /// multiple of `k`, aliases elsewhere.
    fn phase_modulated(k: usize, depth: f32, room: bool) -> (f32, f32) {
        let n = 4096;
        let mut osc = WavetableOscillator::new(Arc::new(Wavetable::classic(2048)));
        osc.set_position(2.0 / 3.0);
        osc.set_frequency(48_000.0 * k as f32 / n as f32, 48_000.0);
        if room {
            osc.set_phase_modulation(depth, 1.0);
        }
        let out: Vec<f32> = (0..n)
            .map(|i| {
                osc.next_sample_with_offset(
                    depth * (std::f32::consts::TAU * (k * i) as f32 / n as f32).sin(),
                )
            })
            .collect();
        let mag = spectrum(&out);
        let peak = mag.iter().cloned().fold(0.0f32, f32::max);
        let aliases = (0..n / 2)
            .filter(|b| b % k != 0)
            .map(|b| 20.0 * (mag[b] / peak).log10())
            .fold(f32::MIN, f32::max);
        let top = (1..n / 2 / k)
            .rev()
            .find(|h| mag[h * k] / peak > 1e-3)
            .unwrap_or(0)
            * k;
        (aliases, top as f32 * 48_000.0 / n as f32)
    }

    #[test]
    fn phase_modulation_room_keeps_aliases_out() {
        // a 2 kHz saw, lightly and moderately modulated
        for depth in [0.05, 0.25] {
            let (plain, _) = phase_modulated(171, depth, false);
            let (roomy, top) = phase_modulated(171, depth, true);
            assert!(
                plain > -40.0,
                "depth {depth}: without room the sidebands fold back ({plain:.1} dB)"
            );
            assert!(
                roomy < -90.0,
                "depth {depth}: with room, aliases at {roomy:.1} dB"
            );
            assert!(
                top > 15_000.0,
                "depth {depth}: and still content to {top} Hz"
            );
        }
        // a 500 Hz saw, a whole cycle deep
        let (plain, _) = phase_modulated(43, 1.0, false);
        let (roomy, top) = phase_modulated(43, 1.0, true);
        assert!(
            plain > -30.0 && roomy < -70.0,
            "deep: {plain:.1} → {roomy:.1} dB"
        );
        assert!(top > 8_000.0, "deep: content to {top} Hz");
        // no depth: the plain level
        let table = Arc::new(Wavetable::classic(2048));
        let mut osc = WavetableOscillator::new(table.clone());
        osc.set_frequency(440.0, 48_000.0);
        let plain = osc.level;
        osc.set_phase_modulation(0.0, 3.0);
        assert_eq!(osc.level, plain);
        // a spread: harmonics stay under Nyquist even pushed 3× higher
        osc.set_spread(3.0);
        let h = table.levels[osc.level].harmonics;
        assert!(
            h as f32 * 440.0 * 3.0 < 24_000.0 && h as f32 * 440.0 * 3.0 > 24_000.0 * 0.75,
            "{h} harmonics"
        );
        osc.set_spread(1.0);
        assert_eq!(osc.level, plain);
    }

    /// A RIFF/WAVE file holding just the given chunks.
    fn riff(chunks: &[(&[u8; 4], &[u8])]) -> Vec<u8> {
        let mut f = b"RIFF\0\0\0\0WAVE".to_vec();
        for (id, body) in chunks {
            f.extend_from_slice(*id);
            f.extend_from_slice(&(body.len() as u32).to_le_bytes());
            f.extend_from_slice(body);
            if body.len() % 2 == 1 {
                f.push(0);
            }
        }
        f
    }

    #[test]
    fn wavetable_files() {
        // the clm chunk, after an odd-sized chunk
        let file = riff(&[
            (b"LIST", b"abc"),
            (b"clm ", b"<!>1024 10000000 wavetable (www.xferrecords.com)"),
            (b"data", &[0; 4]),
        ]);
        assert_eq!(clm_frame_size(&file), Some(1024));
        assert_eq!(clm_frame_size(&riff(&[(b"data", &[0; 4])])), None);
        assert_eq!(
            clm_frame_size(&riff(&[(b"clm ", b"<!>3 x")])),
            None,
            "too small to be a frame"
        );
        assert_eq!(clm_frame_size(b"RIFF"), None);

        // the declared size, then 2048s, then one short cycle, then 2048 slices
        assert_eq!(
            Wavetable::from_file(&vec![0.0; 3 * 1024], Some(1024), 256)
                .unwrap()
                .frames(),
            3
        );
        assert_eq!(
            Wavetable::from_file(&vec![0.0; 3 * 2048], None, 256)
                .unwrap()
                .frames(),
            3
        );
        let one = Wavetable::from_file(&vec![0.0; 3000], None, 256).unwrap();
        assert_eq!((one.frames(), one.size()), (1, 4096));
        assert_eq!(
            Wavetable::from_file(&vec![0.0; 3 * 2048 + 5], None, 256)
                .unwrap()
                .frames(),
            3
        );
        assert_eq!(
            Wavetable::from_file(&[0.0; 8], None, 256).unwrap_err(),
            WavetableError::BadFrames
        );

        // thinned evenly, keeping the first and last frames: frame f is a sine of peak f + 1
        let ramp: Vec<f32> = (0..1000)
            .flat_map(|f| {
                (0..64)
                    .map(move |i| (f + 1) as f32 * (i as f32 / 64.0 * std::f32::consts::TAU).sin())
            })
            .collect();
        let thin = Arc::new(Wavetable::from_file(&ramp, Some(64), 10).unwrap());
        assert_eq!(thin.frames(), 10);
        let mut osc = WavetableOscillator::new(thin);
        osc.set_frequency(48_000.0 / 64.0, 48_000.0);
        osc.set_position(1.0);
        let peak = (0..64)
            .map(|_| osc.next_sample().abs())
            .fold(0.0f32, f32::max);
        assert!(
            (peak - 1000.0).abs() < 1.0,
            "the last frame is kept: {peak}"
        );

        // a 600-sample cycle with harmonics 1 and 7 plays them at their own levels
        let cycle: Vec<f32> = (0..600)
            .map(|i| {
                let t = i as f32 / 600.0 * std::f32::consts::TAU;
                t.sin() + 0.25 * (7.0 * t).cos()
            })
            .collect();
        let table = Arc::new(Wavetable::from_file(&cycle, None, 256).unwrap());
        assert_eq!(table.size(), 1024);
        let mut osc = WavetableOscillator::new(table);
        osc.set_frequency(48_000.0 / 512.0, 48_000.0);
        for i in 0..512 {
            let t = i as f32 / 512.0 * std::f32::consts::TAU;
            let want = t.sin() + 0.25 * (7.0 * t).cos();
            assert!((osc.next_sample() - want).abs() < 1e-4, "sample {i}");
        }
    }

    #[test]
    fn phase_offsets_modulate() {
        let mut osc = WavetableOscillator::new(Arc::new(Wavetable::classic(1024)));
        osc.set_frequency(0.0, 48_000.0);
        assert!(
            (osc.next_sample_with_offset(0.25) - 1.0).abs() < 1e-4,
            "a quarter cycle into a sine"
        );
        assert!(
            osc.next_sample_with_offset(-0.75) > 0.999,
            "wraps negative offsets"
        );
    }

    /// (worst alias, highest true harmonic in Hz) of a bin-centred note at
    /// bin `k` of 4096 through `warp`, at table `position`; `room` and
    /// `correct` switch the warp's room and edge correction.
    fn warped(warp: Warp, position: f32, k: usize, room: bool, correct: bool) -> (f32, f32) {
        let n = 4096;
        let mut osc = WavetableOscillator::new(Arc::new(Wavetable::classic(2048)));
        osc.set_position(position);
        osc.set_frequency(48_000.0 * k as f32 / n as f32, 48_000.0);
        osc.set_warp(warp);
        if !room {
            osc.level = osc.table.level_for(osc.increment);
        }
        osc.correct = correct;
        // a cycle's worth first: the edge at the very start has no edge
        // before it to correct
        let out: Vec<f32> = (0..2 * n).map(|_| osc.next_sample()).skip(n).collect();
        let mag = spectrum(&out);
        let peak = mag.iter().cloned().fold(0.0f32, f32::max);
        let aliases = (0..n / 2)
            .filter(|b| b % k != 0)
            .map(|b| 20.0 * (mag[b] / peak).log10())
            .fold(f32::MIN, f32::max);
        let top = (1..n / 2 / k)
            .rev()
            .find(|h| mag[h * k] / peak > 1e-3)
            .unwrap_or(0)
            * k;
        (aliases, top as f32 * 48_000.0 / n as f32)
    }

    #[test]
    fn bending_stays_alias_free() {
        for amount in [0.6, -1.0] {
            for k in [43, 171] {
                let (plain, _) = warped(Warp::Bend(amount), 2.0 / 3.0, k, false, true);
                let (roomy, top) = warped(Warp::Bend(amount), 2.0 / 3.0, k, true, true);
                assert!(
                    plain > -55.0,
                    "bend {amount} bin {k}: without room {plain:.1} dB"
                );
                assert!(
                    roomy < -90.0,
                    "bend {amount} bin {k}: aliases at {roomy:.1} dB"
                );
                assert!(top > 18_000.0, "bend {amount} bin {k}: content to {top} Hz");
            }
        }
        // no bend is no change
        let table = Arc::new(Wavetable::classic(2048));
        let (mut a, mut b) = (
            WavetableOscillator::new(table.clone()),
            WavetableOscillator::new(table),
        );
        for o in [&mut a, &mut b] {
            o.set_frequency(330.0, 48_000.0);
            o.set_position(0.5);
        }
        b.set_warp(Warp::Bend(0.0));
        assert!((0..1000).all(|_| a.next_sample() == b.next_sample()));
    }

    #[test]
    fn sync_and_mirror_edges_are_band_limited() {
        // (warp, table position, bin, worst alias allowed); each also 25 dB
        // better than with no room and no edge correction
        let (sine, square) = (0.0, 1.0);
        let saw = 2.0 / 3.0;
        let cases = [
            (Warp::Sync(2.3), sine, 43, -135.0),
            (Warp::Sync(2.3), saw, 43, -85.0),
            (Warp::Sync(2.9), saw, 43, -90.0),
            (Warp::Sync(5.3), saw, 43, -70.0),
            (Warp::Sync(11.7), saw, 43, -65.0),
            (Warp::Sync(2.3), sine, 171, -83.0),
            (Warp::Sync(2.3), saw, 171, -60.0),
            (Warp::Sync(2.9), saw, 171, -54.0),
            (Warp::Sync(5.3), saw, 171, -53.0),
            (Warp::Sync(2.3), square, 171, -58.0),
            (Warp::Sync(5.3), saw, 427, -37.0),
            (Warp::Mirror, sine, 43, -130.0),
            (Warp::Mirror, saw, 43, -72.0),
            (Warp::Mirror, sine, 171, -95.0),
            (Warp::Mirror, saw, 171, -60.0),
            (Warp::Mirror, square, 171, -59.0),
        ];
        for (warp, position, k, limit) in cases {
            let (plain, _) = warped(warp, position, k, false, false);
            let (fixed, top) = warped(warp, position, k, true, true);
            assert!(
                fixed < limit,
                "{warp:?} at {position} bin {k}: aliases {fixed:.1} dB"
            );
            assert!(
                fixed < plain - 25.0,
                "{warp:?} at {position} bin {k}: {plain:.1} → {fixed:.1} dB"
            );
            assert!(
                top > 14_000.0,
                "{warp:?} at {position} bin {k}: content to {top} Hz"
            );
        }
        // a sync ratio whose cycle would pass Nyquist is held below it
        assert_eq!(
            sync_ratio(16.0, 5000.0 / 48_000.0),
            EDGE_ROOM * 48_000.0 / 5000.0
        );
        assert_eq!(sync_ratio(3.0, 5000.0 / 48_000.0), 3.0);
        assert_eq!(sync_ratio(0.5, 0.01), 1.0);
    }

    #[test]
    fn warps_shape_the_wave() {
        let table = Arc::new(Wavetable::classic(2048));
        let n = 48_000 / 100;
        // sync ×2 of a saw is the saw an octave up (an integer ratio makes no
        // edge)
        let mut synced = WavetableOscillator::new(table.clone());
        synced.set_position(2.0 / 3.0);
        synced.set_frequency(100.0, 48_000.0);
        synced.set_warp(Warp::Sync(2.0));
        let mut octave = WavetableOscillator::new(table.clone());
        octave.set_position(2.0 / 3.0);
        octave.set_frequency(200.0, 48_000.0);
        // with the harmonics sync keeps: to a third of the sample rate
        octave.set_spread(0.5 / EDGE_ROOM);
        let err = (0..n)
            .map(|_| (synced.next_sample() - octave.next_sample()).abs())
            .fold(0.0f32, f32::max);
        assert!(err < 1e-3, "sync ×2 vs octave: {err}");
        // a mirrored sine: a cycle forwards at twice the speed, then
        // backwards, sin 4πφ then −sin 4πφ (checked away from the two
        // corners and the 64 samples after them, where the edge correction
        // rounds them)
        let mut mirrored = WavetableOscillator::new(table);
        mirrored.set_frequency(100.0, 48_000.0);
        mirrored.set_warp(Warp::Mirror);
        let mut worst = 0.0f32;
        for i in 0..n {
            let phi = i as f64 / n as f64;
            let y = mirrored.next_sample();
            let want =
                (2.0 * std::f64::consts::TAU * phi).sin() * if phi < 0.5 { 1.0 } else { -1.0 };
            let corner = (phi * n as f64 % (n as f64 / 2.0))
                .min(n as f64 / 2.0 - phi * n as f64 % (n as f64 / 2.0));
            if corner > 3.0 && (i % (n / 2)) > crate::minblep::LEN {
                worst = worst.max((y - want as f32).abs());
            }
        }
        assert!(worst < 1e-3, "mirrored sine: {worst}");
    }
}
