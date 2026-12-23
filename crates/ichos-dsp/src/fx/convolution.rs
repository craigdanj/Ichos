//! A convolution reverb: real spaces (or any IR) applied to mono or stereo audio.

use super::{OutOfRange, in_ranges};
use crate::Smoother;
use crate::convolution::{Convolver, ConvolverError};
use std::fmt;

/// Frames processed per inner step (the size of the wet scratch buffers).
const CHUNK: usize = 256;
/// How long a newly loaded impulse takes to fade in over the old one.
const SWAP_MS: f32 = 60.0;

/// Why an [`Impulse`] or a [`CabinetIr`](super::CabinetIr) couldn't be built.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum ImpulseError {
    /// The IR has a channel count other than 1 (mono), 2 (stereo) or 4 (true stereo).
    IrChannels(usize),
    /// Audio channels other than 1 or 2.
    Channels(usize),
    /// IR channels of different lengths.
    UnevenChannels,
    /// A cabinet IR with no samples in it.
    Empty,
    Convolver(ConvolverError),
}

impl fmt::Display for ImpulseError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::IrChannels(n) => {
                write!(f, "an impulse response needs 1, 2 or 4 channels, not {n}")
            }
            Self::Channels(n) => write!(f, "convolution reverb works on 1 or 2 channels, not {n}"),
            Self::UnevenChannels => f.write_str("impulse response channels have different lengths"),
            Self::Empty => f.write_str("the impulse response has no audio in it"),
            Self::Convolver(e) => e.fmt(f),
        }
    }
}

impl std::error::Error for ImpulseError {}

impl From<ConvolverError> for ImpulseError {
    fn from(e: ConvolverError) -> Self {
        Self::Convolver(e)
    }
}

/// Where one convolver's outputs go.
#[derive(Debug, Clone, Copy)]
enum Route {
    /// Its only output goes to this channel.
    One(usize),
    /// Output 0 to the left, 1 to the right.
    Both,
}

/// An impulse response prepared for [`ConvolutionReverb`]: transformed and
/// routed for a channel count. Build it off the audio thread (it allocates and
/// runs FFTs), then hand it to [`ConvolutionReverb::new`] or
/// [`ConvolutionReverb::load`].
#[derive(Debug)]
pub struct Impulse {
    channels: usize,
    /// (input channel, convolver, where its outputs go)
    engines: Vec<(usize, Convolver, Route)>,
    len: usize,
}

impl Impulse {
    /// Prepares `ir` (planar, at the sample rate it will run at) for audio with
    /// `channels` channels (1 or 2), scaled to unit energy so different IRs
    /// play at similar loudness.
    ///
    /// `ir` may be:
    /// * 1 channel: the same response on every channel;
    /// * 2 channels: left to left, right to right;
    /// * 4 channels, true stereo, in the order L→L, L→R, R→L, R→R.
    ///
    /// Mono audio hears the IR's left and right outputs averaged.
    pub fn new<C: AsRef<[f32]>>(ir: &[C], channels: usize) -> Result<Self, ImpulseError> {
        Self::with_gain(ir, channels, None)
    }

    /// Like [`new`](Self::new), with the IR used as-is (`gain` 1) or scaled by
    /// `gain`, instead of normalized.
    pub fn unnormalized<C: AsRef<[f32]>>(
        ir: &[C],
        channels: usize,
        gain: f32,
    ) -> Result<Self, ImpulseError> {
        Self::with_gain(ir, channels, Some(gain))
    }

    fn with_gain<C: AsRef<[f32]>>(
        ir: &[C],
        channels: usize,
        gain: Option<f32>,
    ) -> Result<Self, ImpulseError> {
        let ir: Vec<&[f32]> = ir.iter().map(AsRef::as_ref).collect();
        if !matches!(ir.len(), 1 | 2 | 4) {
            return Err(ImpulseError::IrChannels(ir.len()));
        }
        if !matches!(channels, 1 | 2) {
            return Err(ImpulseError::Channels(channels));
        }
        let len = ir[0].len();
        if ir.iter().any(|c| c.len() != len) {
            return Err(ImpulseError::UnevenChannels);
        }
        let sum = |a: &[f32], b: &[f32], scale: f32| -> Vec<f32> {
            a.iter().zip(b).map(|(x, y)| (x + y) * scale).collect()
        };
        // (input channel, IRs, route)
        let mut plan: Vec<(usize, Vec<Vec<f32>>, Route)> = match (channels, ir.len()) {
            (1, 1) => vec![(0, vec![ir[0].to_vec()], Route::One(0))],
            (1, 2) => vec![(0, vec![sum(ir[0], ir[1], 0.5)], Route::One(0))],
            // mono in feeds both inputs: L = LL + RL, R = LR + RR, then averaged
            (1, _) => {
                let (l, r) = (sum(ir[0], ir[2], 1.0), sum(ir[1], ir[3], 1.0));
                vec![(0, vec![sum(&l, &r, 0.5)], Route::One(0))]
            }
            (_, 1) => vec![
                (0, vec![ir[0].to_vec()], Route::One(0)),
                (1, vec![ir[0].to_vec()], Route::One(1)),
            ],
            (_, 2) => vec![
                (0, vec![ir[0].to_vec()], Route::One(0)),
                (1, vec![ir[1].to_vec()], Route::One(1)),
            ],
            _ => vec![
                (0, vec![ir[0].to_vec(), ir[1].to_vec()], Route::Both),
                (1, vec![ir[2].to_vec(), ir[3].to_vec()], Route::Both),
            ],
        };
        let gain = gain.unwrap_or_else(|| {
            // unit energy per output channel: white noise in, the same level out
            let energy: f64 = plan
                .iter()
                .flat_map(|(_, irs, _)| irs)
                .flat_map(|h| h.iter())
                .map(|&v| v as f64 * v as f64)
                .sum::<f64>()
                / channels as f64;
            if energy > 0.0 {
                (1.0 / energy.sqrt()) as f32
            } else {
                1.0
            }
        });
        if gain != 1.0 {
            for v in plan
                .iter_mut()
                .flat_map(|(_, irs, _)| irs)
                .flat_map(|h| h.iter_mut())
            {
                *v *= gain;
            }
        }
        let engines = plan
            .into_iter()
            .map(|(input, irs, route)| Ok((input, Convolver::new(&irs)?, route)))
            .collect::<Result<_, ConvolverError>>()?;
        Ok(Self {
            channels,
            engines,
            len,
        })
    }

    /// The channel count it was prepared for.
    pub fn channels(&self) -> usize {
        self.channels
    }

    /// Length in samples.
    pub fn len(&self) -> usize {
        self.len
    }

    pub fn is_empty(&self) -> bool {
        self.len == 0
    }

    fn reset(&mut self) {
        for (_, c, _) in &mut self.engines {
            c.reset();
        }
    }

    /// Convolves `frames` of `input` into `wet` (replacing it).
    fn render(&mut self, input: &[&[f32]], wet: &mut [Vec<f32>; 2], frames: usize) {
        for w in wet.iter_mut() {
            w[..frames].fill(0.0);
        }
        for (ch, conv, route) in &mut self.engines {
            let x = &input[*ch][..frames];
            match *route {
                Route::One(o) => conv.process_add(x, &mut [&mut wet[o][..frames]]),
                Route::Both => {
                    let (l, r) = wet.split_at_mut(1);
                    conv.process_add(x, &mut [&mut l[0][..frames], &mut r[0][..frames]]);
                }
            }
        }
    }
}

/// Convolution reverb with zero latency, a wet/dry mix, and click-free
/// impulse changes.
///
/// ```
/// use ichos_dsp::fx::{ConvolutionReverb, Impulse};
/// // a short decaying noise burst as the "room"
/// let ir: Vec<f32> = (0..4800).map(|i| ((i * 7919 % 97) as f32 / 48.0 - 1.0) * (-(i as f32) / 800.0).exp()).collect();
/// let mut reverb = ConvolutionReverb::new(Impulse::new(&[&ir], 2).unwrap(), 48_000.0);
/// reverb.set(0.3).unwrap();
/// let (mut l, mut r) = (vec![0.0f32; 512], vec![0.0f32; 512]);
/// l[0] = 1.0;
/// reverb.process(&mut [&mut l[..], &mut r[..]]);
/// ```
///
/// To change the IR while playing, build the new [`Impulse`] on another thread,
/// send it to the audio thread (a lock-free queue such as `rtrb`), call
/// [`load`](Self::load), and send what [`take_retired`](Self::take_retired)
/// returns back to be dropped, so the audio thread never frees memory.
#[derive(Debug)]
pub struct ConvolutionReverb {
    current: Impulse,
    /// The impulse fading out after a [`load`](Self::load).
    fading: Option<Impulse>,
    /// A faded-out impulse waiting for [`take_retired`](Self::take_retired).
    retired: Option<Impulse>,
    fade_pos: usize,
    fade_len: usize,
    mix: Smoother,
    /// The mix last asked for (where `reset` jumps to).
    mix_target: f32,
    wet: [Vec<f32>; 2],
    old_wet: [Vec<f32>; 2],
}

impl ConvolutionReverb {
    /// A reverb playing `impulse`, mix 0.5. Allocates: call off the audio thread.
    pub fn new(impulse: Impulse, sample_rate: f64) -> Self {
        let sample_rate = sample_rate as f32;
        let mut mix = Smoother::new(30.0);
        mix.set_sample_rate(sample_rate as f64);
        mix.reset(0.5);
        Self {
            current: impulse,
            fading: None,
            retired: None,
            fade_pos: 0,
            fade_len: ((SWAP_MS * 0.001 * sample_rate) as usize).max(1),
            mix,
            mix_target: 0.5,
            wet: [vec![0.0; CHUNK], vec![0.0; CHUNK]],
            old_wet: [vec![0.0; CHUNK], vec![0.0; CHUNK]],
        }
    }

    /// Wet/dry mix `0..=1` (0 = dry only, 1 = reverb only), smoothed.
    pub fn set(&mut self, mix: f32) -> Result<(), OutOfRange> {
        in_ranges(&[mix], &[(0.0, 1.0)])?;
        self.mix.set_target(mix);
        self.mix_target = mix;
        Ok(())
    }

    /// The channel count it processes.
    pub fn channels(&self) -> usize {
        self.current.channels
    }

    /// Always 0.
    pub fn latency(&self) -> usize {
        0
    }

    /// Crossfades to `next` over 60 ms. Real-time safe. Gives `next` back if
    /// it was prepared for another channel count, or if the previous change
    /// is still fading or hasn't been collected with
    /// [`take_retired`](Self::take_retired); try again later.
    pub fn load(&mut self, next: Impulse) -> Result<(), Impulse> {
        if next.channels != self.current.channels || self.fading.is_some() || self.retired.is_some()
        {
            return Err(next);
        }
        let old = std::mem::replace(&mut self.current, next);
        self.current.reset();
        self.fading = Some(old);
        self.fade_pos = 0;
        Ok(())
    }

    /// The impulse a finished crossfade let go of, for dropping off the audio thread.
    pub fn take_retired(&mut self) -> Option<Impulse> {
        self.retired.take()
    }

    /// Clears the reverb tail, finishes any crossfade, and jumps to the mix
    /// last [`set`](Self::set) instead of gliding there.
    pub fn reset(&mut self) {
        self.current.reset();
        if let Some(old) = self.fading.take() {
            self.retired = Some(old);
        }
        self.mix.reset(self.mix_target);
    }

    /// Processes planar channel slices in place: one or two, as prepared.
    pub fn process<C: AsMut<[f32]>>(&mut self, channels: &mut [C]) {
        let count = channels.len().min(self.current.channels);
        if count == 0 {
            return;
        }
        let frames = channels[..count]
            .iter_mut()
            .map(|c| c.as_mut().len())
            .min()
            .unwrap_or(0);
        let mut at = 0;
        while at < frames {
            let n = CHUNK.min(frames - at);
            {
                let input: [&[f32]; 2] = match channels {
                    [l] => [&l.as_mut()[at..at + n], &[]],
                    [l, r, ..] => [&l.as_mut()[at..at + n], &r.as_mut()[at..at + n]],
                    [] => unreachable!(),
                };
                // a mono-routed impulse never reads input[1]; stereo ones need count == 2
                let input = &input[..count.max(1)];
                let input: [&[f32]; 2] = [input[0], input.get(1).copied().unwrap_or(input[0])];
                self.current.render(&input, &mut self.wet, n);
                if let Some(old) = &mut self.fading {
                    old.render(&input, &mut self.old_wet, n);
                }
            }
            for i in 0..n {
                let mix = self.mix.next_sample();
                let (new_g, old_g) = if self.fading.is_some() {
                    // equal power: the two tails are uncorrelated
                    let t = ((self.fade_pos + i) as f32 / self.fade_len as f32).min(1.0);
                    let a = t * std::f32::consts::FRAC_PI_2;
                    (a.sin(), a.cos())
                } else {
                    (1.0, 0.0)
                };
                for (c, ch) in channels[..count].iter_mut().enumerate() {
                    let x = &mut ch.as_mut()[at + i];
                    let wet = self.wet[c][i] * new_g + self.old_wet[c][i] * old_g;
                    *x = *x * (1.0 - mix) + wet * mix;
                }
            }
            if self.fading.is_some() {
                self.fade_pos += n;
                if self.fade_pos >= self.fade_len {
                    self.retired = self.fading.take();
                }
            }
            at += n;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn decaying_noise(n: usize, seed: u32, tau: f32) -> Vec<f32> {
        let mut s = seed.wrapping_mul(2_654_435_761).max(1);
        (0..n)
            .map(|i| {
                s ^= s << 13;
                s ^= s >> 17;
                s ^= s << 5;
                (s as f32 / u32::MAX as f32 * 2.0 - 1.0) * (-(i as f32) / tau).exp()
            })
            .collect()
    }

    fn rms(x: &[f32]) -> f32 {
        (x.iter().map(|v| v * v).sum::<f32>() / x.len() as f32).sqrt()
    }

    #[test]
    fn routes_stereo_and_true_stereo_impulses() {
        let ll: Vec<f32> = vec![1.0, 0.0, 0.0, 0.0];
        let lr: Vec<f32> = vec![0.0, 0.5, 0.0, 0.0];
        let rl: Vec<f32> = vec![0.0, 0.0, 0.25, 0.0];
        let rr: Vec<f32> = vec![0.0, 0.0, 0.0, 2.0];
        let mut rev = ConvolutionReverb::new(
            Impulse::unnormalized(&[&ll, &lr, &rl, &rr], 2, 1.0).unwrap(),
            48_000.0,
        );
        rev.mix.reset(1.0);
        let (mut l, mut r) = (vec![0.0f32; 8], vec![0.0f32; 8]);
        l[0] = 1.0;
        r[0] = 1.0;
        rev.process(&mut [&mut l[..], &mut r[..]]);
        // L out = LL·L + RL·R, R out = LR·L + RR·R
        assert_eq!(l, vec![1.0, 0.0, 0.25, 0.0, 0.0, 0.0, 0.0, 0.0]);
        assert_eq!(r, vec![0.0, 0.5, 0.0, 2.0, 0.0, 0.0, 0.0, 0.0]);

        let mut rev = ConvolutionReverb::new(
            Impulse::unnormalized(&[&ll, &rr], 2, 1.0).unwrap(),
            48_000.0,
        );
        rev.mix.reset(1.0);
        let (mut l, mut r) = (vec![0.0f32; 4], vec![0.0f32; 4]);
        l[0] = 1.0;
        r[0] = 1.0;
        rev.process(&mut [&mut l[..], &mut r[..]]);
        assert_eq!((l[0], r[3]), (1.0, 2.0));

        // mono audio, true-stereo IR: L and R outputs averaged
        let mut rev = ConvolutionReverb::new(
            Impulse::unnormalized(&[&ll, &lr, &rl, &rr], 1, 1.0).unwrap(),
            48_000.0,
        );
        rev.mix.reset(1.0);
        let mut m = vec![1.0f32, 0.0, 0.0, 0.0];
        rev.process(&mut [&mut m[..]]);
        assert_eq!(m, vec![0.5, 0.25, 0.125, 1.0]);
    }

    #[test]
    fn normalized_impulses_keep_noise_at_its_level() {
        for (ir_channels, scale) in [(1, 0.01), (2, 5.0), (4, 1.0)] {
            let ir: Vec<Vec<f32>> = (0..ir_channels)
                .map(|c| {
                    decaying_noise(20_000, c + 1, 4000.0)
                        .iter()
                        .map(|v| v * scale)
                        .collect()
                })
                .collect();
            let mut rev = ConvolutionReverb::new(Impulse::new(&ir, 2).unwrap(), 48_000.0);
            rev.mix.reset(1.0);
            let (mut l, mut r) = (
                decaying_noise(96_000, 50, f32::INFINITY),
                decaying_noise(96_000, 51, f32::INFINITY),
            );
            let level = rms(&l);
            rev.process(&mut [&mut l[..], &mut r[..]]);
            for out in [&l, &r] {
                let ratio = rms(&out[40_000..]) / level;
                assert!(
                    (0.8..1.25).contains(&ratio),
                    "{ir_channels}-channel IR: level ×{ratio}"
                );
            }
        }
    }

    #[test]
    fn load_crossfades_without_a_click_and_retires_the_old_impulse() {
        let sr = 48_000.0;
        let a = decaying_noise(24_000, 1, 6000.0);
        let b = decaying_noise(24_000, 2, 6000.0);
        let mut rev = ConvolutionReverb::new(Impulse::new(&[&a], 1).unwrap(), sr);
        rev.mix.reset(1.0);
        let mut x = decaying_noise(48_000, 3, f32::INFINITY);
        let mut first = x[..24_000].to_vec();
        rev.process(&mut [&mut first[..]]);
        assert!(
            rev.load(Impulse::new(&[&b], 2).unwrap()).is_err(),
            "wrong channel count"
        );
        rev.load(Impulse::new(&[&b], 1).unwrap()).unwrap();
        assert!(
            rev.load(Impulse::new(&[&b], 1).unwrap()).is_err(),
            "busy fading"
        );
        let rest = &mut x[24_000..];
        rev.process(&mut [&mut *rest]);
        assert!(rev.take_retired().is_some());
        assert!(rev.take_retired().is_none());
        // no jump at the switch: the sample-to-sample change stays like the signal's own
        let joined: Vec<f32> = first.iter().chain(rest.iter()).copied().collect();
        let step = |s: &[f32]| {
            s.windows(2)
                .map(|w| (w[1] - w[0]).abs())
                .fold(0.0, f32::max)
        };
        let around = step(&joined[23_990..24_010]);
        let typical = step(&joined[20_000..23_990]);
        assert!(
            around <= typical * 1.2,
            "step {around} at the switch vs {typical}"
        );
    }

    #[test]
    fn mix_zero_is_dry_and_rejects_bad_settings() {
        let ir = decaying_noise(1000, 4, 200.0);
        let mut rev = ConvolutionReverb::new(Impulse::new(&[&ir], 2).unwrap(), 48_000.0);
        rev.mix.reset(0.0);
        let (mut l, mut r) = (decaying_noise(500, 5, 1e9), decaying_noise(500, 6, 1e9));
        let (l0, r0) = (l.clone(), r.clone());
        rev.process(&mut [&mut l[..], &mut r[..]]);
        assert_eq!((l, r), (l0, r0));
        assert!(rev.set(1.5).is_err());
        assert!(Impulse::new(&[&ir, &ir, &ir], 2).is_err());
        assert!(Impulse::new(&[&ir], 3).is_err());
        assert!(Impulse::new(&[&ir[..10], &ir[..]], 2).is_err());
    }
}
