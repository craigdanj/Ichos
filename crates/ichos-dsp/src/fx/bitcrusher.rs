use super::{MAX_FX_CHANNELS, OutOfRange, flush, for_each_frame, in_ranges};
use crate::{MinBlep, Smoother};

/// A bitcrusher: fewer bits and a lower sample rate, as in early samplers and
/// games.
///
/// Fewer bits round the sound to a few levels, which adds a grit that follows
/// it and lets quiet parts drop out. A lower rate holds each sample until the
/// next, which adds metallic tones around multiples of that rate.
///
/// The low rate can be any frequency, not only the host's divided by a whole
/// number: every step falls exactly where it's due between two of the host's
/// samples, with its edge band-limited. So it glides evenly as you turn the
/// knob, and sounds the same in a 44.1 kHz project as in a 96 kHz one.
///
/// ```
/// use ichos_dsp::Bitcrusher;
///
/// let mut crusher = Bitcrusher::new(8.0, 11_025.0, 1.0)?; // 8 bits at 11 kHz
/// crusher.prepare(48_000.0, 2);
/// let (mut left, mut right) = (vec![0.1f32; 512], vec![0.1f32; 512]);
/// crusher.process(&mut [&mut left, &mut right]);
/// # Ok::<(), ichos_dsp::fx::OutOfRange>(())
/// ```
#[derive(Debug, Clone)]
pub struct Bitcrusher {
    sr: f32,
    channels: Vec<Held>,
    /// How far it is to the next step, `0..1`.
    phase: f32,
    bits: f32,
    rate: f32,
    mix: f32,
    s_bits: Smoother,
    s_rate: Smoother,
    s_mix: Smoother,
}

#[derive(Debug, Clone)]
struct Held {
    value: f32,
    /// The input a sample ago.
    before: f32,
    edges: MinBlep,
}

impl Default for Bitcrusher {
    fn default() -> Self {
        Self {
            sr: 48_000.0,
            channels: Vec::new(),
            phase: 0.0,
            bits: 8.0,
            rate: 11_025.0,
            mix: 1.0,
            s_bits: Smoother::new(20.0),
            s_rate: Smoother::new(20.0),
            s_mix: Smoother::new(20.0),
        }
    }
}

/// Rounds to `levels` steps per unit. Silence stays silent.
#[inline]
fn round_to(x: f32, levels: f32) -> f32 {
    (x * levels).round() / levels
}

impl Bitcrusher {
    /// Bits `1..=24` (fractions work too), sample rate `100..=192000` Hz, mix
    /// `0..=1`.
    pub fn new(bits: f32, rate_hz: f32, mix: f32) -> Result<Self, OutOfRange> {
        let mut b = Self::default();
        b.set(bits, rate_hz, mix)?;
        Ok(b)
    }

    /// Bits `1..=24` (fractions work too), sample rate `100..=192000` Hz, mix
    /// `0..=1`. Smoothed. A rate at or above the host's leaves only the bits.
    pub fn set(&mut self, bits: f32, rate_hz: f32, mix: f32) -> Result<(), OutOfRange> {
        in_ranges(
            &[bits, rate_hz, mix],
            &[(1.0, 24.0), (100.0, 192_000.0), (0.0, 1.0)],
        )?;
        self.bits = bits;
        self.rate = rate_hz;
        self.mix = mix;
        Ok(())
    }

    /// Allocates. Call off the audio thread.
    pub fn prepare(&mut self, sample_rate: f64, channels: usize) {
        self.sr = sample_rate as f32;
        let held = Held {
            value: 0.0,
            before: 0.0,
            edges: MinBlep::new(),
        };
        self.channels = vec![held; channels.min(MAX_FX_CHANNELS)];
        for s in [&mut self.s_bits, &mut self.s_rate, &mut self.s_mix] {
            s.set_sample_rate(sample_rate);
        }
        self.reset();
    }

    /// Goes back to silence and jumps the settings to their targets.
    pub fn reset(&mut self) {
        for held in &mut self.channels {
            held.value = 0.0;
            held.before = 0.0;
            held.edges.reset();
        }
        self.phase = 0.0;
        self.s_bits.reset(self.bits);
        self.s_rate.reset(self.rate);
        self.s_mix.reset(self.mix);
    }

    /// Processes one frame in place. Channels past the prepared count pass through.
    #[inline]
    pub fn process_frame(&mut self, frame: &mut [f32]) {
        self.s_bits.set_target(self.bits);
        self.s_rate.set_target(self.rate);
        self.s_mix.set_target(self.mix);
        let levels = (self.s_bits.next_sample() - 1.0).exp2();
        let step = self.s_rate.next_sample() / self.sr;
        let mix = self.s_mix.next_sample();
        // how long before this sample the last step was due, if it's since the
        // sample before
        let mut since = None;
        if step >= 1.0 {
            self.phase = 0.0;
        } else {
            self.phase += step;
            if self.phase >= 1.0 {
                self.phase -= 1.0;
                since = Some((self.phase / step).min(1.0));
            }
        }
        for (x, held) in frame.iter_mut().zip(&mut self.channels) {
            let now = flush(*x);
            if step >= 1.0 {
                held.value = round_to(now, levels);
            } else if let Some(since) = since {
                let then = now + (held.before - now) * since;
                let value = round_to(then, levels);
                held.edges.add(since, [value - held.value, 0.0, 0.0, 0.0]);
                held.value = value;
            }
            held.before = now;
            let wet = held.value + held.edges.next_sample();
            *x = *x * (1.0 - mix) + wet * mix;
        }
    }

    /// Processes planar channel slices in place.
    pub fn process<C: AsMut<[f32]>>(&mut self, channels: &mut [C]) {
        for_each_frame(channels, |f| self.process_frame(f));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fx::{amplitude_at, noise, sine};

    fn crush(input: &[f32], bits: f32, rate: f32) -> Vec<f32> {
        let mut b = Bitcrusher::new(bits, rate, 1.0).unwrap();
        b.prepare(48_000.0, 1);
        let mut x = input.to_vec();
        b.process(&mut [&mut x[..]]);
        x
    }

    #[test]
    fn bits_are_levels_and_silence_stays_silent() {
        let x = crush(&noise(4_800, 1), 3.0, 192_000.0);
        assert!(x.iter().all(|v| (v * 4.0).fract() == 0.0 && v.abs() <= 1.0));
        assert!(x.contains(&0.25) && x.contains(&-0.75));
        // quieter than half a level: gone
        assert!(
            crush(&sine(4_800, 440.0, 0.12), 3.0, 192_000.0)
                .iter()
                .all(|v| *v == 0.0)
        );
        // and 24 bits at the full rate is the sound itself
        let input = sine(4_800, 440.0, 0.9);
        let x = crush(&input, 24.0, 192_000.0);
        assert!(x.iter().zip(&input).all(|(a, b)| (a - b).abs() < 1e-6));
    }

    #[test]
    fn a_low_rate_adds_its_own_tones_and_no_others() {
        // held at 7.1 kHz, a 1 kHz tone gets copies 1 kHz either side of every
        // multiple of 7.1, each quieter by sin(πf/r) / (πf/r)
        let x = crush(&sine(96_000, 1_000.0, 1.0), 24.0, 7_100.0);
        let x = &x[48_000..];
        let held = |hz: f32| {
            let a = std::f32::consts::PI * hz / 7_100.0;
            (a.sin() / a).abs()
        };
        for hz in [1_000.0, 6_100.0, 8_100.0, 13_200.0, 15_200.0] {
            let (is, should) = (amplitude_at(x, hz), held(hz));
            assert!((is / should - 1.0).abs() < 0.03, "{hz}: {is}, not {should}");
        }
        // without care, the copies past 24 kHz would fold to these
        for copy in [27_400.0, 29_400.0, 34_500.0, 36_500.0] {
            let folded = 48_000.0 - copy;
            let is = amplitude_at(x, folded);
            assert!(is < 1e-3 && is < held(copy) * 0.05, "{folded}: {is}");
        }
    }

    #[test]
    fn frames_match_blocks_and_nothing_sticks() {
        let mut input = noise(9_600, 1);
        input[77] = f32::NAN;
        let mut a = Bitcrusher::new(6.5, 3_000.0, 1.0).unwrap();
        let mut b = a.clone();
        a.prepare(44_100.0, 2);
        b.prepare(44_100.0, 2);
        let (mut l, mut r) = (input.clone(), input.clone());
        a.process(&mut [&mut l[..], &mut r[..]]);
        for (i, x) in input.iter().enumerate() {
            let mut f = [*x, *x];
            b.process_frame(&mut f);
            assert!(i == 77 || f == [l[i], r[i]]);
        }
        assert!(l[78..].iter().all(|v| v.abs() < 2.5));
        // back up to the full rate, the last edges fade out
        a.set(24.0, 192_000.0, 1.0).unwrap();
        let mut quiet = [0.0f32; 4_800];
        a.process(&mut [&mut quiet[..]]);
        assert!(quiet[2_000..].iter().all(|v| *v == 0.0));
        assert!(a.set(0.5, 8_000.0, 1.0).is_err());
    }
}
