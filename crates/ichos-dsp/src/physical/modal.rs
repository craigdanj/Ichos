use super::{HIGH_HZ, Ringing, contact_samples, within};
use crate::fx::flush;
use std::f64::consts::{PI, TAU};

/// One way in which something solid shakes: a pure tone that dies away.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Mode {
    /// Its pitch in Hz.
    pub hz: f32,
    /// Seconds to fade by 60 dB.
    pub decay: f32,
    /// How loud it is: a tap of 1 sets it ringing at this level, and a steady
    /// tone of 1 at its own pitch comes out at it. Below 0 it starts the other
    /// way, which changes how it adds up with its neighbours.
    pub gain: f32,
}

/// The most modes a [`Shape`] has.
pub const MAX_SHAPE_MODES: usize = 17;

/// Something to strike. The shape decides which overtones it has, and so what
/// it sounds like; [`ModalBody::set`] gives it a pitch and a material.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
#[non_exhaustive]
pub enum Shape {
    /// A wooden bar hollowed out underneath, which tunes its overtones to 4 and
    /// 10 times the note: round and warm.
    #[default]
    MarimbaBar,
    /// The same, tuned to 3 and 6 times the note: harder and more hollow.
    XylophoneBar,
    /// A plain bar or tube hanging free: glockenspiel, wind chimes, tubular
    /// bells.
    FreeBar,
    /// A tongue held at one end: kalimba, music box.
    Tongue,
    /// A round skin, whose overtones don't line up with the note at all.
    Drumhead,
    /// A church bell, with the minor third it's known for. It hums an octave
    /// below the note.
    Bell,
    /// A glass or a bowl, ringing round its rim.
    Bowl,
}

/// The bending waves that fit a bar free at both ends, and one held at one end:
/// how many radians of wave fit in its length. Its overtones go by the squares
/// of these.
const FREE_WAVES: [f64; 8] = [
    4.730_04, 7.853_20, 10.995_61, 14.137_17, 17.278_76, 20.420_35, 23.561_94, 26.703_54,
];
const TONGUE_WAVES: [f64; 6] = [
    1.875_10, 4.694_09, 7.854_76, 10.995_54, 14.137_17, 17.278_76,
];

/// Overtones of tuned bars. The maker tunes the first three; those above come
/// out near these.
const MARIMBA: [f64; 6] = [1.0, 4.0, 10.0, 18.5, 28.0, 39.0];
const XYLOPHONE: [f64; 6] = [1.0, 3.0, 6.0, 11.0, 17.0, 24.0];

/// A round skin's shapes: how many lines through the middle stand still, and
/// how many waves (as a zero of the Bessel function for that many lines) fit
/// from the middle to the rim.
const SKIN: [(u32, f64); MAX_SHAPE_MODES] = [
    (0, 2.404_83),
    (1, 3.831_71),
    (2, 5.135_62),
    (0, 5.520_08),
    (3, 6.380_16),
    (1, 7.015_59),
    (4, 7.588_34),
    (2, 8.417_24),
    (0, 8.653_73),
    (5, 8.771_48),
    (3, 9.761_02),
    (6, 9.936_11),
    (1, 10.173_47),
    (4, 11.064_71),
    (7, 11.086_37),
    (2, 11.619_84),
    (0, 11.791_53),
];

/// A church bell's partials against its note, and how loud they are: hum,
/// prime, minor third, fifth, octave, and what's above.
const BELL: [(f64, f64); 10] = [
    (0.5, 0.6),
    (1.0, 0.8),
    (1.2, 0.9),
    (1.5, 0.3),
    (2.0, 1.0),
    (2.5, 0.35),
    (2.67, 0.35),
    (3.0, 0.5),
    (4.17, 0.4),
    (5.43, 0.25),
];

/// How far a free bar moves at `x` along its length (0 to 1) in the shape with
/// `waves` in it, where its ends move by 1.
fn free_bar(waves: f64, x: f64) -> f64 {
    let sigma = (waves.cosh() - waves.cos()) / (waves.sinh() - waves.sin());
    let b = waves * x;
    0.5 * (b.cosh() + b.cos() - sigma * (b.sinh() + b.sin()))
}

/// The same for a tongue, from where it's held to its tip.
fn tongue(waves: f64, x: f64) -> f64 {
    let sigma = (waves.cosh() + waves.cos()) / (waves.sinh() + waves.sin());
    let b = waves * x;
    0.5 * (b.cosh() - b.cos() - sigma * (b.sinh() - b.sin()))
}

/// The Bessel function of the first kind: how a round skin bends from the
/// middle outwards. By its integral, for which 32 steps are plenty this far
/// out.
fn bessel(order: u32, x: f64) -> f64 {
    let steps = 32;
    (0..steps)
        .map(|i| {
            let t = PI * (f64::from(i) + 0.5) / f64::from(steps);
            (f64::from(order) * t - x * t.sin()).cos()
        })
        .sum::<f64>()
        / f64::from(steps)
}

/// What a [`Shape`] is made of and where it's struck.
///
/// | | `decay` | `high_decay` |
/// |---|---|---|
/// | rosewood (the default) | 1.2 | 0.05 |
/// | steel | 6 | 1.5 |
/// | bronze bell | 12 | 1 |
/// | glass | 2 | 0.3 |
/// | drum skin | 0.5 | 0.05 |
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct BodySettings {
    /// Seconds for the note itself to fade by 60 dB, `0.01..=100`.
    pub decay: f32,
    /// Seconds for its highs, at 5 kHz, to fade by 60 dB: short for wood and
    /// skin, long for metal. Longer than `decay` counts as the same.
    pub high_decay: f32,
    /// Where it's struck, from the middle (0) to the edge (1), or for a tongue
    /// from where it's held to its tip. Overtones that stand still there stay
    /// silent. A bell and a bowl are always struck at the rim.
    pub position: f32,
}

impl Default for BodySettings {
    fn default() -> Self {
        Self {
            decay: 1.2,
            high_decay: 0.05,
            position: 0.2,
        }
    }
}

impl Shape {
    /// The modes of this shape for a note of `hz`, and how many there are. For
    /// [`ModalBody::set_modes`], when you want to change some of them first.
    ///
    /// Their gains add up to at most 1.
    pub fn modes(self, hz: f32, settings: BodySettings) -> ([Mode; MAX_SHAPE_MODES], usize) {
        let hz = f64::from(within(hz, 1.0, 100_000.0));
        let struck = f64::from(within(settings.position, 0.0, 1.0));
        // a bar is as long on the other side of its middle
        let along = 0.5 - 0.5 * struck;
        // each one's pitch against the note, how far it moves where it's
        // struck, and how much of it is heard
        let mut found = [(0.0, 0.0, 0.0); MAX_SHAPE_MODES];
        let mut count = 0;
        let mut add = |ratio: f64, moves: f64, heard: f64| {
            found[count] = (ratio, moves, heard);
            count += 1;
        };
        // The finer the pattern a shape shakes in, the less of it is heard: its
        // parts push the air opposite ways and cancel out.
        let heard = |i: usize| 1.0 / (i + 1) as f64;
        match self {
            Self::MarimbaBar | Self::XylophoneBar => {
                let ratios = if self == Self::MarimbaBar {
                    MARIMBA
                } else {
                    XYLOPHONE
                };
                for (i, (ratio, waves)) in ratios.into_iter().zip(FREE_WAVES).enumerate() {
                    add(ratio, free_bar(waves, along), heard(i));
                }
            }
            Self::FreeBar => {
                for (i, waves) in FREE_WAVES.into_iter().enumerate() {
                    let ratio = (waves / FREE_WAVES[0]).powi(2);
                    add(ratio, free_bar(waves, along), heard(i));
                }
            }
            Self::Tongue => {
                for (i, waves) in TONGUE_WAVES.into_iter().enumerate() {
                    let ratio = (waves / TONGUE_WAVES[0]).powi(2);
                    add(ratio, tongue(waves, struck), heard(i));
                }
            }
            Self::Drumhead => {
                for (lines, waves) in SKIN {
                    let ratio = waves / SKIN[0].1;
                    // the rim itself can't move, so stop just short of it
                    add(ratio, bessel(lines, waves * 0.95 * struck), 1.0 / ratio);
                }
            }
            Self::Bell => {
                for (ratio, gain) in BELL {
                    add(ratio, 1.0, gain);
                }
            }
            Self::Bowl => {
                // the rim bends into an oval, a clover and so on
                let rim = |n: f64| n * (n * n - 1.0) / (n * n + 1.0).sqrt();
                for i in 0..6 {
                    add(rim(i as f64 + 2.0) / rim(2.0), 1.0, heard(i));
                }
            }
        }
        // Losses go up with the square of the pitch, as they do in a string:
        // that curve runs through the two fade times given.
        let loss = |seconds: f32| 1.0 / f64::from(seconds);
        let low = loss(within(settings.decay, 0.01, 100.0));
        let high = loss(within(settings.high_decay, 0.001, 100.0)).max(low);
        let high_hz = HIGH_HZ.max(2.0 * hz);
        let rise = (high - low) / (high_hz * high_hz - hz * hz);
        let total: f64 = found.iter().map(|(_, _, heard)| heard).sum();

        let silent = Mode {
            hz: 0.0,
            decay: 1.0,
            gain: 0.0,
        };
        let mut modes = [silent; MAX_SHAPE_MODES];
        for (mode, (ratio, moves, heard)) in modes.iter_mut().zip(&found[..count]) {
            let at = ratio * hz;
            // (a bell's hum is below the note, but never fades slower than 1/4
            // of the note's loss)
            let loss = (low + rise * (at * at - hz * hz)).max(0.25 * low);
            *mode = Mode {
                hz: at as f32,
                decay: (1.0 / loss) as f32,
                gain: (moves * heard / total) as f32,
            };
        }
        (modes, count)
    }
}

/// The body of an acoustic guitar, to put a [`ModelString`](super::ModelString)
/// into: the air in the box, the top and the back.
///
/// These are typical of a full-size guitar, not taken from any one. The box
/// adds to the strings rather than replacing them:
///
/// ```
/// use ichos_dsp::physical::{ModalBody, ModelString, StringSettings, guitar_body};
///
/// let mut string = ModelString::new(48_000.0, 80.0);
/// let mut body = ModalBody::new(48_000.0, 16);
/// string.set(110.0, StringSettings::default());
/// body.set_modes(&guitar_body());
/// string.pluck(0.8, 0.5);
/// for _ in 0..512 {
///     let dry = string.process(0.0);
///     let out = 0.5 * dry + 0.5 * body.process(dry);
///     # assert!(out.is_finite());
/// }
/// ```
pub fn guitar_body() -> [Mode; 16] {
    [
        (100.0, 0.30, 1.25),  // the air in the box, through the sound hole
        (195.0, 0.22, 2.00),  // the top as a whole, in and out
        (228.0, 0.22, -1.12), // the back
        (285.0, 0.20, 0.88),  // the top, one side against the other
        (372.0, 0.16, -1.00),
        (418.0, 0.14, 0.88),
        (465.0, 0.13, -0.75),
        (550.0, 0.11, 0.88),
        (640.0, 0.10, -0.75),
        (745.0, 0.09, 0.75),
        (870.0, 0.08, -0.70),
        (1_020.0, 0.07, 0.65),
        (1_210.0, 0.06, -0.60),
        (1_460.0, 0.05, 0.55),
        (1_780.0, 0.04, -0.50),
        (2_180.0, 0.03, 0.45),
    ]
    .map(|(hz, decay, gain)| Mode { hz, decay, gain })
}

/// Modes that are worked out at the same time.
const LANES: usize = 8;

/// Eight modes side by side, so the processor does them all in one go.
///
/// Each is a point going round a circle that shrinks: how fast it turns is the
/// pitch, how fast the circle shrinks is the decay, and its height is the
/// sound. That form stays exact for low notes and doesn't click when the pitch
/// changes.
#[derive(Debug, Clone, Copy, Default)]
struct Lanes {
    x: [f32; LANES],
    y: [f32; LANES],
    /// One step round the circle.
    cos: [f32; LANES],
    sin: [f32; LANES],
    /// How much of a tap, and of a sound fed in, gets through.
    tap: [f32; LANES],
    feed: [f32; LANES],
}

impl Lanes {
    #[inline]
    fn next_sample(&mut self, tap: f32, feed: f32) -> f32 {
        let mut out = 0.0;
        let mut y = [0.0f32; LANES];
        for i in 0..LANES {
            let x = self.x[i] * self.cos[i] - self.y[i] * self.sin[i];
            y[i] = self.x[i] * self.sin[i] + self.y[i] * self.cos[i];
            self.x[i] = x + tap * self.tap[i] + feed * self.feed[i];
        }
        self.y = y;
        for v in y {
            out += v;
        }
        out
    }
}

/// Something solid that rings when it's struck: a bar, a bell, a drum, or the
/// body of an instrument that rings along with its strings.
///
/// It's a set of [`Mode`]s, each a tone that dies away in its own time. Take
/// them from a [`Shape`], or list your own.
///
/// ```
/// use ichos_dsp::physical::{BodySettings, ModalBody, Shape};
///
/// let mut bar = ModalBody::new(48_000.0, 17);
/// bar.set(Shape::MarimbaBar, 220.0, BodySettings::default());
/// bar.strike(0.8, 0.3); // fairly loud, with a soft mallet
/// let mut out = [0.0f32; 512];
/// for x in &mut out {
///     *x = bar.process(0.0);
/// }
/// assert!(bar.is_active());
/// ```
#[derive(Debug, Clone)]
pub struct ModalBody {
    sample_rate: f64,
    modes: Vec<Mode>,
    count: usize,
    /// Seconds given to `damp`, until the next `set`.
    damped: Option<f32>,
    lanes: Vec<Lanes>,
    /// The push of the mallet: its height, length and age in samples.
    push: Option<(f64, f64, f64)>,
    ringing: Ringing,
}

impl ModalBody {
    /// A silent body with room for `max_modes` modes ([`MAX_SHAPE_MODES`] holds
    /// any [`Shape`]). Allocates; call off the audio thread.
    pub fn new(sample_rate: f64, max_modes: usize) -> Self {
        let sample_rate = sample_rate.max(1_000.0);
        let silent = Mode {
            hz: 0.0,
            decay: 1.0,
            gain: 0.0,
        };
        Self {
            sample_rate,
            modes: vec![silent; max_modes],
            count: 0,
            damped: None,
            lanes: vec![Lanes::default(); max_modes.div_ceil(LANES)],
            push: None,
            // the lowest note there is to wait for
            ringing: Ringing::new(sample_rate, 20.0),
        }
    }

    /// Makes it a `shape` that sounds at `hz`, lifting any
    /// [`damp`](Self::damp)ing. It keeps ringing if it was.
    pub fn set(&mut self, shape: Shape, hz: f32, settings: BodySettings) {
        let (modes, count) = shape.modes(hz, settings);
        self.set_modes(&modes[..count]);
    }

    /// Gives it these modes, as many as it has room for, lifting any
    /// [`damp`](Self::damp)ing. Those too high for the sample rate stay silent.
    pub fn set_modes(&mut self, modes: &[Mode]) {
        self.count = modes.len().min(self.modes.len());
        self.modes[..self.count].copy_from_slice(&modes[..self.count]);
        self.damped = None;
        self.update();
    }

    /// Its modes now.
    pub fn modes(&self) -> &[Mode] {
        &self.modes[..self.count]
    }

    /// Works out each mode's step round the circle.
    fn update(&mut self) {
        let most = self.damped.unwrap_or(f32::INFINITY);
        for (i, lanes) in self.lanes.iter_mut().enumerate() {
            for j in 0..LANES {
                let mode = self.modes[..self.count].get(i * LANES + j);
                let heard = mode.filter(|m| {
                    m.gain.is_finite() && m.hz > 0.0 && f64::from(m.hz) < 0.45 * self.sample_rate
                });
                let Some(mode) = heard else {
                    // stop it, or it would stay as it is for ever
                    lanes.cos[j] = 0.0;
                    lanes.sin[j] = 0.0;
                    lanes.tap[j] = 0.0;
                    lanes.feed[j] = 0.0;
                    continue;
                };
                let seconds = f64::from(within(mode.decay.min(most), 0.001, 1_000.0));
                // -60 dB is a factor of a thousand over that time
                let shrink = 10f64.powf(-3.0 / (seconds * self.sample_rate));
                let (sin, cos) = (TAU * f64::from(mode.hz) / self.sample_rate).sin_cos();
                lanes.cos[j] = (shrink * cos) as f32;
                lanes.sin[j] = (shrink * sin) as f32;
                lanes.tap[j] = mode.gain;
                // A tone at its own pitch builds up until it gains as much as
                // it loses, at 1 / (2·loss) times what goes in: undo that.
                lanes.feed[j] = (2.0 * (1.0 - shrink)) as f32 * mode.gain;
            }
        }
    }

    /// Strikes it: `velocity` from 0 to 1, and `hardness` from a soft wool
    /// mallet (0) to metal (1), which sets off more highs.
    pub fn strike(&mut self, velocity: f32, hardness: f32) {
        let contact = contact_samples(hardness, self.sample_rate);
        // The push is as strong in all however long it lasts, so the lowest
        // tones stay as loud whatever the mallet: half its length times its
        // height comes to the velocity.
        let height = f64::from(within(velocity, 0.0, 1.0)) * 2.0 / contact;
        self.push = Some((height, contact, 0.0));
    }

    /// Stops it as a hand does: from here everything fades by 60 dB in
    /// `seconds`, or faster where it did already. Setting it anew lifts it.
    pub fn damp(&mut self, seconds: f32) {
        self.damped = Some(seconds.max(0.001));
        self.update();
    }

    /// Whether it still sounds (above -100 dBFS): when it doesn't, the voice is
    /// free.
    pub fn is_active(&self) -> bool {
        self.push.is_some() || self.ringing.is_active()
    }

    /// Silences it at once.
    pub fn reset(&mut self) {
        for lanes in &mut self.lanes {
            lanes.x = [0.0; LANES];
            lanes.y = [0.0; LANES];
        }
        self.push = None;
        self.ringing.reset();
    }

    /// The next sample. `x` is a sound that makes it ring along, such as the
    /// strings on an instrument's body: 0 for none.
    #[inline]
    pub fn process(&mut self, x: f32) -> f32 {
        let x = flush(x);
        let mut tap = 0.0;
        if let Some((height, contact, age)) = &mut self.push {
            tap = (*height * (0.5 - 0.5 * (TAU * *age / *contact).cos())) as f32;
            *age += 1.0;
            if *age >= *contact {
                self.push = None;
            }
        }
        if x == 0.0 && tap == 0.0 && !self.is_active() {
            // Rung out: stop here. It saves the work, and numbers too small to
            // matter would slow the processor down.
            if self.lanes.iter().any(|l| l.y != [0.0; LANES]) {
                self.reset();
            }
            return 0.0;
        }
        let used = self.count.div_ceil(LANES);
        let out: f32 = self.lanes[..used]
            .iter_mut()
            .map(|lanes| lanes.next_sample(tap, x))
            .sum();
        // a low tone takes a moment to come up, so what goes in counts too
        self.ringing.follow(out.abs().max(tap).max(x.abs()));
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fx::amplitude_at;

    fn struck(shape: Shape, hz: f32, settings: BodySettings, hardness: f32) -> Vec<f32> {
        let mut body = ModalBody::new(48_000.0, MAX_SHAPE_MODES);
        body.set(shape, hz, settings);
        body.strike(1.0, hardness);
        (0..24_000).map(|_| body.process(0.0)).collect()
    }

    fn ratios(shape: Shape) -> Vec<f32> {
        let (modes, count) = shape.modes(100.0, BodySettings::default());
        modes[..count].iter().map(|m| m.hz / 100.0).collect()
    }

    #[test]
    fn shapes_have_the_overtones_physics_gives_them() {
        // textbook ratios, to three figures
        for (shape, want) in [
            (Shape::MarimbaBar, [1.0, 4.0, 10.0]),
            (Shape::FreeBar, [1.0, 2.757, 5.404]),
            (Shape::Tongue, [1.0, 6.267, 17.55]),
            (Shape::Drumhead, [1.0, 1.593, 2.136]),
            (Shape::Bowl, [1.0, 2.828, 5.423]),
        ] {
            for (got, want) in ratios(shape).iter().zip(want) {
                assert!((got / want - 1.0).abs() < 1e-3, "{shape:?}: {got} {want}");
            }
        }
        // a strong minor third
        assert!(ratios(Shape::Bell).contains(&1.2));
    }

    #[test]
    fn it_sounds_at_its_modes() {
        let settings = BodySettings {
            decay: 100.0,
            high_decay: 100.0,
            ..Default::default()
        };
        let x = struck(Shape::FreeBar, 400.0, settings, 1.0);
        let (modes, count) = Shape::FreeBar.modes(400.0, settings);
        for m in &modes[..count.min(4)] {
            // the hardest mallet still softens the highs a little
            let got = amplitude_at(&x, m.hz);
            assert!((got / m.gain.abs() - 1.0).abs() < 0.1, "{m:?}: {got}");
        }
        assert!(amplitude_at(&x, 700.0) < 1e-3);
    }

    #[test]
    fn where_it_is_struck_silences_overtones() {
        let at = |shape: Shape, position| {
            let settings = BodySettings {
                position,
                ..Default::default()
            };
            shape.modes(100.0, settings).0.map(|m| m.gain.abs())
        };
        // the middle of a bar doesn't move in its second shape
        let bar = at(Shape::FreeBar, 0.0);
        assert!(bar[0] > 0.1 && bar[1] < 1e-6 && bar[2] > 0.05, "{bar:?}");
        // a drum struck in the middle has only the round shapes left
        let drum = at(Shape::Drumhead, 0.0);
        for (gain, (lines, _)) in drum.iter().zip(SKIN) {
            assert_eq!(*gain > 1e-6, lines == 0, "{lines} {gain}");
        }
        assert!(at(Shape::Drumhead, 0.6)[1] > 0.02);
        // a bar held at one end moves most at the tip
        assert!(at(Shape::Tongue, 1.0)[0] > 5.0 * at(Shape::Tongue, 0.3)[0]);
    }

    #[test]
    fn it_fades_in_the_time_asked() {
        let settings = BodySettings {
            decay: 0.8,
            high_decay: 0.2,
            position: 0.0,
        };
        // the third overtone of this one is at 5 kHz
        let hz = 5_000.0 / 5.403_9;
        let x = struck(Shape::FreeBar, hz, settings, 1.0);
        for (at, seconds) in [(hz, 0.8), (5_000.0, 0.2)] {
            // whole tenths of a second hold whole waves near enough
            let early = amplitude_at(&x[480..5_280], at);
            let late = amplitude_at(&x[5_280..10_080], at);
            let got = 0.1 * 60.0 / (20.0 * (early / late).log10());
            assert!((got / seconds - 1.0).abs() < 0.06, "{at} Hz: {got} s");
        }
    }

    #[test]
    fn a_soft_mallet_is_duller_but_as_loud_below() {
        let hard = struck(Shape::MarimbaBar, 200.0, BodySettings::default(), 0.9);
        let soft = struck(Shape::MarimbaBar, 200.0, BodySettings::default(), 0.1);
        let ratio = |hz| amplitude_at(&hard, hz) / amplitude_at(&soft, hz);
        assert!((ratio(200.0) - 1.0).abs() < 0.2, "{}", ratio(200.0));
        assert!(ratio(2_000.0) > 5.0, "{}", ratio(2_000.0));
    }

    #[test]
    fn it_rings_along_as_loud_at_any_sample_rate() {
        for sr in [44_100.0, 96_000.0] {
            let mut body = ModalBody::new(sr, 1);
            body.set_modes(&[Mode {
                hz: 200.0,
                decay: 0.2,
                gain: 0.7,
            }]);
            let loud = |body: &mut ModalBody, hz: f64| {
                body.reset();
                (0..sr as usize)
                    .map(|i| body.process((TAU * hz / sr * i as f64).sin() as f32).abs())
                    .skip(sr as usize / 2)
                    .fold(0.0, f32::max)
            };
            assert!((loud(&mut body, 200.0) - 0.7).abs() < 0.01);
            assert!(loud(&mut body, 400.0) < 0.05);
        }
    }

    #[test]
    fn a_hand_stops_it_and_the_voice_ends() {
        let mut bell = ModalBody::new(48_000.0, MAX_SHAPE_MODES);
        assert!(!bell.is_active());
        let bronze = BodySettings {
            decay: 12.0,
            high_decay: 1.0,
            position: 1.0,
        };
        bell.set(Shape::Bell, 60.0, bronze);
        bell.strike(0.5, 0.5);
        for _ in 0..96_000 {
            bell.process(0.0);
            assert!(bell.is_active());
        }
        bell.damp(0.1);
        for _ in 0..24_000 {
            bell.process(0.0);
        }
        assert!(!bell.is_active());
        assert_eq!(bell.process(0.0), 0.0);
    }

    #[test]
    fn it_survives_anything() {
        for sr in [8_000.0, 192_000.0] {
            let mut body = ModalBody::new(sr, 12);
            for hz in [0.0, 1_000.0, f32::INFINITY, f32::NAN] {
                for v in [0.0, 1.0, 1e9, f32::NAN] {
                    let settings = BodySettings {
                        decay: v,
                        high_decay: v,
                        position: v,
                    };
                    for shape in [Shape::Drumhead, Shape::Bell, Shape::Tongue] {
                        body.set(shape, hz, settings);
                        body.strike(v, v);
                        for x in [f32::NAN, f32::INFINITY, 1.0] {
                            body.process(x);
                        }
                        assert!((0..2_000).all(|_| body.process(0.0).abs() < 100.0));
                    }
                    let odd = Mode {
                        hz,
                        decay: v,
                        gain: v.min(1.0),
                    };
                    body.set_modes(&[odd; 20]);
                    assert_eq!(body.modes().len(), 12);
                    body.strike(1.0, 0.5);
                    assert!((0..2_000).all(|_| body.process(0.0).abs() < 100.0));
                }
            }
        }
    }
}
