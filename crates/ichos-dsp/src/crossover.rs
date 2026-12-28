//! A [`Crossover`]: the sound split into bands that add up to it again.

use std::f32::consts::{PI, SQRT_2};

/// The lowest a crossover goes.
const LOWEST_HZ: f32 = 20.0;

/// One crossover frequency's filter settings.
#[derive(Debug, Clone, Copy)]
struct Coefs {
    a1: f32,
    a2: f32,
    a3: f32,
}

impl Coefs {
    fn new(hz: f32, sample_rate: f32) -> Self {
        let g = (PI * hz / sample_rate).tan();
        let a1 = 1.0 / (1.0 + g * (g + SQRT_2));
        Self {
            a1,
            a2: g * a1,
            a3: g * g * a1,
        }
    }
}

/// Two poles (Butterworth, trapezoidal, as in [`Svf`](crate::Svf)).
#[derive(Debug, Clone, Copy, Default)]
struct Poles {
    ic1: f32,
    ic2: f32,
}

impl Poles {
    /// The band-pass and the low-pass.
    #[inline]
    fn run(&mut self, x: f32, c: &Coefs) -> (f32, f32) {
        let v3 = x - self.ic2;
        let v1 = c.a1 * self.ic1 + c.a2 * v3;
        let v2 = self.ic2 + c.a2 * self.ic1 + c.a3 * v3;
        self.ic1 = 2.0 * v1 - self.ic1;
        self.ic2 = 2.0 * v2 - self.ic2;
        (v1, v2)
    }

    #[inline]
    fn low(&mut self, x: f32, c: &Coefs) -> f32 {
        self.run(x, c).1
    }

    #[inline]
    fn high(&mut self, x: f32, c: &Coefs) -> f32 {
        let (band, low) = self.run(x, c);
        x - SQRT_2 * band - low
    }

    /// Every frequency at its level, turned in phase as a split and its sum do.
    #[inline]
    fn all(&mut self, x: f32, c: &Coefs) -> f32 {
        x - 2.0 * SQRT_2 * self.run(x, c).0
    }
}

/// Splits one band in two at 24 dB per octave (Linkwitz-Riley).
#[derive(Debug, Clone, Copy, Default)]
struct Split {
    first: Poles,
    low: Poles,
    high: Poles,
}

impl Split {
    #[inline]
    fn run(&mut self, x: f32, c: &Coefs) -> (f32, f32) {
        let (band, low) = self.first.run(x, c);
        let high = x - SQRT_2 * band - low;
        (self.low.low(low, c), self.high.high(high, c))
    }
}

/// Splits sound into bands at 24 dB per octave (Linkwitz-Riley), to process
/// each by itself and add them up again.
///
/// Left alone, the bands add up to the original's level at every frequency,
/// with no latency. (Phases shift around each crossover, as in any crossover
/// without latency; the bands shift together, so none of them cancel.)
///
/// ```
/// use ichos_dsp::Crossover;
///
/// // lows, mids and highs, in stereo
/// let mut crossover = Crossover::new(48_000.0, 2, &[200.0, 3_000.0]);
/// let mut bands = [0.0; 3];
/// crossover.split(0, 0.5, &mut bands); // a sample of the left channel
/// let louder_highs = bands[0] + bands[1] + 2.0 * bands[2];
/// # assert!(louder_highs.is_finite());
/// ```
#[derive(Debug, Clone)]
pub struct Crossover {
    sample_rate: f32,
    frequencies: Vec<f32>,
    coefs: Vec<Coefs>,
    channels: Vec<Channel>,
}

#[derive(Debug, Clone)]
struct Channel {
    splits: Vec<Split>,
    /// For each crossover after the first, one per band split off before it.
    turns: Vec<Poles>,
}

impl Crossover {
    /// A crossover for `channels` channels with its bands parting at
    /// `frequencies` in Hz, lowest first: two make three bands. Allocates; call
    /// off the audio thread.
    pub fn new(sample_rate: f64, channels: usize, frequencies: &[f32]) -> Self {
        let sample_rate = sample_rate as f32;
        let count = frequencies.len();
        let channel = Channel {
            splits: vec![Split::default(); count],
            turns: vec![Poles::default(); count * count.saturating_sub(1) / 2],
        };
        let mut crossover = Self {
            sample_rate,
            frequencies: Vec::with_capacity(count),
            coefs: Vec::with_capacity(count),
            channels: vec![channel; channels],
        };
        let mut from = LOWEST_HZ;
        for &hz in frequencies {
            from = hz.max(from).min(crossover.highest());
            crossover.frequencies.push(from);
            crossover.coefs.push(Coefs::new(from, sample_rate));
        }
        crossover
    }

    fn highest(&self) -> f32 {
        self.sample_rate * 0.45
    }

    /// How many bands there are: one more than there are frequencies.
    pub fn bands(&self) -> usize {
        self.frequencies.len() + 1
    }

    /// Where the bands part, in Hz.
    pub fn frequencies(&self) -> &[f32] {
        &self.frequencies
    }

    /// Moves a crossover, no further than its neighbours. Fine to call while
    /// it's playing. An `index` that isn't there does nothing.
    pub fn set_frequency(&mut self, index: usize, hz: f32) {
        let Some(&now) = self.frequencies.get(index) else {
            return;
        };
        let below = match index {
            0 => LOWEST_HZ,
            i => self.frequencies[i - 1],
        };
        let above = self.frequencies.get(index + 1).copied();
        let hz = hz.max(below).min(above.unwrap_or(self.highest()));
        if hz != now {
            self.frequencies[index] = hz;
            self.coefs[index] = Coefs::new(hz, self.sample_rate);
        }
    }

    /// Splits the next sample of a channel into `bands`, lowest first.
    ///
    /// # Panics
    /// If there is no such channel, or `bands` is shorter than
    /// [`bands`](Self::bands).
    #[inline]
    pub fn split(&mut self, channel: usize, x: f32, bands: &mut [f32]) {
        let Channel { splits, turns } = &mut self.channels[channel];
        let mut turns = turns.iter_mut();
        let mut rest = if x.is_finite() { x } else { 0.0 };
        for (i, (split, c)) in splits.iter_mut().zip(&self.coefs).enumerate() {
            let (low, high) = split.run(rest, c);
            // the bands already split off miss this split's phase shift
            for (band, turn) in bands[..i].iter_mut().zip(&mut turns) {
                *band = turn.all(*band, c);
            }
            bands[i] = low;
            rest = high;
        }
        bands[self.coefs.len()] = rest;
    }

    pub fn reset(&mut self) {
        for channel in &mut self.channels {
            channel.splits.fill(Split::default());
            channel.turns.fill(Poles::default());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fx::noise;

    /// The level in dB of each band, and of their sum, at `hz`.
    fn levels(frequencies: &[f32], hz: f32) -> (Vec<f64>, f64) {
        let mut crossover = Crossover::new(48_000.0, 1, frequencies);
        let count = crossover.bands();
        let mut sums = vec![(0.0f64, 0.0f64); count + 1];
        let mut bands = vec![0.0f32; count];
        // the response to a click, at one frequency
        for n in 0..48_000 {
            crossover.split(0, if n == 0 { 1.0 } else { 0.0 }, &mut bands);
            let turn = std::f64::consts::TAU * f64::from(hz) * n as f64 / 48_000.0;
            let all: f32 = bands.iter().sum();
            for (sum, v) in sums.iter_mut().zip(bands.iter().chain([&all])) {
                sum.0 += f64::from(*v) * turn.cos();
                sum.1 += f64::from(*v) * turn.sin();
            }
        }
        let mut db: Vec<f64> = sums
            .iter()
            .map(|(re, im)| 20.0 * re.hypot(*im).max(1e-12).log10())
            .collect();
        let sum = db.pop().unwrap();
        (db, sum)
    }

    #[test]
    fn the_bands_add_up_flat() {
        for frequencies in [
            &[][..],
            &[1_000.0],
            &[200.0, 3_000.0],
            &[60.0, 250.0, 300.0, 2_000.0, 9_000.0],
        ] {
            for hz in [
                30.0, 60.0, 220.0, 280.0, 1_000.0, 3_000.0, 9_500.0, 18_000.0,
            ] {
                let (_, sum) = levels(frequencies, hz);
                assert!(sum.abs() < 0.02, "{frequencies:?} at {hz}: {sum} dB");
            }
        }
    }

    #[test]
    fn each_band_keeps_to_itself() {
        let split = [200.0, 3_000.0];
        // in the middle of a band, the others are far down
        let (bands, _) = levels(&split, 775.0);
        assert!(bands[1].abs() < 0.1, "{bands:?}");
        assert!(bands[0] < -45.0 && bands[2] < -45.0, "{bands:?}");
        // at a crossover both sides are 6 dB down, and in phase
        let (bands, _) = levels(&split, 200.0);
        assert!((bands[0] + 6.02).abs() < 0.05 && (bands[1] + 6.02).abs() < 0.05);
        // 24 dB for each octave beyond
        let (two, _) = levels(&split, 800.0);
        let (three, _) = levels(&split, 1_600.0);
        assert!((two[0] - three[0] - 24.0).abs() < 1.0, "{two:?} {three:?}");
    }

    #[test]
    fn crossovers_keep_their_order_and_can_move_while_playing() {
        let mut c = Crossover::new(48_000.0, 2, &[3_000.0, 200.0, 90_000.0]);
        assert_eq!(c.frequencies(), [3_000.0, 3_000.0, 21_600.0]);
        c.set_frequency(0, 1.0);
        c.set_frequency(1, 30_000.0);
        assert_eq!(c.frequencies(), [20.0, 21_600.0, 21_600.0]);
        c.set_frequency(9, 100.0);
        c.set_frequency(0, f32::NAN);
        assert!(c.frequencies()[0].is_finite());
        let mut bands = [0.0; 4];
        for (n, x) in noise(48_000, 3).into_iter().enumerate() {
            c.set_frequency(1, 100.0 + (n % 1_000) as f32 * 20.0);
            c.split(n % 2, if n == 50 { f32::NAN } else { x }, &mut bands);
            assert!(bands.iter().all(|b| b.abs() < 8.0), "{n}: {bands:?}");
        }
        c.reset();
        c.split(0, 0.0, &mut bands);
        assert_eq!(bands, [0.0; 4]);
    }
}
