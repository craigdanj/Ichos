//! Musical time: note lengths such as 1/8 dotted, a clock that follows the
//! host's tempo and position, and LFOs and step sequencers locked to it.
//!
//! Everything is computed from the beat position rather than counted up
//! sample by sample, so it never drifts from the host, lands on the same
//! phase every time a loop comes round, and follows the playhead when the
//! user jumps. With the transport stopped (or in a host without a timeline)
//! the clock runs on by itself at the host's tempo, so LFOs keep moving.
//!
//! ```
//! use ichos_core::tempo::{BeatClock, LfoShape, NoteValue, TempoLfo};
//! use ichos_core::Transport;
//!
//! let mut clock = BeatClock::new(48_000.0);
//! let lfo = TempoLfo::new(NoteValue::parse("1/8.").unwrap(), LfoShape::Sine);
//! // in `process`, once per block:
//! clock.sync(&Transport { playing: true, tempo: Some(120.0), position_beats: Some(4.0), ..Transport::default() });
//! let mut wobble = [0.0f32; 64];
//! lfo.render(&clock, &mut wobble);
//! clock.advance(64);
//! ```

use crate::Transport;
use ichos_params::ParamEnum;
use std::fmt;

/// The tempo assumed until a host gives one.
pub const DEFAULT_TEMPO: f64 = 120.0;

/// How a note length is played: as written, dotted (1.5 times as long) or
/// as a triplet (two thirds as long).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Feel {
    Straight,
    Dotted,
    Triplet,
}

/// A note length such as 1/4, 1/8 dotted (`1/8.`) or 1/16 triplet
/// (`1/16T`); `2/1` is two whole notes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct NoteValue {
    pub numerator: u32,
    pub denominator: u32,
    pub feel: Feel,
}

impl NoteValue {
    pub const fn new(numerator: u32, denominator: u32, feel: Feel) -> Self {
        Self {
            numerator,
            denominator,
            feel,
        }
    }

    pub const QUARTER: Self = Self::new(1, 4, Feel::Straight);
    pub const EIGHTH: Self = Self::new(1, 8, Feel::Straight);
    pub const SIXTEENTH: Self = Self::new(1, 16, Feel::Straight);

    /// The choices a sync-rate parameter offers (as an [`EnumParam`](ichos_params::EnumParam)),
    /// longest first.
    pub const ALL: [Self; 19] = {
        use Feel::*;
        [
            Self::new(4, 1, Straight),
            Self::new(2, 1, Straight),
            Self::new(1, 1, Straight),
            Self::new(1, 2, Dotted),
            Self::new(1, 2, Straight),
            Self::new(1, 2, Triplet),
            Self::new(1, 4, Dotted),
            Self::new(1, 4, Straight),
            Self::new(1, 4, Triplet),
            Self::new(1, 8, Dotted),
            Self::new(1, 8, Straight),
            Self::new(1, 8, Triplet),
            Self::new(1, 16, Dotted),
            Self::new(1, 16, Straight),
            Self::new(1, 16, Triplet),
            Self::new(1, 32, Dotted),
            Self::new(1, 32, Straight),
            Self::new(1, 32, Triplet),
            Self::new(1, 64, Straight),
        ]
    };

    /// Length in beats (quarter notes): 1/8 is 0.5, 1/8 dotted 0.75.
    pub fn beats(self) -> f64 {
        let straight = 4.0 * self.numerator as f64 / self.denominator.max(1) as f64;
        match self.feel {
            Feel::Straight => straight,
            Feel::Dotted => straight * 1.5,
            Feel::Triplet => straight * 2.0 / 3.0,
        }
    }

    /// Length in seconds at `tempo` beats per minute.
    pub fn seconds(self, tempo: f64) -> f64 {
        self.beats() * 60.0 / tempo.max(1e-3)
    }

    /// Cycles per second at `tempo`, as for an LFO or a delay.
    pub fn hz(self, tempo: f64) -> f64 {
        1.0 / self.seconds(tempo)
    }

    /// Reads `1/8`, `1/8.` (dotted), `1/8T` or `1/8t` (triplet), `2/1`.
    pub fn parse(text: &str) -> Option<Self> {
        let text = text.trim();
        let (body, feel) = if let Some(b) = text.strip_suffix('.') {
            (b, Feel::Dotted)
        } else if let Some(b) = text.strip_suffix(['T', 't']) {
            (b, Feel::Triplet)
        } else {
            (text, Feel::Straight)
        };
        let (n, d) = body.split_once('/')?;
        let (numerator, denominator) = (n.trim().parse().ok()?, d.trim().parse().ok()?);
        (numerator > 0 && denominator > 0).then_some(Self {
            numerator,
            denominator,
            feel,
        })
    }
}

impl fmt::Display for NoteValue {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let mark = match self.feel {
            Feel::Straight => "",
            Feel::Dotted => ".",
            Feel::Triplet => "T",
        };
        write!(f, "{}/{}{mark}", self.numerator, self.denominator)
    }
}

impl ParamEnum for NoteValue {
    const NAMES: &'static [&'static str] = &[
        "4/1", "2/1", "1/1", "1/2.", "1/2", "1/2T", "1/4.", "1/4", "1/4T", "1/8.", "1/8", "1/8T",
        "1/16.", "1/16", "1/16T", "1/32.", "1/32", "1/32T", "1/64",
    ];

    fn from_index(index: usize) -> Self {
        Self::ALL[index.min(Self::ALL.len() - 1)]
    }

    fn index(self) -> usize {
        Self::ALL.iter().position(|v| *v == self).unwrap_or(7) // 1/4
    }
}

/// The musical position, following the host: call [`sync`](Self::sync) at
/// the start of each block and [`advance`](Self::advance) after it.
#[derive(Debug, Clone)]
pub struct BeatClock {
    sample_rate: f64,
    tempo: f64,
    beats: f64,
    bar_start: f64,
    bar_beats: f64,
    following: bool,
}

impl BeatClock {
    pub fn new(sample_rate: f64) -> Self {
        Self {
            sample_rate,
            tempo: DEFAULT_TEMPO,
            beats: 0.0,
            bar_start: 0.0,
            bar_beats: 4.0,
            following: false,
        }
    }

    pub fn set_sample_rate(&mut self, sample_rate: f64) {
        self.sample_rate = sample_rate;
    }

    /// Takes the tempo, time signature and position from the host. While the
    /// host plays and gives a position the clock is locked to it; otherwise
    /// it runs on from where it was at the host's tempo (or the last known).
    pub fn sync(&mut self, transport: &Transport) {
        if let Some(tempo) = transport.tempo.filter(|t| *t > 0.0) {
            self.tempo = tempo;
        }
        if let Some((num, den)) = transport.time_signature.filter(|(n, d)| *n > 0 && *d > 0) {
            self.bar_beats = num as f64 * 4.0 / den as f64;
        }
        match (transport.playing, transport.position_beats) {
            (true, Some(beats)) => {
                self.beats = beats;
                self.bar_start = transport
                    .bar_start_beats
                    .unwrap_or_else(|| (beats / self.bar_beats).floor() * self.bar_beats);
                self.following = true;
            }
            _ => self.following = false,
        }
    }

    /// Moves on `frames` samples.
    pub fn advance(&mut self, frames: usize) {
        self.beats += frames as f64 * self.beats_per_sample();
    }

    /// Jumps to `beats` (to restart a free-running clock on a note, say).
    pub fn set_beats(&mut self, beats: f64) {
        self.beats = beats;
    }

    /// The position now, in beats (quarter notes).
    pub fn beats(&self) -> f64 {
        self.beats
    }

    /// The position `frames` samples from now.
    pub fn beats_after(&self, frames: usize) -> f64 {
        self.beats + frames as f64 * self.beats_per_sample()
    }

    pub fn tempo(&self) -> f64 {
        self.tempo
    }

    pub fn beats_per_sample(&self) -> f64 {
        self.tempo / 60.0 / self.sample_rate.max(1.0)
    }

    /// Samples per `note` at the current tempo (a synced delay time, say).
    pub fn samples(&self, note: NoteValue) -> f64 {
        note.beats() / self.beats_per_sample()
    }

    /// Beats since the current bar started.
    pub fn bar_position(&self) -> f64 {
        (self.beats - self.bar_start).rem_euclid(self.bar_beats)
    }

    /// Beats in a bar (4 in 4/4, 3 in 6/8).
    pub fn bar_beats(&self) -> f64 {
        self.bar_beats
    }

    /// Whether the clock is locked to a playing host.
    pub fn is_following(&self) -> bool {
        self.following
    }
}

/// An LFO's wave.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum LfoShape {
    Sine,
    Triangle,
    SawUp,
    SawDown,
    Square,
    /// A new random value each cycle, held.
    SampleAndHold,
    /// Random values each cycle, glided between.
    SmoothRandom,
}

impl ParamEnum for LfoShape {
    const NAMES: &'static [&'static str] = &[
        "Sine",
        "Triangle",
        "Saw Up",
        "Saw Down",
        "Square",
        "S&H",
        "Smooth Random",
    ];

    fn from_index(index: usize) -> Self {
        use LfoShape::*;
        [
            Sine,
            Triangle,
            SawUp,
            SawDown,
            Square,
            SampleAndHold,
            SmoothRandom,
        ][index.min(6)]
    }

    fn index(self) -> usize {
        self as usize
    }
}

/// An LFO locked to the beat: its value is a function of the musical
/// position alone, so it stays in phase with the song.
///
/// Random shapes are repeatable: the same cycle of the song always gets the
/// same value, so a looped section sounds the same each time round.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct TempoLfo {
    pub rate: NoteValue,
    pub shape: LfoShape,
    /// Phase offset in cycles (`0.25` starts a quarter of the way in).
    pub phase: f64,
    /// Picks the random sequence, so several random LFOs differ.
    pub seed: u32,
}

impl TempoLfo {
    pub fn new(rate: NoteValue, shape: LfoShape) -> Self {
        Self {
            rate,
            shape,
            phase: 0.0,
            seed: 0,
        }
    }

    /// The value, in -1..=1, at musical position `beats`.
    pub fn value_at(&self, beats: f64) -> f32 {
        let position = beats / self.rate.beats() + self.phase;
        let cycle = position.floor();
        lfo_value(
            self.shape,
            cycle as i64,
            (position - cycle) as f32,
            self.seed,
        )
    }

    /// The value now on `clock`, in -1..=1.
    pub fn value(&self, clock: &BeatClock) -> f32 {
        self.value_at(clock.beats())
    }

    /// Writes one value per sample from `clock`'s position on (the clock
    /// isn't moved).
    pub fn render(&self, clock: &BeatClock, out: &mut [f32]) {
        let (start, step) = (clock.beats(), clock.beats_per_sample());
        for (i, v) in out.iter_mut().enumerate() {
            *v = self.value_at(start + i as f64 * step);
        }
    }
}

/// An LFO's value in -1..=1 at `t` (`0..1`) through its `cycle`th cycle.
pub(crate) fn lfo_value(shape: LfoShape, cycle: i64, t: f32, seed: u32) -> f32 {
    match shape {
        LfoShape::Sine => (t * std::f32::consts::TAU).sin(),
        LfoShape::Triangle => 1.0 - 4.0 * (t - 0.5).abs(),
        LfoShape::SawUp => 2.0 * t - 1.0,
        LfoShape::SawDown => 1.0 - 2.0 * t,
        LfoShape::Square => {
            if t < 0.5 {
                1.0
            } else {
                -1.0
            }
        }
        LfoShape::SampleAndHold => random(cycle, seed),
        LfoShape::SmoothRandom => {
            let (a, b) = (random(cycle, seed), random(cycle + 1, seed));
            // raised-cosine glide: no corners at the cycle boundaries
            let w = 0.5 - 0.5 * (t * std::f32::consts::PI).cos();
            a + (b - a) * w
        }
    }
}

/// A repeatable random value in -1..=1 for `cycle` (a 64-bit integer hash).
pub(crate) fn random(cycle: i64, seed: u32) -> f32 {
    let mut x = (cycle as u64) ^ ((seed as u64) << 32 | 0x9E37_79B9);
    x ^= x >> 33;
    x = x.wrapping_mul(0xff51_afd7_ed55_8ccd);
    x ^= x >> 33;
    x = x.wrapping_mul(0xc4ce_b9fe_1a85_ec53);
    x ^= x >> 33;
    (x >> 40) as f32 / (1u64 << 23) as f32 - 1.0
}

/// One step of a [`StepSequencer`].
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Step {
    /// What the step plays: a level, a pitch offset, a note number…
    pub value: f32,
    /// Off steps make no event.
    pub on: bool,
}

impl Default for Step {
    fn default() -> Self {
        Self {
            value: 0.0,
            on: true,
        }
    }
}

/// What a [`StepSequencer`] reports, at a frame within the block.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum SeqEvent {
    /// Step `step` starts (play its note, say).
    Start { step: usize, value: f32 },
    /// Step `step`'s gate closes (release its note).
    End { step: usize },
}

/// A step sequencer on the beat grid, with swing and gate length, reporting
/// each step's start and end sample-accurately.
///
/// Steps are counted from the start of the song, so the pattern lines up with
/// bars and loops; with the host stopped it runs on its [`BeatClock`].
#[derive(Debug, Clone)]
pub struct StepSequencer {
    steps: Vec<Step>,
    length: usize,
    pub rate: NoteValue,
    swing: f64,
    gate: f64,
    /// The step whose gate is open, as an absolute step number.
    held: Option<i64>,
    /// Where the last block ended, to notice jumps.
    expected: Option<f64>,
}

impl StepSequencer {
    /// `steps` steps (allocated now; [`set_length`](Self::set_length) plays
    /// fewer), each `rate` long, all on with value 0.
    pub fn new(steps: usize, rate: NoteValue) -> Self {
        let steps = steps.max(1);
        Self {
            steps: vec![Step::default(); steps],
            length: steps,
            rate,
            swing: 0.0,
            gate: 0.5,
            held: None,
            expected: None,
        }
    }

    pub fn steps(&self) -> &[Step] {
        &self.steps
    }

    pub fn steps_mut(&mut self) -> &mut [Step] {
        &mut self.steps
    }

    /// How many steps play before the pattern repeats (at most the number allocated).
    pub fn set_length(&mut self, length: usize) {
        self.length = length.clamp(1, self.steps.len());
    }

    pub fn length(&self) -> usize {
        self.length
    }

    /// Delays every second step by `swing` of a step (0 = straight, 1/3 ≈
    /// triplet shuffle); up to 0.75.
    pub fn set_swing(&mut self, swing: f32) {
        self.swing = f64::from(swing.clamp(0.0, 0.75));
    }

    /// How much of each step its gate stays open, 0.01..=1 (1 = legato).
    pub fn set_gate(&mut self, gate: f32) {
        self.gate = f64::from(gate.clamp(0.01, 1.0));
    }

    /// Where absolute step `n` starts, in beats.
    fn start_of(&self, n: i64) -> f64 {
        let len = self.rate.beats();
        n as f64 * len
            + if n.rem_euclid(2) == 1 {
                self.swing * len
            } else {
                0.0
            }
    }

    fn end_of(&self, n: i64) -> f64 {
        let start = self.start_of(n);
        start + (self.start_of(n + 1) - start) * self.gate
    }

    fn index(&self, n: i64) -> usize {
        n.rem_euclid(self.length as i64) as usize
    }

    /// The step playing at `beats` (by its index in the pattern).
    pub fn step_at(&self, beats: f64) -> usize {
        let mut n = (beats / self.rate.beats()).floor() as i64;
        if self.start_of(n) > beats {
            n -= 1;
        }
        self.index(n)
    }

    /// The value of the step playing at `beats` (held between steps, off
    /// steps included), for a sequencer that modulates rather than plays notes.
    pub fn value_at(&self, beats: f64) -> f32 {
        self.steps[self.step_at(beats)].value
    }

    /// Reports the step starts and gate ends in the next `frames` samples of
    /// `clock` (which isn't moved) as `(frame, event)`, in time order.
    /// Real-time safe.
    pub fn process(
        &mut self,
        clock: &BeatClock,
        frames: usize,
        mut event: impl FnMut(usize, SeqEvent),
    ) {
        let (b0, per) = (clock.beats(), clock.beats_per_sample());
        let b1 = clock.beats_after(frames);
        // the host jumped (a loop, the user moving the playhead): close the open gate
        if self
            .expected
            .is_some_and(|e| (e - b0).abs() > per * 2.0 + 1e-9)
        {
            if let Some(n) = self.held.take() {
                event(
                    0,
                    SeqEvent::End {
                        step: self.index(n),
                    },
                );
            }
        }
        self.expected = Some(b1);
        // the first sample at or after `beats`, forgiving rounding in the beat sums
        let frame = |beats: f64| {
            ((((beats - b0) / per) - 1e-3).ceil().max(0.0) as usize).min(frames.saturating_sub(1))
        };
        let len = self.rate.beats();
        let first = (b0 / len).floor() as i64 - 1;
        let last = (b1 / len).ceil() as i64;
        for n in first..=last {
            let (start, end) = (self.start_of(n), self.end_of(n));
            let step = self.index(n);
            if (b0..b1).contains(&start) && self.steps[step].on {
                if let Some(open) = self.held.take() {
                    event(
                        frame(start),
                        SeqEvent::End {
                            step: self.index(open),
                        },
                    );
                }
                event(
                    frame(start),
                    SeqEvent::Start {
                        step,
                        value: self.steps[step].value,
                    },
                );
                self.held = Some(n);
            }
            if (b0..b1).contains(&end) && self.held == Some(n) {
                event(frame(end), SeqEvent::End { step });
                self.held = None;
            }
        }
    }

    /// Forgets the open gate (transport reset); report it ended yourself if
    /// you need to.
    pub fn reset(&mut self) {
        self.held = None;
        self.expected = None;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn playing(beats: f64) -> Transport {
        Transport {
            playing: true,
            tempo: Some(120.0),
            position_beats: Some(beats),
            ..Transport::default()
        }
    }

    #[test]
    fn note_values() {
        let v = |s| NoteValue::parse(s).unwrap();
        assert_eq!(v("1/4").beats(), 1.0);
        assert_eq!(v("1/8.").beats(), 0.75);
        assert!((v("1/4T").beats() - 2.0 / 3.0).abs() < 1e-12);
        assert_eq!(v("2/1").beats(), 8.0);
        assert_eq!(v("1/8").seconds(120.0), 0.25);
        assert_eq!(v("1/4").hz(120.0), 2.0);
        assert_eq!(NoteValue::parse("1/0"), None);
        assert_eq!(NoteValue::parse("eighth"), None);
        for (i, value) in NoteValue::ALL.iter().enumerate() {
            assert_eq!(value.to_string(), NoteValue::NAMES[i]);
            assert_eq!(NoteValue::parse(NoteValue::NAMES[i]), Some(*value));
            assert_eq!(NoteValue::from_index(i).index(), i);
        }
    }

    #[test]
    fn the_clock_follows_the_host_and_runs_on_when_stopped() {
        let mut clock = BeatClock::new(48_000.0);
        clock.sync(&Transport {
            time_signature: Some((6, 8)),
            bar_start_beats: Some(9.0),
            ..playing(10.5)
        });
        assert!(clock.is_following());
        assert_eq!(
            (clock.beats(), clock.bar_beats(), clock.bar_position()),
            (10.5, 3.0, 1.5)
        );
        clock.advance(24_000); // half a second at 120 bpm: one beat
        assert_eq!(clock.beats(), 11.5);
        assert_eq!(clock.samples(NoteValue::EIGHTH), 12_000.0);
        // stopped: runs on from where it was
        clock.sync(&Transport {
            tempo: Some(60.0),
            ..Transport::default()
        });
        assert!(!clock.is_following());
        clock.advance(48_000);
        assert_eq!(clock.beats(), 12.5);
    }

    #[test]
    fn lfos_are_locked_to_the_beat() {
        let saw = TempoLfo::new(NoteValue::QUARTER, LfoShape::SawUp);
        assert_eq!(saw.value_at(0.0), -1.0);
        assert_eq!(saw.value_at(10.5), 0.0, "half way through a beat, any beat");
        let sine = TempoLfo {
            phase: 0.25,
            ..TempoLfo::new(NoteValue::parse("1/2").unwrap(), LfoShape::Sine)
        };
        assert!((sine.value_at(0.0) - 1.0).abs() < 1e-6);
        let tri = TempoLfo::new(NoteValue::QUARTER, LfoShape::Triangle);
        assert_eq!(
            (tri.value_at(0.0), tri.value_at(0.5), tri.value_at(0.25)),
            (-1.0, 1.0, 0.0)
        );

        // random: held through a cycle, the same each time round, different per seed
        let sh = TempoLfo::new(NoteValue::QUARTER, LfoShape::SampleAndHold);
        assert_eq!(sh.value_at(3.1), sh.value_at(3.9));
        assert_ne!(sh.value_at(3.5), sh.value_at(4.5));
        assert_ne!(sh.value_at(3.5), TempoLfo { seed: 7, ..sh }.value_at(3.5));
        for c in -50..50 {
            let v = sh.value_at(c as f64 + 0.5);
            assert!((-1.0..=1.0).contains(&v));
        }
        let smooth = TempoLfo {
            shape: LfoShape::SmoothRandom,
            ..sh
        };
        assert!(
            (smooth.value_at(4.0) - sh.value_at(4.5)).abs() < 1e-6,
            "starts each cycle at its value"
        );

        // rendered per sample from the clock
        let mut clock = BeatClock::new(48_000.0);
        clock.sync(&playing(0.0));
        let mut out = [0.0; 24_001];
        saw.render(&clock, &mut out);
        assert_eq!((out[0], out[12_000]), (-1.0, 0.0));
        assert!((out[24_000] + 1.0).abs() < 1e-6, "next beat");
    }

    fn run(
        seq: &mut StepSequencer,
        clock: &mut BeatClock,
        blocks: usize,
        block: usize,
    ) -> Vec<(usize, SeqEvent)> {
        let mut events = Vec::new();
        for b in 0..blocks {
            seq.process(clock, block, |f, e| events.push((b * block + f, e)));
            clock.advance(block);
        }
        events
    }

    #[test]
    fn sixteenth_steps_are_sample_accurate_with_swing_and_gate() {
        // 120 bpm at 48 kHz: a 16th is 6000 samples
        let mut seq = StepSequencer::new(4, NoteValue::SIXTEENTH);
        for (i, s) in seq.steps_mut().iter_mut().enumerate() {
            s.value = i as f32;
        }
        seq.steps_mut()[2].on = false;
        let mut clock = BeatClock::new(48_000.0);
        clock.sync(&playing(0.0));
        let events = run(&mut seq, &mut clock, 60, 512); // 30720 samples
        use SeqEvent::*;
        assert_eq!(
            events,
            [
                (
                    0,
                    Start {
                        step: 0,
                        value: 0.0
                    }
                ),
                (3000, End { step: 0 }),
                (
                    6000,
                    Start {
                        step: 1,
                        value: 1.0
                    }
                ),
                (9000, End { step: 1 }),
                // step 2 is off
                (
                    18_000,
                    Start {
                        step: 3,
                        value: 3.0
                    }
                ),
                (21_000, End { step: 3 }),
                (
                    24_000,
                    Start {
                        step: 0,
                        value: 0.0
                    }
                ),
                (27_000, End { step: 0 }),
                (
                    30_000,
                    Start {
                        step: 1,
                        value: 1.0
                    }
                ),
            ]
        );
        assert_eq!(seq.step_at(1.6), 2);
        assert_eq!(
            seq.value_at(1.6),
            2.0,
            "modulation holds off steps' values too"
        );

        // swing pushes every second step later; a full gate is legato
        let mut seq = StepSequencer::new(2, NoteValue::SIXTEENTH);
        seq.set_swing(1.0 / 3.0);
        seq.set_gate(1.0);
        let mut clock = BeatClock::new(48_000.0);
        clock.sync(&playing(0.0));
        let starts: Vec<usize> = run(&mut seq, &mut clock, 24, 1000)
            .into_iter()
            .filter_map(|(f, e)| matches!(e, Start { .. }).then_some(f))
            .collect();
        assert_eq!(starts, [0, 8000, 12_000, 20_000]);
    }

    #[test]
    fn a_jump_closes_the_open_gate() {
        let mut seq = StepSequencer::new(4, NoteValue::QUARTER);
        let mut clock = BeatClock::new(48_000.0);
        clock.sync(&playing(0.0));
        let mut events = Vec::new();
        seq.process(&clock, 256, |f, e| events.push((f, e)));
        assert_eq!(
            events,
            [(
                0,
                SeqEvent::Start {
                    step: 0,
                    value: 0.0
                }
            )]
        );
        // the host loops back to beat 3.5, mid-step
        events.clear();
        clock.sync(&playing(3.5));
        seq.process(&clock, 256, |f, e| events.push((f, e)));
        assert_eq!(events, [(0, SeqEvent::End { step: 0 })]);
    }
}
