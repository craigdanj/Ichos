//! Zero-latency partitioned FFT convolution.
//!
//! [`Convolver`] convolves one input with one or more impulse responses (IRs),
//! for convolution reverbs, cabinet simulation and long linear filters. See
//! [`crate::fx::ConvolutionReverb`] for a ready-made stereo reverb on top of it.
//!
//! # How it works
//!
//! The IR is split into pieces that get longer the further into the IR they are:
//!
//! * the first `head` taps (64 by default) run as a direct FIR filter, so the
//!   output has no latency;
//! * after that come stages of uniformly partitioned overlap-save convolution,
//!   each with blocks eight times longer than the last (`head`, `8·head`,
//!   `64·head`, … up to 32768), so a long IR costs few operations per sample;
//! * each stage starts at least two of its blocks into the IR, so the output of
//!   a block isn't needed until a whole block after its input is complete. The
//!   stage spreads that block's work (forward FFT, the multiply-adds of each
//!   partition, inverse FFT) evenly over that time, in `head`-sized steps. Big
//!   blocks never land in one audio callback, so the CPU load stays flat.
//!
//! All memory is allocated by [`Convolver::new`]; processing never allocates,
//! locks or blocks, and gives the same result whatever the host block size.

use crate::Complex32;
use realfft::{ComplexToReal, RealFftPlanner, RealToComplex};
use std::fmt;
use std::sync::Arc;

/// The direct-FIR head length used by [`Convolver::new`].
pub const DEFAULT_HEAD: usize = 64;
/// Each stage's block is this many times the previous stage's.
const GROWTH: usize = 8;
/// The longest block (its FFT is twice this).
const MAX_BLOCK: usize = 32768;

/// Why a [`Convolver`] couldn't be built.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum ConvolverError {
    /// No impulse responses were given.
    NoImpulse,
    /// The head isn't a power of two in `16..=1024`.
    InvalidHead(usize),
}

impl fmt::Display for ConvolverError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NoImpulse => f.write_str("no impulse response given"),
            Self::InvalidHead(n) => {
                write!(f, "convolver head {n} is not a power of two in 16..=1024")
            }
        }
    }
}

impl std::error::Error for ConvolverError {}

/// One uniformly partitioned stage: IR taps `offset .. offset + parts·block`.
struct Stage {
    block: usize,
    offset: usize,
    parts: usize,
    /// `block + 1` spectrum bins (real FFT of `2·block`).
    bins: usize,
    /// `head`-sized steps a block's work is spread over.
    ticks: usize,
    fwd: Arc<dyn RealToComplex<f32>>,
    inv: Arc<dyn ComplexToReal<f32>>,
    /// IR spectra, `[output][part][bin]`, scaled by `1/(2·block)`.
    h_re: Vec<f32>,
    h_im: Vec<f32>,
    /// Input spectra, a ring of `parts` slots of `bins`.
    x_re: Vec<f32>,
    x_im: Vec<f32>,
    newest: usize,
    /// Per-output sums of the partition products, `[output][bin]`.
    acc_re: Vec<f32>,
    acc_im: Vec<f32>,
    time: Vec<f32>,
    spec: Vec<Complex32>,
    scratch: Vec<Complex32>,
    /// The input block whose output this period computes.
    period_block: u64,
}

impl Stage {
    /// Work units per block: a forward FFT, one per partition, an inverse FFT.
    fn units(&self) -> usize {
        self.parts + 2
    }
}

/// Splits taps `head..len` into stages: `(block, offset, parts)`.
fn layout(len: usize, head: usize) -> Vec<(usize, usize, usize)> {
    let mut stages = Vec::new();
    let (mut block, mut offset) = (head, head);
    while offset < len {
        let needed = (len - offset).div_ceil(block);
        let next = block * GROWTH;
        // the next stage can start once its blocks have a block of slack: at 2·next
        let parts = if next <= MAX_BLOCK {
            needed.min((2 * next - offset) / block)
        } else {
            needed
        };
        stages.push((block, offset, parts));
        offset += parts * block;
        block = next;
    }
    stages
}

/// Convolves one input with one or more impulse responses, with zero latency.
pub struct Convolver {
    head: usize,
    /// FIR taps actually used (`min(head, len)`).
    head_len: usize,
    outputs: usize,
    len: usize,
    /// Head taps, reversed, `[output][head_len]`.
    fir: Vec<f32>,
    /// The last `head_len - 1` inputs, then the current `head` block.
    fir_buf: Vec<f32>,
    /// Recent input, a power-of-two ring.
    hist: Vec<f32>,
    /// Stage outputs waiting to be played, `[output][ring]`, power-of-two rings.
    ring: Vec<f32>,
    ring_len: usize,
    stages: Vec<Stage>,
    /// Samples processed.
    pos: u64,
    /// Samples into the current `head` block.
    fill: usize,
}

impl fmt::Debug for Convolver {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Convolver")
            .field("len", &self.len)
            .field("outputs", &self.outputs)
            .field("head", &self.head)
            .field(
                "stages",
                &self
                    .stages
                    .iter()
                    .map(|s| (s.block, s.offset, s.parts))
                    .collect::<Vec<_>>(),
            )
            .finish()
    }
}

impl Convolver {
    /// One input convolved with each of `irs`, giving one output per IR.
    /// Allocates and transforms the IRs: call off the audio thread.
    pub fn new<I: AsRef<[f32]>>(irs: &[I]) -> Result<Self, ConvolverError> {
        Self::with_head(irs, DEFAULT_HEAD)
    }

    /// Like [`new`](Self::new) with a different direct-FIR head: shorter heads
    /// do less work per sample but more FFTs (`16..=1024`, a power of two).
    pub fn with_head<I: AsRef<[f32]>>(irs: &[I], head: usize) -> Result<Self, ConvolverError> {
        if irs.is_empty() {
            return Err(ConvolverError::NoImpulse);
        }
        if !head.is_power_of_two() || !(16..=1024).contains(&head) {
            return Err(ConvolverError::InvalidHead(head));
        }
        let outputs = irs.len();
        let len = irs.iter().map(|h| h.as_ref().len()).max().unwrap_or(0);
        let head_len = head.min(len);
        let tap = |o: usize, i: usize| irs[o].as_ref().get(i).copied().unwrap_or(0.0);

        let mut fir = vec![0.0; outputs * head_len];
        for o in 0..outputs {
            for k in 0..head_len {
                fir[o * head_len + k] = tap(o, head_len - 1 - k);
            }
        }

        let mut planner = RealFftPlanner::<f32>::new();
        let mut stages = Vec::new();
        let (mut max_block, mut max_reach) = (head, 2 * head);
        for (block, offset, parts) in layout(len, head) {
            let fwd = planner.plan_fft_forward(2 * block);
            let inv = planner.plan_fft_inverse(2 * block);
            let bins = block + 1;
            let scratch_len = fwd.get_scratch_len().max(inv.get_scratch_len());
            let mut stage = Stage {
                block,
                offset,
                parts,
                bins,
                ticks: ((offset - block) / head + 1).min(block / head),
                fwd,
                inv,
                h_re: vec![0.0; outputs * parts * bins],
                h_im: vec![0.0; outputs * parts * bins],
                x_re: vec![0.0; parts * bins],
                x_im: vec![0.0; parts * bins],
                newest: 0,
                acc_re: vec![0.0; outputs * bins],
                acc_im: vec![0.0; outputs * bins],
                time: vec![0.0; 2 * block],
                spec: vec![Complex32::default(); bins],
                scratch: vec![Complex32::default(); scratch_len],
                period_block: 0,
            };
            let scale = 1.0 / (2 * block) as f32;
            for o in 0..outputs {
                for p in 0..parts {
                    let start = offset + p * block;
                    for (k, t) in stage.time.iter_mut().enumerate() {
                        *t = if k < block {
                            tap(o, start + k) * scale
                        } else {
                            0.0
                        };
                    }
                    let _ = stage.fwd.process_with_scratch(
                        &mut stage.time,
                        &mut stage.spec,
                        &mut stage.scratch,
                    );
                    let at = (o * parts + p) * bins;
                    for (k, c) in stage.spec.iter().enumerate() {
                        stage.h_re[at + k] = c.re;
                        stage.h_im[at + k] = c.im;
                    }
                }
            }
            max_block = max_block.max(block);
            max_reach = max_reach.max(offset + block + head);
            stages.push(stage);
        }
        let ring_len = max_reach.next_power_of_two();
        Ok(Self {
            head,
            head_len,
            outputs,
            len,
            fir,
            fir_buf: vec![0.0; head_len.saturating_sub(1) + head],
            hist: vec![0.0; (2 * max_block).next_power_of_two()],
            ring: vec![0.0; outputs * ring_len],
            ring_len,
            stages,
            pos: 0,
            fill: 0,
        })
    }

    /// The longest impulse response, in samples.
    pub fn len(&self) -> usize {
        self.len
    }

    pub fn is_empty(&self) -> bool {
        self.len == 0
    }

    /// How many outputs (one per impulse response).
    pub fn outputs(&self) -> usize {
        self.outputs
    }

    /// Always 0: the first output sample already carries the IR's first tap.
    pub fn latency(&self) -> usize {
        0
    }

    /// Clears all history, as if no input had been processed.
    pub fn reset(&mut self) {
        self.fir_buf.fill(0.0);
        self.hist.fill(0.0);
        self.ring.fill(0.0);
        for s in &mut self.stages {
            s.x_re.fill(0.0);
            s.x_im.fill(0.0);
            s.acc_re.fill(0.0);
            s.acc_im.fill(0.0);
            s.newest = 0;
            s.period_block = 0;
        }
        self.pos = 0;
        self.fill = 0;
    }

    /// Convolves `input` into `outputs` (one per IR), replacing their contents.
    /// Processes `min` of all the lengths.
    pub fn process<O: AsMut<[f32]>>(&mut self, input: &[f32], outputs: &mut [O]) {
        for o in outputs.iter_mut() {
            o.as_mut().fill(0.0);
        }
        self.process_add(input, outputs);
    }

    /// Like [`process`](Self::process), but adds to `outputs`.
    pub fn process_add<O: AsMut<[f32]>>(&mut self, input: &[f32], outputs: &mut [O]) {
        let count = outputs.len().min(self.outputs);
        let frames = outputs[..count]
            .iter_mut()
            .map(|o| o.as_mut().len())
            .fold(input.len(), usize::min);
        let (hl, head) = (self.head_len, self.head);
        let hist_mask = self.hist.len() - 1;
        let ring_mask = self.ring_len - 1;
        let mut n = 0;
        while n < frames {
            let take = (head - self.fill).min(frames - n);
            let base = hl.saturating_sub(1) + self.fill;
            for k in 0..take {
                let x = input[n + k];
                if hl > 0 {
                    self.fir_buf[base + k] = x;
                }
                self.hist[(self.pos as usize + k) & hist_mask] = x;
            }
            for (o, out) in outputs[..count].iter_mut().enumerate() {
                let out = &mut out.as_mut()[n..n + take];
                let taps = &self.fir[o * hl..(o + 1) * hl];
                let ring = &mut self.ring[o * self.ring_len..(o + 1) * self.ring_len];
                for (k, y) in out.iter_mut().enumerate() {
                    let r = (self.pos as usize + k) & ring_mask;
                    let w = &self.fir_buf[self.fill + k..self.fill + k + hl];
                    *y += dot(taps, w) + ring[r];
                    ring[r] = 0.0;
                }
            }
            // outputs this convolver has but the caller didn't ask for still consume their ring
            for o in count..self.outputs {
                let ring = &mut self.ring[o * self.ring_len..(o + 1) * self.ring_len];
                for k in 0..take {
                    ring[(self.pos as usize + k) & ring_mask] = 0.0;
                }
            }
            self.pos += take as u64;
            self.fill += take;
            n += take;
            if self.fill == head {
                self.fill = 0;
                if hl > 1 {
                    self.fir_buf.copy_within(head..head + hl - 1, 0);
                }
                self.tick();
            }
        }
    }

    /// Runs this `head` step's share of every stage's work.
    fn tick(&mut self) {
        let pos = self.pos;
        let hist_mask = self.hist.len() - 1;
        for s in &mut self.stages {
            let block = s.block as u64;
            let t = ((pos % block) / self.head as u64) as usize;
            if t == 0 {
                s.period_block = pos / block - 1;
            }
            if t >= s.ticks {
                continue;
            }
            let units = s.units();
            let (start, end) = (
                (t * units).div_ceil(s.ticks),
                ((t + 1) * units).div_ceil(s.ticks),
            );
            for unit in start..end {
                if unit == 0 {
                    // the last two blocks of input, transformed into the newest slot
                    // (before the second block, part of that is the ring's initial zeros)
                    let from = (pos as usize).wrapping_sub(2 * s.block);
                    for (k, v) in s.time.iter_mut().enumerate() {
                        *v = self.hist[from.wrapping_add(k) & hist_mask];
                    }
                    let _ = s
                        .fwd
                        .process_with_scratch(&mut s.time, &mut s.spec, &mut s.scratch);
                    s.newest = (s.newest + 1) % s.parts;
                    let at = s.newest * s.bins;
                    for (k, c) in s.spec.iter().enumerate() {
                        s.x_re[at + k] = c.re;
                        s.x_im[at + k] = c.im;
                    }
                } else if unit <= s.parts {
                    let p = unit - 1;
                    let slot = (s.newest + s.parts - p) % s.parts;
                    let x = slot * s.bins..(slot + 1) * s.bins;
                    for o in 0..self.outputs {
                        let h = (o * s.parts + p) * s.bins..(o * s.parts + p + 1) * s.bins;
                        let a = o * s.bins..(o + 1) * s.bins;
                        complex_mac(
                            &mut s.acc_re[a.clone()],
                            &mut s.acc_im[a],
                            &s.x_re[x.clone()],
                            &s.x_im[x.clone()],
                            &s.h_re[h.clone()],
                            &s.h_im[h],
                        );
                    }
                } else {
                    let at = (s.period_block * block) as usize + s.offset;
                    for o in 0..self.outputs {
                        let a = o * s.bins..(o + 1) * s.bins;
                        for (k, c) in s.spec.iter_mut().enumerate() {
                            *c = Complex32::new(s.acc_re[a.start + k], s.acc_im[a.start + k]);
                        }
                        s.spec[0].im = 0.0;
                        s.spec[s.bins - 1].im = 0.0;
                        s.acc_re[a.clone()].fill(0.0);
                        s.acc_im[a].fill(0.0);
                        let _ =
                            s.inv
                                .process_with_scratch(&mut s.spec, &mut s.time, &mut s.scratch);
                        let ring = &mut self.ring[o * self.ring_len..(o + 1) * self.ring_len];
                        let mask = self.ring_len - 1;
                        for (j, v) in s.time[s.block..].iter().enumerate() {
                            ring[(at + j) & mask] += *v;
                        }
                    }
                }
            }
        }
    }
}

/// `Σ a[i]·b[i]`, in eight lanes so it vectorizes.
#[inline]
fn dot(a: &[f32], b: &[f32]) -> f32 {
    let mut lanes = [0.0f32; 8];
    let (a8, b8) = (a.chunks_exact(8), b.chunks_exact(8));
    let (ra, rb) = (a8.remainder(), b8.remainder());
    for (x, y) in a8.zip(b8) {
        for l in 0..8 {
            lanes[l] += x[l] * y[l];
        }
    }
    let mut sum: f32 = lanes.iter().sum();
    for (x, y) in ra.iter().zip(rb) {
        sum += x * y;
    }
    sum
}

/// `acc += x·h` over split real/imaginary arrays (vectorizes).
#[inline]
fn complex_mac(
    acc_re: &mut [f32],
    acc_im: &mut [f32],
    x_re: &[f32],
    x_im: &[f32],
    h_re: &[f32],
    h_im: &[f32],
) {
    let n = acc_re.len();
    let (acc_im, x_re, x_im, h_re, h_im) = (
        &mut acc_im[..n],
        &x_re[..n],
        &x_im[..n],
        &h_re[..n],
        &h_im[..n],
    );
    for k in 0..n {
        acc_re[k] += x_re[k] * h_re[k] - x_im[k] * h_im[k];
        acc_im[k] += x_re[k] * h_im[k] + x_im[k] * h_re[k];
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A deterministic noise source in -1..1.
    fn noise(n: usize, seed: u32) -> Vec<f32> {
        let mut s = seed.wrapping_mul(2_654_435_761).max(1);
        (0..n)
            .map(|_| {
                s ^= s << 13;
                s ^= s >> 17;
                s ^= s << 5;
                s as f32 / u32::MAX as f32 * 2.0 - 1.0
            })
            .collect()
    }

    fn direct(x: &[f32], h: &[f32]) -> Vec<f32> {
        (0..x.len())
            .map(|n| {
                (0..h.len().min(n + 1))
                    .map(|k| x[n - k] as f64 * h[k] as f64)
                    .sum::<f64>() as f32
            })
            .collect()
    }

    /// Runs `x` through in blocks cycling through `blocks`.
    fn run(c: &mut Convolver, x: &[f32], blocks: &[usize]) -> Vec<Vec<f32>> {
        let mut out = vec![vec![0.0; x.len()]; c.outputs()];
        let (mut at, mut i) = (0, 0);
        while at < x.len() {
            let n = blocks[i % blocks.len()].min(x.len() - at);
            let mut chunk: Vec<&mut [f32]> = out.iter_mut().map(|o| &mut o[at..at + n]).collect();
            c.process(&x[at..at + n], &mut chunk);
            at += n;
            i += 1;
        }
        out
    }

    fn max_error(a: &[f32], b: &[f32]) -> f32 {
        a.iter()
            .zip(b)
            .map(|(x, y)| (x - y).abs())
            .fold(0.0, f32::max)
    }

    #[test]
    fn layout_starts_each_stage_two_blocks_in_and_covers_the_ir() {
        for len in [0, 10, 64, 65, 1000, 1024, 1025, 9000, 70_000, 500_000] {
            let stages = layout(len, 64);
            let mut end = 64;
            for (i, &(block, offset, parts)) in stages.iter().enumerate() {
                assert_eq!(offset, end, "stages are contiguous");
                assert!(parts > 0);
                if i > 0 {
                    assert!(offset >= 2 * block, "stage {i} of len {len} has slack");
                }
                end = offset + parts * block;
            }
            assert!(end >= len);
            assert!(
                end < len.max(64) + stages.last().map_or(64, |s| s.0),
                "no wasted partitions"
            );
        }
        // 64 → 512 → 4096 → 32768, switching as early as the slack allows
        let blocks: Vec<usize> = layout(500_000, 64).iter().map(|s| s.0).collect();
        assert_eq!(blocks, vec![64, 512, 4096, 32768]);
    }

    #[test]
    fn matches_direct_convolution_for_any_block_size() {
        let x = noise(40_000, 1);
        for (len, seed) in [
            (1, 2),
            (50, 3),
            (64, 4),
            (65, 5),
            (1500, 6),
            (9000, 7),
            (20_000, 8),
        ] {
            let h: Vec<f32> = noise(len, seed)
                .iter()
                .enumerate()
                .map(|(i, v)| v * (-(i as f32) / 3000.0).exp())
                .collect();
            let want = direct(&x, &h);
            let peak = want.iter().fold(0.0f32, |m, v| m.max(v.abs()));
            for blocks in [&[64][..], &[1], &[7, 300, 1], &[1024], &[333, 4096]] {
                let mut c = Convolver::new(&[&h]).unwrap();
                let got = run(&mut c, &x, blocks);
                let err = max_error(&got[0], &want);
                assert!(
                    err < 2e-5 * peak.max(1.0),
                    "len {len}, blocks {blocks:?}: error {err}"
                );
            }
        }
    }

    #[test]
    fn has_no_latency() {
        let h = noise(3000, 9);
        let mut c = Convolver::new(&[&h]).unwrap();
        let mut x = vec![0.0; 4000];
        x[0] = 1.0;
        let out = run(&mut c, &x, &[128]);
        assert!(max_error(&out[0][..3000], &h) < 1e-5);
        assert!(out[0][3000..].iter().all(|v| v.abs() < 1e-5));
    }

    #[test]
    fn several_irs_share_one_input() {
        let x = noise(12_000, 10);
        let (a, b) = (noise(5000, 11), noise(700, 12));
        let mut c = Convolver::with_head(&[&a, &b], 32).unwrap();
        let out = run(&mut c, &x, &[100]);
        assert!(max_error(&out[0], &direct(&x, &a)) < 1e-4);
        assert!(max_error(&out[1], &direct(&x, &b)) < 1e-4);
    }

    #[test]
    fn reset_forgets_the_past() {
        let h = noise(5000, 13);
        let x = noise(8000, 14);
        let mut c = Convolver::new(&[&h]).unwrap();
        let first = run(&mut c, &x, &[256]);
        c.reset();
        let second = run(&mut c, &x, &[256]);
        assert_eq!(first, second);
    }

    #[test]
    fn work_is_spread_across_steps() {
        // a 10 s IR at 48 kHz: every stage after the first (which has no slack,
        // and only small blocks) spreads its units evenly over its whole period
        let h = vec![0.001; 480_000];
        let c = Convolver::new(&[&h]).unwrap();
        assert_eq!(c.stages.len(), 4);
        for s in &c.stages[1..] {
            assert_eq!(
                s.ticks,
                s.block / c.head,
                "block {} uses its whole period",
                s.block
            );
            let counts: Vec<usize> = (0..s.ticks)
                .map(|t| {
                    ((t + 1) * s.units()).div_ceil(s.ticks) - (t * s.units()).div_ceil(s.ticks)
                })
                .collect();
            assert_eq!(counts.iter().sum::<usize>(), s.units());
            assert!(
                *counts.iter().max().unwrap() <= s.units().div_ceil(s.ticks),
                "block {}",
                s.block
            );
        }
    }

    #[test]
    fn rejects_bad_setups() {
        let none: [&[f32]; 0] = [];
        assert_eq!(
            Convolver::new(&none).unwrap_err(),
            ConvolverError::NoImpulse
        );
        assert_eq!(
            Convolver::with_head(&[[1.0]], 100).unwrap_err(),
            ConvolverError::InvalidHead(100)
        );
        // an empty IR is silence
        let mut c = Convolver::new(&[&[] as &[f32]]).unwrap();
        let mut out = [vec![1.0; 10]];
        c.process(&[1.0; 10], &mut out);
        assert_eq!(out[0], vec![0.0; 10]);
    }
}
