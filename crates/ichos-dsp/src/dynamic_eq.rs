//! A [`DynamicEq`]: EQ bands that act only when a sound gets too loud.

use crate::dynamics::LevelFollower;
use crate::{FilterMode, Smoother, Svf, fx::flush, gain_to_db};
use std::f64::consts::PI;

/// The part of the sound a [`DynamicBand`] works on.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
#[non_exhaustive]
pub enum DynamicShape {
    /// Around the frequency; `q` sets the width.
    #[default]
    Bell,
    /// Everything below the frequency (half the change at it).
    LowShelf,
    /// Everything above the frequency (half the change at it).
    HighShelf,
}

/// The settings of one band of a [`DynamicEq`].
///
/// Some to start from:
///
/// | To | `shape` and `hz` | `range_db` | `threshold_db` |
/// |---|---|---|---|
/// | tame a voice that booms on some notes | bell, 200 | -6 | -30 |
/// | take the bite out of loud guitars | bell, 3000 | -4 | -30 |
/// | keep cymbals from splashing | high shelf, 8000 | -6 | -36 |
/// | bring up the thump of a kick drum only when it hits | bell, 60 | +4 | -20 |
///
/// Where the threshold belongs depends on the sound: lower it until
/// [`change_db`](DynamicEq::change_db) moves on the notes you mean.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct DynamicBand {
    pub shape: DynamicShape,
    /// Its frequency in Hz, `10..=20000`.
    pub hz: f32,
    /// How narrow it is, `0.1..=20`: 1 is about an octave and a half.
    pub q: f32,
    /// A boost or cut that is always there, `-24..=24` dB: this alone is an
    /// ordinary EQ.
    pub gain_db: f32,
    /// The most it adds to that when the sound is loud, `-24..=24` dB. Below 0
    /// it turns loud moments down, above 0 it brings them out, and at 0 the
    /// band is an ordinary EQ.
    pub range_db: f32,
    /// The level it starts to act at, in dBFS. Only what's in the band
    /// counts, not the whole sound.
    pub threshold_db: f32,
    /// How firmly it acts, 1 or more. At 3, a sound 9 dB over the threshold is
    /// turned down to 3 over, as long as the range allows it.
    pub ratio: f32,
    /// Time to go 63% of the way when the sound gets loud.
    pub attack_ms: f32,
    /// Time to come 63% of the way back afterwards.
    pub release_ms: f32,
}

impl Default for DynamicBand {
    /// A bell at 1 kHz that takes up to 6 dB off what is louder than -24 dBFS.
    fn default() -> Self {
        Self {
            shape: DynamicShape::Bell,
            hz: 1_000.0,
            q: 1.0,
            gain_db: 0.0,
            range_db: -6.0,
            threshold_db: -24.0,
            ratio: 3.0,
            attack_ms: 10.0,
            release_ms: 120.0,
        }
    }
}

/// A bell or shelf whose gain can change every sample: a trapezoidal
/// state-variable filter (Andrew Simper's), which stays steady while it moves.
///
/// It adds a share of its band-pass and low-pass outputs to the sound. At 0 dB
/// the shares are 0, and what comes out is exactly what went in.
#[derive(Debug, Clone, Copy, Default)]
struct Shaper {
    g: f64,
    k: f64,
    a1: f64,
    a2: f64,
    a3: f64,
    /// The shares: of the sound itself, the band-pass and the low-pass.
    m0: f64,
    m1: f64,
    m2: f64,
}

impl Shaper {
    /// `g` is `tan(π·hz / sample rate)`.
    fn set(&mut self, shape: DynamicShape, g: f64, q: f64, db: f64) {
        // the square root of the gain, which both halves of the filter share
        let a = 10f64.powf(db / 40.0);
        match shape {
            DynamicShape::Bell => {
                self.g = g;
                // narrower when it boosts and wider when it cuts, so that a cut
                // undoes a boost exactly
                self.k = 1.0 / (q * a);
                (self.m0, self.m1, self.m2) = (1.0, self.k * (a * a - 1.0), 0.0);
            }
            DynamicShape::LowShelf => {
                self.g = g / a.sqrt();
                self.k = 1.0 / q;
                (self.m0, self.m1, self.m2) = (1.0, self.k * (a - 1.0), a * a - 1.0);
            }
            DynamicShape::HighShelf => {
                self.g = g * a.sqrt();
                self.k = 1.0 / q;
                (self.m0, self.m1, self.m2) = (a * a, self.k * (1.0 - a) * a, 1.0 - a * a);
            }
        }
        self.a1 = 1.0 / (1.0 + self.g * (self.g + self.k));
        self.a2 = self.g * self.a1;
        self.a3 = self.g * self.a2;
    }

    #[inline]
    fn process(&self, state: &mut [f64; 2], x: f32) -> f32 {
        let x = f64::from(x);
        let v3 = x - state[1];
        let v1 = self.a1 * state[0] + self.a2 * v3;
        let v2 = state[1] + self.a2 * state[0] + self.a3 * v3;
        state[0] = 2.0 * v1 - state[0];
        state[1] = 2.0 * v2 - state[1];
        (self.m0 * x + self.m1 * v1 + self.m2 * v2) as f32
    }

    /// Its gain where `tan(π·hz / sample rate)` is `t`.
    fn gain(&self, t: f64) -> f64 {
        // H(s) = m0 + (m1·s + m2) / (s² + k·s + 1), with s on the imaginary axis
        let s = t / self.g;
        let (re, im) = (1.0 - s * s, self.k * s);
        let size = re * re + im * im;
        let up = (self.m1 * s, self.m2);
        let real = self.m0 + (up.1 * re + up.0 * im) / size;
        let imag = (up.0 * re - up.1 * im) / size;
        real.hypot(imag)
    }
}

/// One band at work.
#[derive(Debug, Clone)]
struct Band {
    settings: DynamicBand,
    shaper: Shaper,
    /// The filter's memory, by channel.
    states: Vec<[f64; 2]>,
    /// Picks out the part of the sound it listens to, by channel.
    ears: Vec<Svf>,
    /// What they heard last.
    heard: Vec<f32>,
    /// Brings a tone in the middle of the band to its own level.
    ear_gain: f32,
    level: LevelFollower,
    attack: f32,
    release: f32,
    /// What the loudness adds to the gain now, in dB.
    change: f32,
    s_hz: Smoother,
    s_gain: Smoother,
    /// The frequency and gain the filter is set to.
    set_to: (f32, f32),
    g: f64,
}

fn coefficient(ms: f32, sample_rate: f64) -> f32 {
    (1.0 - (-1.0 / (f64::from(ms.max(0.01)) * 0.001 * sample_rate)).exp()) as f32
}

/// How wide the bend at the threshold is, so a band eases in.
const KNEE_DB: f32 = 6.0;

impl Band {
    fn new(sample_rate: f64, channels: usize) -> Self {
        let mut s_hz = Smoother::new(20.0);
        let mut s_gain = Smoother::new(20.0);
        s_hz.set_sample_rate(sample_rate);
        s_gain.set_sample_rate(sample_rate);
        // until it's set, it does nothing
        let settings = DynamicBand {
            range_db: 0.0,
            ..Default::default()
        };
        let mut band = Self {
            settings,
            shaper: Shaper::default(),
            states: vec![[0.0; 2]; channels],
            ears: vec![Svf::new(FilterMode::BandPass); channels],
            heard: vec![0.0; channels],
            ear_gain: 1.0,
            level: LevelFollower::new(10.0, sample_rate),
            attack: 1.0,
            release: 1.0,
            change: 0.0,
            s_hz,
            s_gain,
            set_to: (0.0, 0.0),
            g: 0.0,
        };
        band.set(settings, sample_rate);
        band.reset(sample_rate);
        band
    }

    fn set(&mut self, new: DynamicBand, sample_rate: f64) {
        let keep = |x: f32, old: f32, low: f32, high: f32| {
            if x.is_nan() { old } else { x.clamp(low, high) }
        };
        let old = self.settings;
        let new = DynamicBand {
            shape: new.shape,
            hz: keep(new.hz, old.hz, 10.0, 20_000.0),
            q: keep(new.q, old.q, 0.1, 20.0),
            gain_db: keep(new.gain_db, old.gain_db, -24.0, 24.0),
            range_db: keep(new.range_db, old.range_db, -24.0, 24.0),
            threshold_db: keep(new.threshold_db, old.threshold_db, -120.0, 24.0),
            ratio: keep(new.ratio, old.ratio, 1.0, 1_000.0),
            attack_ms: keep(new.attack_ms, old.attack_ms, 0.0, 10_000.0),
            release_ms: keep(new.release_ms, old.release_ms, 0.0, 10_000.0),
        };
        self.settings = new;
        self.attack = coefficient(new.attack_ms, sample_rate);
        self.release = coefficient(new.release_ms, sample_rate);
        // It listens to what it changes. A shelf listens through an even slope,
        // whatever its own `q`.
        let (mode, q) = match new.shape {
            DynamicShape::Bell => (FilterMode::BandPass, new.q),
            DynamicShape::LowShelf => (FilterMode::LowPass, 0.707),
            DynamicShape::HighShelf => (FilterMode::HighPass, 0.707),
        };
        self.ear_gain = if mode == FilterMode::BandPass {
            1.0 / q
        } else {
            1.0
        };
        for ear in &mut self.ears {
            ear.mode = mode;
            ear.set(new.hz, q, sample_rate);
        }
        // Between the peaks of a wave the level must hold, or the gain would
        // wobble with every cycle and distort: so low bands let go more slowly.
        self.level
            .set_fall_ms((1_500.0 / new.hz).max(10.0), sample_rate);
        self.s_hz.set_target(new.hz);
        self.s_gain.set_target(new.gain_db);
        self.set_to.0 = 0.0; // have the filter set afresh
    }

    fn reset(&mut self, sample_rate: f64) {
        self.states.fill([0.0; 2]);
        self.ears.iter_mut().for_each(Svf::reset);
        self.level.reset();
        self.change = 0.0;
        self.s_hz.reset(self.settings.hz);
        self.s_gain.reset(self.settings.gain_db);
        self.shape_to(self.settings.hz, self.settings.gain_db, sample_rate);
    }

    /// Sets the filter, if it isn't there already.
    #[inline]
    fn shape_to(&mut self, hz: f32, db: f32, sample_rate: f64) {
        if hz != self.set_to.0 {
            let hz = f64::from(hz).min(0.49 * sample_rate);
            self.g = (PI * hz / sample_rate).tan();
        } else if (db - self.set_to.1).abs() < 1e-4 {
            return;
        }
        self.set_to = (hz, db);
        self.shaper.set(
            self.settings.shape,
            self.g,
            f64::from(self.settings.q),
            f64::from(db),
        );
    }

    /// How much to change the gain for a steady `level`, both in dB.
    fn wanted(&self, level: f32) -> f32 {
        let s = &self.settings;
        let over = level - s.threshold_db;
        let over = if over <= -0.5 * KNEE_DB {
            0.0
        } else if over < 0.5 * KNEE_DB {
            (over + 0.5 * KNEE_DB).powi(2) / (2.0 * KNEE_DB)
        } else {
            over
        };
        (over * (1.0 - 1.0 / s.ratio))
            .min(s.range_db.abs())
            .copysign(s.range_db)
    }

    /// Listens to `key` and changes `frame`. An ordinary EQ band has no need to
    /// listen, unless the user is `listening` in on it.
    #[inline]
    fn process(&mut self, frame: &mut [f32], key: &[f32], sample_rate: f64, listening: bool) {
        if self.settings.range_db != 0.0 || self.change != 0.0 || listening {
            // the loudest channel decides for all, so the image stays put
            let mut loudest = 0.0f32;
            for ((ear, heard), x) in self.ears.iter_mut().zip(&mut self.heard).zip(key) {
                *heard = ear.process(*x) * self.ear_gain;
                loudest = loudest.max(heard.abs());
            }
            let level = gain_to_db(self.level.follow(loudest).max(1e-6));
            let wanted = self.wanted(level);
            let rate = if wanted.abs() > self.change.abs() {
                self.attack
            } else {
                self.release
            };
            self.change += (wanted - self.change) * rate;
            if wanted == 0.0 && self.change.abs() < 1e-3 {
                self.change = 0.0; // all the way back, so it costs nothing
            }
        }
        let (hz, gain) = (self.s_hz.next_sample(), self.s_gain.next_sample());
        self.shape_to(hz, gain + self.change, sample_rate);
        for (state, x) in self.states.iter_mut().zip(frame) {
            *x = self.shaper.process(state, *x);
        }
    }
}

/// An EQ whose bands act only when their part of the sound gets too loud.
///
/// An ordinary EQ that takes the boom out of one note also thins out every
/// other. A compressor catches just the loud note, but turns the whole sound
/// down with it. This does what you want of both: each band listens to its own
/// part of the sound, and turns down only that part, for only as long as it's
/// too loud. The rest of the time the sound passes through untouched.
///
/// ```
/// use ichos_dsp::{DynamicBand, DynamicEq, DynamicShape};
///
/// let mut eq = DynamicEq::new(48_000.0, 2, 2); // stereo, two bands
/// eq.set_band(0, DynamicBand {
///     hz: 200.0,
///     range_db: -6.0,
///     threshold_db: -30.0,
///     ..Default::default()
/// });
/// eq.set_band(1, DynamicBand {
///     shape: DynamicShape::HighShelf,
///     hz: 8_000.0,
///     range_db: -4.0,
///     threshold_db: -36.0,
///     ..Default::default()
/// });
///
/// let (mut left, mut right) = (vec![0.1f32; 512], vec![0.1f32; 512]);
/// eq.process_stereo(&mut left, &mut right);
/// let turned_down = eq.change_db(0); // for a meter
/// # assert!(turned_down <= 0.0);
/// ```
///
/// It has no latency. Bells above about 10 kHz come out narrower than set, as
/// in most EQs without latency.
#[derive(Debug, Clone)]
pub struct DynamicEq {
    sample_rate: f64,
    bands: Vec<Band>,
    /// What came in, for the bands to listen to.
    key: Vec<f32>,
    listen: Option<usize>,
}

impl DynamicEq {
    /// One with `bands` bands for `channels` channels. A band does nothing until
    /// you [set](Self::set_band) it. Allocates; call off the audio thread.
    pub fn new(sample_rate: f64, channels: usize, bands: usize) -> Self {
        let channels = channels.max(1);
        Self {
            sample_rate,
            bands: vec![Band::new(sample_rate, channels); bands],
            key: vec![0.0; channels],
            listen: None,
        }
    }

    /// How many bands it has.
    pub fn bands(&self) -> usize {
        self.bands.len()
    }

    /// Sets a band. Its frequency and gain glide there, so call it as often as
    /// you like. Values outside their range are brought into it, and a `band`
    /// that isn't there does nothing.
    pub fn set_band(&mut self, band: usize, settings: DynamicBand) {
        if let Some(band) = self.bands.get_mut(band)
            && band.settings != settings
        {
            band.set(settings, self.sample_rate);
        }
    }

    /// What a band is set to.
    pub fn band(&self, band: usize) -> Option<DynamicBand> {
        self.bands.get(band).map(|b| b.settings)
    }

    /// How much the loudness changes a band's gain now, in dB: 0 at rest, and up
    /// to its `range_db`. For a meter, or to draw the band moving.
    pub fn change_db(&self, band: usize) -> f32 {
        self.bands.get(band).map_or(0.0, |b| b.change)
    }

    /// The whole EQ's gain at `hz` now, in dB, for drawing its curve.
    pub fn response_db(&self, hz: f32) -> f32 {
        let hz = f64::from(hz).clamp(0.0, 0.499 * self.sample_rate);
        let t = (PI * hz / self.sample_rate).tan();
        let gain: f64 = self.bands.iter().map(|b| b.shaper.gain(t)).product();
        gain_to_db(gain as f32)
    }

    /// Lets you hear only what a band listens to, to find the right frequency.
    /// `None` goes back to the whole sound.
    pub fn set_listen(&mut self, band: Option<usize>) {
        self.listen = band.filter(|b| *b < self.bands.len());
    }

    /// Forgets the sound so far and puts every band at rest.
    pub fn reset(&mut self) {
        for band in &mut self.bands {
            band.reset(self.sample_rate);
        }
    }

    /// Processes one frame in place. Channels past the count given to `new`
    /// pass through.
    #[inline]
    pub fn process_frame(&mut self, frame: &mut [f32]) {
        let used = frame.len().min(self.key.len());
        for (k, x) in self.key.iter_mut().zip(frame.iter_mut()) {
            // a stray NaN would stay in the filters for ever
            *x = flush(*x);
            *k = *x;
        }
        self.run(&mut frame[..used]);
    }

    /// Processes one frame in place, listening to `key` instead (a sidechain
    /// frame): the bass can make room for the kick drum in just the lows, say.
    #[inline]
    pub fn process_frame_keyed(&mut self, frame: &mut [f32], key: &[f32]) {
        let used = frame.len().min(self.key.len());
        self.key.fill(0.0);
        for (k, x) in self.key.iter_mut().zip(key) {
            *k = flush(*x);
        }
        for x in &mut frame[..used] {
            *x = flush(*x);
        }
        self.run(&mut frame[..used]);
    }

    #[inline]
    fn run(&mut self, frame: &mut [f32]) {
        for (i, band) in self.bands.iter_mut().enumerate() {
            let listening = self.listen == Some(i);
            band.process(frame, &self.key, self.sample_rate, listening);
        }
        if let Some(band) = self.listen.and_then(|b| self.bands.get(b)) {
            for (x, heard) in frame.iter_mut().zip(&band.heard) {
                *x = *heard;
            }
        }
    }

    pub fn process_stereo(&mut self, left: &mut [f32], right: &mut [f32]) {
        for (l, r) in left.iter_mut().zip(right) {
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

    fn one(settings: DynamicBand) -> DynamicEq {
        let mut eq = DynamicEq::new(48_000.0, 1, 1);
        eq.set_band(0, settings);
        eq.reset();
        eq
    }

    /// How many dB a steady tone comes out louder.
    fn change(eq: &mut DynamicEq, hz: f32, db: f32) -> f32 {
        let amplitude = 10f32.powf(db / 20.0);
        let mut x = sine(48_000, hz, amplitude);
        eq.process_mono(&mut x);
        gain_to_db(amplitude_at(&x[24_000..], hz) / amplitude)
    }

    #[test]
    fn at_rest_nothing_changes_at_all() {
        let mut eq = one(DynamicBand::default());
        let quiet: Vec<f32> = noise(9_600, 3).iter().map(|v| v * 0.01).collect();
        let mut x = quiet.clone();
        eq.process_mono(&mut x);
        assert_eq!(x, quiet);
        assert_eq!(eq.change_db(0), 0.0);
        // nor before a band is set
        let mut x = noise(9_600, 3);
        DynamicEq::new(48_000.0, 1, 4).process_mono(&mut x);
        assert_eq!(x, noise(9_600, 3));
    }

    #[test]
    fn only_loud_sound_in_the_band_is_turned_down() {
        let band = DynamicBand {
            range_db: -12.0,
            ..Default::default()
        };
        // 9 dB over the threshold at 3:1 is turned down 6
        let got = change(&mut one(band), 1_000.0, -15.0);
        assert!((got + 6.0).abs() < 0.4, "{got}");
        // never more than the range
        let got = change(&mut one(band), 1_000.0, 0.0);
        assert!((got + 12.0).abs() < 0.1, "{got}");
        assert!(change(&mut one(band), 1_000.0, -30.0).abs() < 0.01);
        // two octaves away it hardly notices
        assert!(change(&mut one(band), 250.0, -12.0).abs() < 0.3);
        // while the band is down, a tone elsewhere stays as it was
        let mut x = sine(48_000, 1_000.0, 0.5);
        for (x, y) in x.iter_mut().zip(sine(48_000, 100.0, 0.1)) {
            *x += y;
        }
        one(band).process_mono(&mut x);
        assert!((gain_to_db(amplitude_at(&x[24_000..], 100.0) / 0.1)).abs() < 0.2);
    }

    #[test]
    fn it_can_bring_out_instead_and_shelves_work() {
        let up = DynamicBand {
            hz: 60.0,
            range_db: 4.0,
            ..Default::default()
        };
        assert!((change(&mut one(up), 60.0, -6.0) - 4.0).abs() < 0.1);
        for (shape, inside, outside) in [
            (DynamicShape::LowShelf, 50.0, 5_000.0),
            (DynamicShape::HighShelf, 10_000.0, 100.0),
        ] {
            let band = DynamicBand {
                shape,
                hz: 700.0,
                q: 0.707,
                ..Default::default()
            };
            assert!((change(&mut one(band), inside, -6.0) + 6.0).abs() < 0.2);
            assert!(change(&mut one(band), outside, -6.0).abs() < 0.05);
        }
    }

    #[test]
    fn it_is_an_ordinary_eq_too_and_draws_its_curve() {
        for shape in [
            DynamicShape::Bell,
            DynamicShape::LowShelf,
            DynamicShape::HighShelf,
        ] {
            let mut eq = one(DynamicBand {
                shape,
                gain_db: 9.0,
                range_db: 0.0,
                ..Default::default()
            });
            let middle = if shape == DynamicShape::Bell {
                9.0
            } else {
                4.5
            };
            assert!((eq.response_db(1_000.0) - middle).abs() < 0.01);
            for hz in [200.0, 700.0, 1_000.0, 3_000.0, 12_000.0] {
                let (drawn, got) = (eq.response_db(hz), change(&mut eq, hz, -20.0));
                assert!((drawn - got).abs() < 0.05, "{shape:?} {hz}: {drawn} {got}");
            }
        }
    }

    #[test]
    fn the_gain_holds_still_on_low_notes() {
        let mut eq = one(DynamicBand {
            hz: 50.0,
            range_db: -12.0,
            ..Default::default()
        });
        let mut x = sine(48_000, 50.0, 0.25);
        let (mut low, mut high) = (0.0f32, -99.0f32);
        for (i, x) in x.iter_mut().enumerate() {
            eq.process_frame(std::slice::from_mut(x));
            if i > 24_000 {
                low = low.min(eq.change_db(0));
                high = high.max(eq.change_db(0));
            }
        }
        assert!(high - low < 0.5, "{low} to {high}");
        // so it hardly distorts
        assert!(amplitude_at(&x[24_000..], 150.0) < 0.003 * amplitude_at(&x[24_000..], 50.0));
    }

    #[test]
    fn another_sound_can_drive_it_and_you_can_listen_in() {
        let mut eq = DynamicEq::new(48_000.0, 2, 1);
        eq.set_band(
            0,
            DynamicBand {
                hz: 80.0,
                ..Default::default()
            },
        );
        for v in sine(24_000, 80.0, 0.8) {
            eq.process_frame_keyed(&mut [0.1, 0.1], &[v]);
        }
        assert!(eq.change_db(0) < -5.0);
        eq.set_listen(Some(0));
        let loud = |eq: &mut DynamicEq, hz| {
            eq.reset();
            let (mut l, mut r) = (sine(24_000, hz, 0.5), sine(24_000, hz, 0.5));
            eq.process_stereo(&mut l, &mut r);
            assert!(l == r, "the sides differ");
            amplitude_at(&l[12_000..], hz)
        };
        assert!((loud(&mut eq, 80.0) - 0.5).abs() < 0.02);
        assert!(loud(&mut eq, 2_000.0) < 0.03);
        eq.set_listen(Some(7)); // not there
        assert!(loud(&mut eq, 2_000.0) > 0.49);
    }

    #[test]
    fn moving_a_band_does_not_click_and_nonsense_is_harmless() {
        let mut eq = one(DynamicBand {
            gain_db: 12.0,
            ..Default::default()
        });
        let mut x = sine(48_000, 100.0, 0.1);
        for (n, block) in x.chunks_mut(480).enumerate() {
            eq.set_band(
                0,
                DynamicBand {
                    hz: if n % 2 == 0 { 60.0 } else { 5_000.0 },
                    gain_db: if n % 2 == 0 { 12.0 } else { -12.0 },
                    ..Default::default()
                },
            );
            eq.process_mono(block);
        }
        let jump = x
            .windows(2)
            .map(|w| (w[1] - w[0]).abs())
            .fold(0.0, f32::max);
        assert!(jump < 0.03, "{jump}");
        for v in [f32::NAN, f32::INFINITY, -1e9, 0.0] {
            for shape in [DynamicShape::Bell, DynamicShape::HighShelf] {
                eq.set_band(
                    0,
                    DynamicBand {
                        shape,
                        hz: v,
                        q: v,
                        gain_db: v,
                        range_db: v,
                        threshold_db: v,
                        ratio: v,
                        attack_ms: v,
                        release_ms: v,
                    },
                );
                let mut x = vec![f32::NAN, f32::INFINITY, -1.0, 0.5];
                x.extend(noise(4_800, 1));
                eq.process_mono(&mut x);
                assert!(x.iter().all(|v| v.abs() < 200.0));
            }
        }
    }
}
