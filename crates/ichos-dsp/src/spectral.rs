//! Streaming short-time Fourier analysis and resynthesis.
//!
//! [`Spectral`] cuts the input into overlapping windowed frames, hands each
//! frame's spectrum to your closure, and overlap-adds the results back into
//! audio. It is the base for spectral effects: freeze, blur, gating,
//! denoising, cross-synthesis, phase vocoding.
//!
//! Frames are windowed going in and coming out (weighted overlap-add). The
//! synthesis window is the analysis window divided by the overlapped sum of
//! its squares, so with the spectrum untouched the output is the input
//! delayed by [`latency`](Spectral::latency), exactly (measured error
//! −132 dB, the 32-bit floor), at any overlap from 2 up. That choice is also the
//! least-squares best resynthesis when the spectrum is changed.
//!
//! Processing is sample-accurate whatever the block size, and nothing
//! allocates after construction.
//!
//! ```
//! use ichos_dsp::spectral::Spectral;
//!
//! // remove everything above bin 100 (about 2.3 kHz at 48 kHz)
//! let mut sp = Spectral::new(2048, 4).unwrap();
//! let mut buf = vec![0.0f32; 512];
//! sp.process_block(&mut buf, |bins| {
//!     for b in &mut bins[100..] {
//!         *b = Default::default();
//!     }
//! });
//! ```

use std::fmt;
use std::sync::Arc;

use realfft::{ComplexToReal, RealFftPlanner, RealToComplex};

use crate::fft::{Complex32, FftError};

/// Streaming STFT analysis, processing and overlap-add resynthesis.
pub struct Spectral {
    size: usize,
    hop: usize,
    analysis: Vec<f32>,
    synthesis: Vec<f32>,
    fwd: Arc<dyn RealToComplex<f32>>,
    inv: Arc<dyn ComplexToReal<f32>>,
    time: Vec<f32>,
    spectrum: Vec<Complex32>,
    scratch: Vec<Complex32>,
    /// the last `size` input samples
    input: Vec<f32>,
    /// overlap-add accumulator, `size` long; its first `hop` are complete
    output: Vec<f32>,
    /// samples into the current hop
    fill: usize,
    frames: u64,
}

impl fmt::Debug for Spectral {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Spectral")
            .field("size", &self.size)
            .field("hop", &self.hop)
            .finish()
    }
}

impl Spectral {
    /// Frames of `size` samples (a power of two, 16 to 32768), `overlap`
    /// frames covering each sample (2 to 32, dividing `size`): the hop is
    /// `size / overlap`. 4 suits most effects; 8 suits pitch shifting.
    /// Allocates; call off the audio thread.
    pub fn new(size: usize, overlap: usize) -> Result<Self, FftError> {
        if !size.is_power_of_two()
            || !(16..=32768).contains(&size)
            || !(2..=32).contains(&overlap)
            || size % overlap != 0
        {
            return Err(FftError::InvalidSize(size));
        }
        let hop = size / overlap;
        // periodic Hann
        let analysis: Vec<f32> = (0..size)
            .map(|i| (0.5 - 0.5 * (std::f64::consts::TAU * i as f64 / size as f64).cos()) as f32)
            .collect();
        // divide by the overlapped sum of squares: exact reconstruction
        let synthesis: Vec<f32> = (0..size)
            .map(|i| {
                let sum: f64 = (0..overlap)
                    .map(|k| f64::from(analysis[(i + k * hop) % size]).powi(2))
                    .sum();
                (f64::from(analysis[i]) / sum / size as f64) as f32
            })
            .collect();
        let mut planner = RealFftPlanner::<f32>::new();
        let fwd = planner.plan_fft_forward(size);
        let inv = planner.plan_fft_inverse(size);
        let scratch = vec![Complex32::default(); fwd.get_scratch_len().max(inv.get_scratch_len())];
        Ok(Self {
            size,
            hop,
            analysis,
            synthesis,
            time: vec![0.0; size],
            spectrum: vec![Complex32::default(); size / 2 + 1],
            scratch,
            fwd,
            inv,
            input: vec![0.0; size],
            output: vec![0.0; size],
            fill: 0,
            frames: 0,
        })
    }

    /// Frame length in samples.
    pub fn size(&self) -> usize {
        self.size
    }

    /// Samples between frames.
    pub fn hop(&self) -> usize {
        self.hop
    }

    /// Bins handed to the closure: `size / 2 + 1`, from DC to Nyquist.
    pub fn bins(&self) -> usize {
        self.size / 2 + 1
    }

    /// The delay from input to output, in samples: one frame, `size`
    /// (a sample is finished once the last frame covering it is added).
    pub fn latency(&self) -> usize {
        self.size
    }

    /// Frames processed since construction or [`reset`](Self::reset).
    pub fn frames(&self) -> u64 {
        self.frames
    }

    /// Clears the input and output (the next frame starts from silence).
    pub fn reset(&mut self) {
        self.input.fill(0.0);
        self.output.fill(0.0);
        self.fill = 0;
        self.frames = 0;
    }

    /// Runs `buf` through in place. `f` gets each frame's spectrum
    /// (`bins()` values, unscaled) to change as it likes; the DC and Nyquist
    /// bins are made real again afterwards.
    pub fn process_block(&mut self, buf: &mut [f32], mut f: impl FnMut(&mut [Complex32])) {
        let offset = self.size - self.hop;
        for s in buf {
            self.input[offset + self.fill] = *s;
            *s = self.output[self.fill];
            self.fill += 1;
            if self.fill == self.hop {
                self.fill = 0;
                self.frame(&mut f);
            }
        }
    }

    fn frame(&mut self, f: &mut impl FnMut(&mut [Complex32])) {
        for ((t, x), w) in self.time.iter_mut().zip(&self.input).zip(&self.analysis) {
            *t = x * w;
        }
        // lengths match by construction, so these cannot fail
        let _ =
            self.fwd
                .process_with_scratch(&mut self.time, &mut self.spectrum, &mut self.scratch);
        f(&mut self.spectrum);
        let last = self.spectrum.len() - 1;
        self.spectrum[0].im = 0.0;
        self.spectrum[last].im = 0.0;
        let _ =
            self.inv
                .process_with_scratch(&mut self.spectrum, &mut self.time, &mut self.scratch);
        // the completed hop has been read out: shift, then add this frame
        self.output.copy_within(self.hop.., 0);
        let tail = self.size - self.hop;
        self.output[tail..].fill(0.0);
        for ((o, t), w) in self.output.iter_mut().zip(&self.time).zip(&self.synthesis) {
            *o += t * w;
        }
        self.input.copy_within(self.hop.., 0);
        self.frames += 1;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn signal(n: usize) -> Vec<f32> {
        let mut seed = 9u32;
        (0..n)
            .map(|i| {
                seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
                0.5 * (i as f32 * 0.01).sin()
                    + 0.3 * ((seed >> 8) as f32 / (1u32 << 24) as f32 - 0.5)
            })
            .collect()
    }

    #[test]
    fn untouched_spectra_reconstruct_exactly() {
        for (size, overlap) in [(64, 2), (512, 4), (2048, 8), (1024, 32)] {
            let mut sp = Spectral::new(size, overlap).unwrap();
            let x = signal(20_000);
            let mut y = x.clone();
            sp.process_block(&mut y, |_| {});
            let lat = sp.latency();
            let err = x[..x.len() - lat]
                .iter()
                .zip(&y[lat..])
                .map(|(a, b)| (a - b).abs())
                .fold(0.0f32, f32::max);
            assert!(
                20.0 * err.log10() < -120.0,
                "{size}/{overlap}: error {err:e}"
            );
            // the first `latency` samples are silence
            assert!(y[..lat].iter().all(|s| s.abs() < 1e-6));
        }
    }

    #[test]
    fn block_size_does_not_matter() {
        let x = signal(10_000);
        let mut a = x.clone();
        Spectral::new(1024, 4)
            .unwrap()
            .process_block(&mut a, |b| b[3] *= 2.0);
        let mut b = x;
        let mut sp = Spectral::new(1024, 4).unwrap();
        let mut start = 0;
        for n in [1, 7, 300, 1, 1024, 2048].iter().cycle() {
            if start >= b.len() {
                break;
            }
            let end = (start + n).min(b.len());
            sp.process_block(&mut b[start..end], |b| b[3] *= 2.0);
            start = end;
        }
        assert_eq!(a, b);
    }

    #[test]
    fn zeroed_bins_are_removed() {
        // 1 kHz passes, 6 kHz is removed by zeroing bins from 3 kHz up
        let mut sp = Spectral::new(2048, 4).unwrap();
        let cut = 3000 * 2048 / 48_000;
        let tone = |hz: f32, sp: &mut Spectral| {
            sp.reset();
            let w = std::f64::consts::TAU * f64::from(hz) / 48_000.0;
            let mut buf: Vec<f32> = (0..48_000).map(|i| (w * i as f64).sin() as f32).collect();
            sp.process_block(&mut buf, |b| {
                b[cut..].iter_mut().for_each(|c| *c = Complex32::default())
            });
            let tail = &buf[24_000..];
            20.0 * ((tail.iter().map(|s| s * s).sum::<f32>() / tail.len() as f32).sqrt()
                * std::f32::consts::SQRT_2)
                .log10()
        };
        assert!(tone(1000.0, &mut sp).abs() < 0.01);
        assert!(tone(6000.0, &mut sp) < -100.0, "{}", tone(6000.0, &mut sp));
    }

    #[test]
    fn rejects_bad_sizes() {
        assert!(Spectral::new(1000, 4).is_err());
        assert!(Spectral::new(1024, 3).is_err());
        assert!(Spectral::new(1024, 1).is_err());
        assert!(Spectral::new(64, 64).is_err());
    }
}
