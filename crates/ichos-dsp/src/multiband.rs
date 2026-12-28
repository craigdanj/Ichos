//! A [`MultibandCompressor`].

use crate::{Compressor, Crossover, Smoother};

/// Compresses the lows, mids and highs each by themselves, so a loud kick drum
/// turns down only the bass and the cymbals stay as they were.
///
/// The sound is split by a [`Crossover`], each band goes through a
/// [`Compressor`] of its own, and they are added up again. When no band is
/// being turned down, the sound keeps its level at every frequency.
///
/// ```
/// use ichos_dsp::MultibandCompressor;
///
/// // three bands, parting at 150 Hz and 4 kHz
/// let mut multiband = MultibandCompressor::new(48_000.0, 2, &[150.0, 4_000.0], 0.0);
/// let lows = &mut multiband.bands_mut()[0];
/// lows.set_threshold_db(-24.0);
/// lows.set_ratio(3.0);
/// lows.set_release_ms(200.0);
///
/// let (mut left, mut right) = (vec![0.5f32; 512], vec![0.5f32; 512]);
/// multiband.process_stereo(&mut left, &mut right);
/// let turned_down = multiband.bands()[0].gain_reduction_db();
/// # assert!(turned_down < 0.0);
/// ```
#[derive(Debug, Clone)]
pub struct MultibandCompressor {
    crossover: Crossover,
    channels: usize,
    bands: Vec<Compressor>,
    solo: Vec<bool>,
    /// How much of each band is heard, for soloing without a click.
    heard: Vec<Smoother>,
    /// A sample of every band of one channel.
    split: Vec<f32>,
    /// A frame of every band, one after another.
    frames: Vec<f32>,
}

impl MultibandCompressor {
    /// One for `channels` channels with its bands parting at `crossovers` in
    /// Hz, lowest first (three to five bands are usual), and `lookahead_ms` of
    /// look-ahead (0 for none). Every band starts with a [`Compressor`]'s
    /// usual settings. Allocates; call off the audio thread.
    pub fn new(sample_rate: f64, channels: usize, crossovers: &[f32], lookahead_ms: f32) -> Self {
        let channels = channels.max(1);
        let crossover = Crossover::new(sample_rate, channels, crossovers);
        let count = crossover.bands();
        let mut heard = Smoother::new(10.0);
        heard.set_sample_rate(sample_rate);
        heard.reset(1.0);
        Self {
            crossover,
            channels,
            bands: vec![Compressor::new(sample_rate, channels, lookahead_ms); count],
            solo: vec![false; count],
            heard: vec![heard; count],
            split: vec![0.0; count],
            frames: vec![0.0; count * channels],
        }
    }

    /// Each band's compressor, lowest first, to read its gain reduction or draw
    /// its curve.
    pub fn bands(&self) -> &[Compressor] {
        &self.bands
    }

    /// Each band's compressor, lowest first, to set. A ratio of 1 leaves a band
    /// alone.
    pub fn bands_mut(&mut self) -> &mut [Compressor] {
        &mut self.bands
    }

    /// Where the bands part, in Hz.
    pub fn crossovers(&self) -> &[f32] {
        self.crossover.frequencies()
    }

    /// Moves a crossover, no further than its neighbours. Fine to call while
    /// it's playing.
    pub fn set_crossover(&mut self, index: usize, hz: f32) {
        self.crossover.set_frequency(index, hz);
    }

    /// Lets you hear a band by itself, or together with others soloed. With
    /// none soloed you hear them all. A `band` that isn't there does nothing.
    pub fn set_solo(&mut self, band: usize, on: bool) {
        if let Some(solo) = self.solo.get_mut(band) {
            *solo = on;
        }
    }

    /// The look-ahead delay in samples: report it to the host.
    pub fn latency(&self) -> usize {
        self.bands[0].latency()
    }

    pub fn reset(&mut self) {
        self.crossover.reset();
        self.bands.iter_mut().for_each(Compressor::reset);
        for band in 0..self.heard.len() {
            let target = self.audible(band);
            self.heard[band].reset(target);
        }
    }

    fn audible(&self, band: usize) -> f32 {
        f32::from(self.solo[band] || !self.solo.contains(&true))
    }

    /// Compresses one frame in place. Channels past the count given to `new`
    /// pass through.
    #[inline]
    pub fn process_frame(&mut self, frame: &mut [f32]) {
        let used = frame.len().min(self.channels);
        let frame = &mut frame[..used];
        for (c, x) in frame.iter_mut().enumerate() {
            self.crossover.split(c, *x, &mut self.split);
            for (band, x) in self.frames.chunks_exact_mut(self.channels).zip(&self.split) {
                band[c] = *x;
            }
            *x = 0.0;
        }
        for b in 0..self.bands.len() {
            let target = self.audible(b);
            self.heard[b].set_target(target);
            let heard = self.heard[b].next_sample();
            let band = &mut self.frames[b * self.channels..][..used];
            self.bands[b].process_frame(band);
            for (x, y) in frame.iter_mut().zip(band) {
                *x += *y * heard;
            }
        }
    }

    pub fn process_stereo(&mut self, left: &mut [f32], right: &mut [f32]) {
        for (l, r) in left.iter_mut().zip(right.iter_mut()) {
            let mut frame = [*l, *r];
            self.process_frame(&mut frame);
            [*l, *r] = frame;
        }
    }

    pub fn process_mono(&mut self, samples: &mut [f32]) {
        for x in samples {
            self.process_frame(std::slice::from_mut(x));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fx::{amplitude_at, noise, sine};

    fn tones(low: f32, high: f32) -> Vec<f32> {
        let lows = sine(96_000, 60.0, low);
        let highs = sine(96_000, 8_000.0, high);
        lows.iter().zip(&highs).map(|(a, b)| a + b).collect()
    }

    fn db(x: &[f32], hz: f32) -> f32 {
        20.0 * amplitude_at(&x[48_000..], hz).log10()
    }

    #[test]
    fn loud_lows_leave_the_highs_alone() {
        let mut m = MultibandCompressor::new(48_000.0, 1, &[300.0, 3_000.0], 0.0);
        for band in m.bands_mut() {
            band.set_threshold_db(-20.0);
            band.set_ratio(4.0);
            band.set_knee_db(0.0);
            band.set_attack_ms(1.0);
            band.set_release_ms(400.0);
        }
        // lows 20 dB over the threshold, highs 10 dB under it
        let input = tones(1.0, 0.0316);
        let mut x = input.clone();
        m.process_mono(&mut x);
        let lows = db(&x, 60.0) - db(&input, 60.0);
        let highs = db(&x, 8_000.0) - db(&input, 8_000.0);
        // 20 dB over at 4:1 comes down 15
        assert!((lows + 15.0).abs() < 1.0, "{lows}");
        assert!(highs.abs() < 0.05, "{highs}");
        assert!(m.bands()[0].gain_reduction_db() < -13.0);
        assert!(m.bands()[2].gain_reduction_db() > -0.1);
        // which one compressor for everything can't do
        let mut single = Compressor::new(48_000.0, 1, 0.0);
        single.set_threshold_db(-20.0);
        let mut y = input.clone();
        single.process_mono(&mut y);
        assert!(db(&y, 8_000.0) - db(&input, 8_000.0) < -8.0);
    }

    #[test]
    fn below_every_threshold_nothing_changes() {
        let mut m = MultibandCompressor::new(48_000.0, 2, &[100.0, 1_000.0, 6_000.0], 2.0);
        assert_eq!(m.latency(), 96);
        for band in m.bands_mut() {
            band.set_ratio(1.0);
        }
        let input = tones(0.5, 0.5);
        let (mut l, mut r) = (input.clone(), input.iter().map(|x| -x).collect::<Vec<_>>());
        m.process_stereo(&mut l, &mut r);
        for hz in [60.0, 8_000.0] {
            assert!((db(&l, hz) - db(&input, hz)).abs() < 0.02, "{hz}");
        }
        assert!(l.iter().zip(&r).all(|(l, r)| *l == -r));
    }

    #[test]
    fn solo_plays_one_band_without_a_click() {
        let mut m = MultibandCompressor::new(48_000.0, 1, &[700.0], 0.0);
        m.bands_mut().iter_mut().for_each(|b| b.set_ratio(1.0));
        let input = tones(0.5, 0.05);
        let mut x = input.clone();
        m.process_mono(&mut x[..24_000]);
        m.set_solo(1, true);
        m.set_solo(7, true);
        m.process_mono(&mut x[24_000..]);
        assert!(db(&x, 60.0) < -60.0, "{}", db(&x, 60.0));
        assert!((db(&x, 8_000.0) - db(&input, 8_000.0)).abs() < 0.05);
        let step = |x: &[f32]| {
            x.windows(2)
                .map(|w| (w[1] - w[0]).abs())
                .fold(0.0, f32::max)
        };
        assert!(step(&x[23_000..25_000]) < step(&input) + 0.005);
    }

    #[test]
    fn frames_with_more_or_fewer_channels_are_fine() {
        let mut m = MultibandCompressor::new(48_000.0, 2, &[200.0, 2_000.0], 1.0);
        for x in noise(4_800, 1) {
            let mut frame = [x, -x, x];
            m.process_frame(&mut frame);
            assert_eq!(frame[2], x);
            assert!(frame[0].abs() < 4.0);
            m.process_frame(&mut [x]);
        }
        // no crossovers at all: a plain compressor
        let mut one = MultibandCompressor::new(48_000.0, 1, &[], 0.0);
        let mut plain = Compressor::new(48_000.0, 1, 0.0);
        let (mut a, mut b) = (noise(4_800, 2), noise(4_800, 2));
        one.process_mono(&mut a);
        plain.process_mono(&mut b);
        assert_eq!(a, b);
    }
}
