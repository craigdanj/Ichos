use super::{MAX_FX_CHANNELS, OutOfRange, flush, for_each_frame, in_ranges};
use crate::{Oscillator, Oversampler, Phase, Smoother, Waveform};

/// Multiplying two sounds at most doubles their highest frequency.
const FACTOR: usize = 2;

/// A ring modulator: the sound multiplied by a steady tone, the carrier.
///
/// Every frequency in the sound is replaced by two, the carrier's above it and
/// below it, which are rarely in tune with each other: bells, robots, broken
/// radios. Mixed half with the dry sound it's amplitude modulation, which keeps
/// the original pitch, and with a carrier under 20 Hz it's a tremolo.
///
/// It works at twice the sample rate, so the new high frequencies don't fold
/// back into others anyone can hear. That takes [`latency`](Self::latency) samples, the dry part
/// included.
///
/// ```
/// use ichos_dsp::RingModulator;
///
/// let mut ring = RingModulator::new(440.0, 1.0)?;
/// ring.prepare(48_000.0, 2);
/// let (mut left, mut right) = (vec![0.1f32; 512], vec![0.1f32; 512]);
/// ring.process(&mut [&mut left, &mut right]);
/// # Ok::<(), ichos_dsp::fx::OutOfRange>(())
/// ```
#[derive(Debug, Clone)]
pub struct RingModulator {
    sample_rate: f64,
    over: Vec<Oversampler>,
    carrier: Oscillator,
    frequency: f32,
    mix: f32,
    s_frequency: Smoother,
    s_mix: Smoother,
}

impl Default for RingModulator {
    fn default() -> Self {
        Self {
            sample_rate: 48_000.0,
            over: Vec::new(),
            carrier: Oscillator::new(Waveform::Sine),
            frequency: 440.0,
            mix: 1.0,
            s_frequency: Smoother::new(20.0),
            s_mix: Smoother::new(20.0),
        }
    }
}

impl RingModulator {
    /// The carrier's frequency, `0.1..=10000` Hz, and mix `0..=1`.
    pub fn new(frequency_hz: f32, mix: f32) -> Result<Self, OutOfRange> {
        let mut r = Self::default();
        r.set(frequency_hz, mix)?;
        Ok(r)
    }

    /// The carrier's frequency, `0.1..=10000` Hz, and mix `0..=1`. Smoothed.
    /// To play the carrier from the keyboard, use `note_to_hz`.
    pub fn set(&mut self, frequency_hz: f32, mix: f32) -> Result<(), OutOfRange> {
        in_ranges(&[frequency_hz, mix], &[(0.1, 10_000.0), (0.0, 1.0)])?;
        self.frequency = frequency_hz;
        self.mix = mix;
        Ok(())
    }

    /// The carrier's wave (default sine). The others have more harmonics, each
    /// of which adds two more copies of the sound.
    pub fn set_carrier(&mut self, waveform: Waveform) {
        self.carrier.waveform = waveform;
    }

    /// The delay in samples: report it to the host.
    pub fn latency(&self) -> usize {
        self.over.first().map_or(0, Oversampler::latency)
    }

    /// Allocates the filters. Call off the audio thread.
    pub fn prepare(&mut self, sample_rate: f64, channels: usize) {
        self.sample_rate = sample_rate;
        self.over =
            vec![Oversampler::new(FACTOR, FACTOR, Phase::Linear); channels.min(MAX_FX_CHANNELS)];
        self.s_frequency.set_sample_rate(sample_rate);
        self.s_mix.set_sample_rate(sample_rate);
        self.reset();
    }

    /// Clears the filters, restarts the carrier and jumps the settings to their
    /// targets.
    pub fn reset(&mut self) {
        self.over.iter_mut().for_each(Oversampler::reset);
        self.carrier.reset(0.0);
        self.s_frequency.reset(self.frequency);
        self.s_mix.reset(self.mix);
    }

    /// Processes one frame in place. Channels past the prepared count pass through.
    #[inline]
    pub fn process_frame(&mut self, frame: &mut [f32]) {
        self.s_frequency.set_target(self.frequency);
        self.s_mix.set_target(self.mix);
        let mix = self.s_mix.next_sample();
        self.carrier.set_frequency(
            self.s_frequency.next_sample(),
            self.sample_rate * FACTOR as f64,
        );
        // the same carrier on every channel keeps the stereo image
        let gains: [f32; FACTOR] =
            std::array::from_fn(|_| 1.0 - mix + mix * self.carrier.next_sample());
        for (x, over) in frame.iter_mut().zip(&mut self.over) {
            let mut gains = gains.iter();
            *x = over.process(flush(*x), |s| s * gains.next().unwrap_or(&1.0));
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

    /// A tone of 1 through the ring modulator, once settled.
    fn ring(tone: f32, carrier: f32, waveform: Waveform, mix: f32) -> Vec<f32> {
        let mut r = RingModulator::new(carrier, mix).unwrap();
        r.set_carrier(waveform);
        r.prepare(48_000.0, 1);
        let mut x = sine(52_800, tone, 1.0);
        r.process(&mut [&mut x[..]]);
        x.split_off(4_800)
    }

    #[test]
    fn a_tone_becomes_the_sum_and_the_difference() {
        let x = ring(1_000.0, 300.0, Waveform::Sine, 1.0);
        for hz in [700.0, 1_300.0] {
            assert!((amplitude_at(&x, hz) - 0.5).abs() < 1e-3, "{hz}");
        }
        for hz in [300.0, 1_000.0] {
            assert!(amplitude_at(&x, hz) < 1e-3, "{hz}");
        }
        // half dry: amplitude modulation, with the tone itself still there
        let x = ring(1_000.0, 300.0, Waveform::Sine, 0.5);
        assert!((amplitude_at(&x, 1_000.0) - 0.5).abs() < 1e-3);
        assert!((amplitude_at(&x, 1_300.0) - 0.25).abs() < 1e-3);
        // a square's third harmonic makes its own pair
        let x = ring(5_000.0, 300.0, Waveform::Square, 1.0);
        let third = 2.0 / (3.0 * std::f32::consts::PI);
        assert!((amplitude_at(&x, 5_900.0) - third).abs() < 0.01);
    }

    #[test]
    fn nothing_folds_back() {
        // 17 and 10 kHz make 7 and 27 kHz: at 48 kHz, 27 would fold to 21
        let x = ring(17_000.0, 10_000.0, Waveform::Sine, 1.0);
        assert!((amplitude_at(&x, 7_000.0) - 0.5).abs() < 1e-3);
        // 20 and 9 make 29, which would fold to 19
        let y = ring(20_000.0, 9_000.0, Waveform::Sine, 1.0);
        for (x, hz) in [(&x, 21_000.0), (&y, 19_000.0)] {
            assert!(amplitude_at(x, hz) < 1e-4, "{hz}: {}", amplitude_at(x, hz));
        }
    }

    #[test]
    fn it_is_as_late_as_it_reports_and_keeps_the_stereo_image() {
        let mut r = RingModulator::new(50.0, 0.0).unwrap();
        assert_eq!(r.latency(), 0);
        r.prepare(44_100.0, 2);
        let late = r.latency();
        assert!((1..100).contains(&late), "{late}");
        let mut x = sine(4_800, 440.0, 0.5);
        let input = x.clone();
        let mut half: Vec<f32> = x.iter().map(|v| v * 0.5).collect();
        r.process(&mut [&mut x[..], &mut half[..]]);
        for i in 1_000..4_800 {
            assert!((x[i] - input[i - late]).abs() < 1e-4);
        }
        r.set(700.0, 1.0).unwrap();
        let mut left = noise(9_600, 1);
        left[100] = f32::INFINITY;
        let mut right: Vec<f32> = left.iter().map(|v| v * 0.5).collect();
        r.process(&mut [&mut left[..], &mut right[..]]);
        for (l, r) in left.iter().zip(&right).skip(200) {
            assert!(l.is_finite() && (l * 0.5 - r).abs() < 1e-5);
        }
        assert!(r.set(0.0, 1.0).is_err());
    }
}
