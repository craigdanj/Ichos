use super::{LoopLoss, LoopTap, within};
use crate::{DcBlocker, DelayLine, fx::flush};
use std::f64::consts::TAU;

/// What a [`Tube`]'s near end, where the player is, does to a wave.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
#[non_exhaustive]
pub enum TubeMouth {
    /// Shut by a mouthpiece, as on a clarinet: play it with a [`Reed`]. It
    /// sounds an octave lower than an open tube as long, hollow, with mostly
    /// odd overtones.
    #[default]
    Closed,
    /// Open to the air, as on a flute: play it with a [`Jet`].
    Open,
}

/// What a [`Tube`] is like.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct TubeSettings {
    /// Where waves start to leave by the far end instead of turning back, in
    /// Hz: `200..=20000`. Lower is mellower and speaks more easily; a
    /// clarinet's is about 1500. Notes near it or above hardly speak, so raise
    /// it for a high part.
    pub bell_hz: f32,
    /// How much is lost along the way, `0..=0.5` of each round trip. More is
    /// duller, and harder to blow.
    pub loss: f32,
}

impl Default for TubeSettings {
    fn default() -> Self {
        Self {
            bell_hz: 1_500.0,
            loss: 0.05,
        }
    }
}

/// A column of air with an open far end, to be blown with a [`Reed`] or a
/// [`Jet`], or fed with any sound to ring like a pipe.
///
/// A push of air runs down the tube. At the open end it bursts out, and that
/// sends a pull back up. The player's end meets it and answers, and so on: if
/// the answer is strong enough, the tube sings.
///
/// ```
/// use ichos_dsp::physical::{Reed, Tube, TubeMouth, TubeSettings};
///
/// let mut tube = Tube::new(48_000.0, TubeMouth::Closed, 100.0);
/// let mut reed = Reed::new(48_000.0);
/// tube.set(220.0, TubeSettings::default());
/// tube.set_answer_delay(reed.delay()); // in tune with this reed
///
/// let mut loudest = 0.0f32;
/// for n in 0..24_000 {
///     let breath = 0.6 * (n as f32 / 960.0).min(1.0); // blown in over 20 ms
///     // the reed hears what comes back and answers it
///     let x = tube.process(|back| reed.play(breath, back));
///     loudest = loudest.max(x.abs());
/// }
/// assert!(loudest > 0.05);
/// ```
#[derive(Debug, Clone)]
pub struct Tube {
    sample_rate: f64,
    mouth: TubeMouth,
    lowest_hz: f64,
    hz: f64,
    settings: TubeSettings,
    /// How long the player's end holds a wave up, in samples.
    answer_delay: f64,
    /// The way down and back, less what the filter takes.
    line: DelayLine,
    tap: LoopTap,
    /// What turns back at the far end.
    bell: LoopLoss,
}

impl Tube {
    /// A silent tube which can be tuned down to `lowest_hz` (10 or more).
    /// Allocates; call off the audio thread.
    pub fn new(sample_rate: f64, mouth: TubeMouth, lowest_hz: f32) -> Self {
        let sample_rate = sample_rate.max(1_000.0);
        let lowest_hz = f64::from(within(lowest_hz, 10.0, 1e6));
        let mut tube = Self {
            sample_rate,
            mouth,
            lowest_hz,
            hz: 0.0,
            settings: TubeSettings::default(),
            answer_delay: 0.0,
            line: DelayLine::new((sample_rate / lowest_hz) as usize + super::TAPS),
            tap: LoopTap::default(),
            bell: LoopLoss::default(),
        };
        tube.set(220.0, TubeSettings::default());
        tube
    }

    /// Makes the tube the length for `hz` and gives it its character. Values
    /// outside their range are brought into it. Changes of note are smooth, as
    /// when a finger closes a hole.
    pub fn set(&mut self, hz: f32, settings: TubeSettings) {
        self.settings = TubeSettings {
            bell_hz: within(settings.bell_hz, 200.0, 20_000.0),
            loss: within(settings.loss, 0.0, 0.5),
        };
        // a one-pole low-pass that is 3 dB down at `bell_hz`
        let w =
            TAU * f64::from(self.settings.bell_hz).min(0.45 * self.sample_rate) / self.sample_rate;
        let c = 2.0 - w.cos();
        let keep = c - (c * c - 1.0).sqrt();
        let gain = 1.0 - f64::from(self.settings.loss);
        self.bell.keep = keep as f32;
        self.bell.direct = (gain.min(super::MOST_GAIN) * (1.0 - keep)) as f32;
        self.hz = self.playable(hz);
        self.tune();
    }

    /// Takes the time the player's end holds each wave up off the tube, so the
    /// note is in tune: give it [`Reed::delay`]. A [`Jet`] needs none.
    pub fn set_answer_delay(&mut self, samples: f32) {
        self.answer_delay = f64::from(within(samples, 0.0, 100.0));
        self.tune();
    }

    /// Moves the pitch, for bends, slides and vibrato. Cheap enough for every
    /// sample.
    pub fn set_frequency(&mut self, hz: f32) {
        let hz = self.playable(hz);
        if hz != self.hz {
            self.hz = hz;
            self.tune();
        }
    }

    fn playable(&self, hz: f32) -> f64 {
        // this leaves the loop room for its filter, even going half way round
        let highest = 0.0625 * self.sample_rate;
        f64::from(within(hz, self.lowest_hz as f32, highest as f32))
    }

    fn tune(&mut self) {
        // The far end turns every wave over. An open mouth turns it over again,
        // so one trip is one wave. A closed one doesn't, so it takes two trips.
        let trip = match self.mouth {
            TubeMouth::Closed => 0.5 * self.sample_rate / self.hz,
            TubeMouth::Open => self.sample_rate / self.hz,
        };
        let held_up = self.bell.delay(TAU * self.hz / self.sample_rate) + self.answer_delay;
        self.tap.set_delay(trip - held_up);
    }

    /// The pitch in Hz.
    pub fn frequency(&self) -> f32 {
        self.hz as f32
    }

    /// Silences it at once.
    pub fn reset(&mut self) {
        self.line.clear();
        self.bell.last = 0.0;
    }

    /// The next sample of the sound outside. `answer` is given the wave that
    /// comes back to the player's end and returns the one that sets off again.
    #[inline]
    pub fn process(&mut self, answer: impl FnOnce(f32) -> f32) -> f32 {
        let wave = self.tap.read(&self.line);
        let back = self.bell.process(wave);
        self.line.push(flush(answer(-back)));
        // what doesn't turn back gets out: mostly the highs, which is why an
        // instrument sounds brighter than the inside of its tube
        wave - back
    }
}

/// A single reed, as on a clarinet: blow through it into a
/// [closed](TubeMouth::Closed) [`Tube`].
///
/// It's a springy valve. Breath pushes it towards shut, and the wave coming
/// back up the tube pushes it open or shut in turn, so it lets air in just when
/// that helps the wave along.
///
/// Pressures are measured against the one that shuts the reed: at a `breath` of
/// 1 it's about to close for good. How that goes:
///
/// | `breath` | |
/// |---|---|
/// | below about 0.4 | only air |
/// | 0.4 to 0.5 | soft and round |
/// | 0.5 to 1 | fuller, then bright and loud as the reed beats shut |
/// | well above 1 | choked |
#[derive(Debug, Clone)]
pub struct Reed {
    sample_rate: f64,
    opening: f32,
    /// The spring: how hard it pulls, and what brakes it, per sample.
    pull: f32,
    brake: f32,
    /// How far open the reed is, and how fast it moves. 1 is at rest.
    gap: f32,
    speed: f32,
}

impl Reed {
    /// One with the usual opening (0.35) that springs back at 2.5 kHz.
    pub fn new(sample_rate: f64) -> Self {
        let mut reed = Self {
            sample_rate: sample_rate.max(1_000.0),
            opening: 0.35,
            pull: 0.0,
            brake: 0.0,
            gap: 1.0,
            speed: 0.0,
        };
        reed.set_spring(2_500.0);
        reed
    }

    /// How much air it lets through, `0.05..=1`: the player's grip on it.
    /// Loose (high) speaks sooner and is brighter and rougher.
    pub fn set_opening(&mut self, opening: f32) {
        self.opening = within(opening, 0.05, 1.0);
    }

    /// The frequency the reed itself would flutter at, `500..=5000` Hz. Lower is
    /// a softer reed and a darker sound.
    pub fn set_spring(&mut self, hz: f32) {
        let hz = f64::from(within(hz, 500.0, 5_000.0)).min(0.12 * self.sample_rate);
        let w = TAU * hz / self.sample_rate;
        self.pull = (w * w) as f32;
        // the lip on the reed damps it well
        self.brake = w as f32;
    }

    /// How long it holds up a wave it answers, in samples, since it has to move
    /// first: give it to [`Tube::set_answer_delay`]. It depends a little on the
    /// breath and the note, so notes still stray by up to 10 cents, sharper
    /// when loud and flatter at the top, as players know.
    pub fn delay(&self) -> f32 {
        1.25 * self.opening / self.brake
    }

    /// Lets it spring back to rest.
    pub fn reset(&mut self) {
        self.gap = 1.0;
        self.speed = 0.0;
    }

    /// Blows at `breath` while the wave `arriving` comes back up the tube, and
    /// returns the wave that goes down it.
    #[inline]
    pub fn play(&mut self, breath: f32, arriving: f32) -> f32 {
        let breath = flush(breath);
        // How much air gets through the gap goes by the root of the pressure
        // across it. That pressure in turn depends on the air that gets
        // through, since air pushed into the tube raises the pressure there by
        // as much. With `d` the pressure across a shut reed and `w` the gap,
        //     flow = w·√(d - flow)
        // which is a quadratic: no need to guess and repeat.
        let w = self.opening * self.gap.max(0.0);
        let d = breath - 2.0 * arriving;
        let flow = 0.5 * w * ((w * w + 4.0 * d.abs()).sqrt() - w);
        let flow = flow.copysign(d);
        // the pressure across the reed bends it towards shut against its spring
        let inside = 2.0 * arriving + flow;
        let rest = 1.0 - (breath - inside);
        self.speed += self.pull * (rest - self.gap) - self.brake * self.speed;
        self.gap = flush(self.gap + self.speed);
        self.speed = flush(self.speed);
        arriving + flow
    }
}

/// A jet of air blown across an edge, as on a flute, a recorder or an organ
/// pipe: play an [open](TubeMouth::Open) [`Tube`] with it.
///
/// The jet takes a moment to cross from the lips to the edge. The wave in the
/// tube sways it as it sets off, and it arrives swaying into the tube and out
/// again. When the crossing takes half a wave, each push comes at the right
/// time. Blow harder and it crosses sooner: the pitch rises a little, then
/// jumps up an octave, as on the real thing.
///
/// | `breath` | |
/// |---|---|
/// | below about 0.4 | only air |
/// | 0.4 to 0.7 | the note, in tune at 0.5 and 20 cents sharper at 0.6 |
/// | above about 0.8 | the octave above |
///
/// A flute is a good part wind, so add a little noise to the breath.
///
/// ```
/// use ichos_dsp::{Noise, NoiseColor};
/// use ichos_dsp::physical::{Jet, Tube, TubeMouth, TubeSettings};
///
/// let mut tube = Tube::new(48_000.0, TubeMouth::Open, 200.0);
/// let mut jet = Jet::new(48_000.0, 200.0);
/// let mut wind = Noise::new(NoiseColor::Pink, 48_000.0);
/// tube.set(440.0, TubeSettings { bell_hz: 3_000.0, loss: 0.05 });
/// jet.set_frequency(440.0); // the player's lips follow the note
///
/// let mut loudest = 0.0f32;
/// for n in 0..24_000 {
///     let breath = 0.5 * (n as f32 / 1_440.0).min(1.0); // blown in over 30 ms
///     let breath = breath * (1.0 + 0.2 * wind.next_sample());
///     let x = tube.process(|back| jet.play(breath, back));
///     loudest = loudest.max(x.abs());
/// }
/// assert!(loudest > 0.02);
/// ```
#[derive(Debug, Clone)]
pub struct Jet {
    sample_rate: f64,
    lowest_hz: f64,
    /// The wave on its way across, from the lips to the edge.
    crossing: DelayLine,
    /// Samples it takes at a breath of 1.
    fastest: f32,
    aim: f32,
    steady: DcBlocker,
}

/// How far the wave in the tube sways the jet.
const SWAY: f32 = 2.5;
/// How strong a push it gives the air inside.
const PUSH: f32 = 0.25;
/// How much of a wave an open mouth turns back.
const TURNED_BACK: f32 = 0.95;

impl Jet {
    /// One for notes down to `lowest_hz`. Allocates; call off the audio thread.
    pub fn new(sample_rate: f64, lowest_hz: f32) -> Self {
        let sample_rate = sample_rate.max(1_000.0);
        let lowest_hz = f64::from(within(lowest_hz, 10.0, 1e6));
        // at the softest breath the crossing takes two and a half waves
        let mut jet = Self {
            sample_rate,
            lowest_hz,
            crossing: DelayLine::new((2.5 * sample_rate / lowest_hz) as usize + 2),
            fastest: 0.0,
            aim: 0.4,
            steady: DcBlocker::new(sample_rate),
        };
        jet.set_frequency(440.0);
        jet
    }

    /// Sets the lips for a note: give it the tube's frequency. An octave more
    /// makes it jump up without blowing harder.
    pub fn set_frequency(&mut self, hz: f32) {
        let hz = f64::from(within(hz, self.lowest_hz as f32, 20_000.0));
        // a quarter of a wave at a breath of 1, and so half a wave at 0.5
        self.fastest = (0.25 * self.sample_rate / hz) as f32;
    }

    /// Where the jet meets the edge, `-1..=1`. In the middle (0) it's hollow,
    /// with odd overtones; to either side the even ones fill it out.
    /// Default 0.4.
    pub fn set_aim(&mut self, aim: f32) {
        self.aim = within(aim, -1.0, 1.0);
    }

    /// Clears the air.
    pub fn reset(&mut self) {
        self.crossing.clear();
        self.steady.reset();
    }

    /// Blows at `breath` while the wave `arriving` comes back up the tube, and
    /// returns the wave that goes down it.
    #[inline]
    pub fn play(&mut self, breath: f32, arriving: f32) -> f32 {
        let breath = within(breath, 0.0, 2.0);
        self.crossing.push(flush(arriving));
        let sway = self.crossing.read(self.fastest / breath.max(0.1));
        // The jet can only swing all the way in or all the way out. The harder
        // it's blown, the more it carries.
        let push = PUSH * breath * (SWAY * sway + self.aim).tanh();
        // the open mouth turns the wave over, and the jet adds its push, less
        // the steady wind, which only blows through
        self.steady.process(push) - TURNED_BACK * arriving
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fx::amplitude_at;

    const SR: f64 = 48_000.0;

    /// How many cents a steady sound is off `near`, by when it best matches
    /// itself later.
    fn pitch(x: &[f32], near: f64) -> f64 {
        let n = x.len() / 2;
        let score = |lag: f64| {
            let whole = lag as usize;
            let t = (lag - lag.floor()) as f32;
            (0..n)
                .map(|i| {
                    let later = x[i + whole] + t * (x[i + whole + 1] - x[i + whole]);
                    f64::from((x[i] - later).powi(2))
                })
                .sum::<f64>()
        };
        // several waves later, for a finer reading
        let waves = 8.0;
        let mut best = (f64::MAX, 0.0);
        let mut c = -80.0;
        while c <= 80.0 {
            let hz = near * 2f64.powf(c / 1200.0);
            let s = score(waves * SR / hz);
            if s < best.0 {
                best = (s, c);
            }
            c += 0.5;
        }
        best.1
    }

    fn clarinet(hz: f32, breath: f32, settings: TubeSettings) -> Vec<f32> {
        let mut tube = Tube::new(SR, TubeMouth::Closed, 50.0);
        let mut reed = Reed::new(SR);
        tube.set(hz, settings);
        tube.set_answer_delay(reed.delay());
        let x: Vec<f32> = (0..48_000)
            .map(|n| {
                let b = breath * (n as f32 / 960.0).min(1.0);
                tube.process(|back| reed.play(b, back))
            })
            .collect();
        x[24_000..].to_vec()
    }

    fn flute(hz: f32, breath: f32, settings: TubeSettings) -> Vec<f32> {
        let mut tube = Tube::new(SR, TubeMouth::Open, 50.0);
        let mut jet = Jet::new(SR, 50.0);
        tube.set(hz, settings);
        jet.set_frequency(hz);
        let x: Vec<f32> = (0..96_000)
            .map(|n| {
                let b = breath * (n as f32 / 1_440.0).min(1.0);
                tube.process(|back| jet.play(b, back))
            })
            .collect();
        x[72_000..].to_vec()
    }

    fn peak(x: &[f32]) -> f32 {
        x.iter().fold(0.0, |m, v| m.max(v.abs()))
    }

    /// How loud the first six overtones of a steady `x` are, the loudest within
    /// 40 cents of where each belongs.
    fn overtones(x: &[f32], hz: f32) -> [f32; 6] {
        std::array::from_fn(|k| {
            (-8..=8)
                .map(|c| hz * (k + 1) as f32 * 2f32.powf(c as f32 / 240.0))
                .map(|hz| amplitude_at(&x[..9_600], hz))
                .fold(0.0, f32::max)
        })
    }

    #[test]
    fn a_reed_is_in_tune_and_hollow() {
        for hz in [65.4f32, 146.8, 293.7, 587.3, 1_174.7] {
            let settings = TubeSettings {
                bell_hz: (4.0 * hz).max(1_500.0),
                ..Default::default()
            };
            let x = clarinet(hz, 0.6, settings);
            let off = pitch(&x, f64::from(hz));
            assert!(off.abs() < 12.0, "{hz} Hz: {off} cents");
            assert!(peak(&x) > 0.05, "{hz} Hz: {}", peak(&x));
        }
        // a tube shut at one end has mostly odd overtones
        let [one, two, three, four, five, _] =
            overtones(&clarinet(220.0, 0.6, TubeSettings::default()), 220.0);
        assert!(one > 5.0 * two && three > 5.0 * two && five > 3.0 * four);
    }

    #[test]
    fn a_reed_needs_breath_but_not_too_much() {
        let loud = |breath| peak(&clarinet(220.0, breath, TubeSettings::default()));
        assert!(loud(0.3) < 0.01, "{}", loud(0.3));
        assert!(loud(0.45) > 0.05, "{}", loud(0.45));
        assert!(loud(0.8) > 1.3 * loud(0.5));
        assert!(loud(1.5) < 0.01, "{}", loud(1.5));
    }

    #[test]
    fn a_jet_is_in_tune_and_jumps_an_octave() {
        let settings = TubeSettings {
            bell_hz: 3_000.0,
            ..Default::default()
        };
        for hz in [65.4f32, 261.6, 523.3, 1_046.5, 2_093.0] {
            let settings = TubeSettings {
                bell_hz: (4.0 * hz).max(3_000.0),
                ..settings
            };
            let x = flute(hz, 0.5, settings);
            let off = pitch(&x, f64::from(hz));
            assert!(off.abs() < 6.0, "{hz} Hz: {off} cents");
            assert!(peak(&x) > 0.05, "{hz} Hz: {}", peak(&x));
        }
        assert!(peak(&flute(440.0, 0.25, settings)) < 0.01);
        let [one, two, ..] = overtones(&flute(440.0, 0.55, settings), 440.0);
        assert!(one > 5.0 * two, "{one} {two}");
        let [one, two, ..] = overtones(&flute(440.0, 1.0, settings), 440.0);
        assert!(two > 20.0 * one, "{one} {two}");
    }

    #[test]
    fn a_tube_rings_like_a_pipe() {
        // a click in a closed tube comes back as odd overtones only
        let mut tube = Tube::new(SR, TubeMouth::Closed, 50.0);
        tube.set(
            200.0,
            TubeSettings {
                bell_hz: 20_000.0,
                loss: 0.01,
            },
        );
        let mut click = 1.0;
        let x: Vec<f32> = (0..9_600)
            .map(|_| tube.process(|back| back + std::mem::take(&mut click)))
            .collect();
        let at = |hz| amplitude_at(&x, hz);
        assert!(at(200.0) > 50.0 * at(400.0) && at(600.0) > 50.0 * at(400.0));
        tube.reset();
        assert_eq!(tube.process(|back| back), 0.0);
    }

    #[test]
    fn they_survive_anything() {
        for sr in [8_000.0, 44_100.0, 192_000.0] {
            for hz in [0.0, 1_000.0, f32::INFINITY, f32::NAN] {
                for v in [0.0, 1.0, 1e9, f32::NAN] {
                    let settings = TubeSettings {
                        bell_hz: v,
                        loss: v,
                    };
                    let mut closed = Tube::new(sr, TubeMouth::Closed, 20.0);
                    let mut open = Tube::new(sr, TubeMouth::Open, 20.0);
                    let (mut reed, mut jet) = (Reed::new(sr), Jet::new(sr, 20.0));
                    reed.set_opening(v);
                    reed.set_spring(v);
                    jet.set_frequency(hz);
                    jet.set_aim(v);
                    closed.set(hz, settings);
                    closed.set_answer_delay(reed.delay());
                    open.set(hz, settings);
                    for breath in [f32::NAN, f32::INFINITY, 1.0, -1.0, 0.7] {
                        for _ in 0..1_000 {
                            let x = closed.process(|back| reed.play(breath, back));
                            let y = open.process(|back| jet.play(breath, back));
                            assert!(x.abs() < 100.0 && y.abs() < 100.0, "{x} {y}");
                        }
                    }
                }
            }
        }
    }
}
