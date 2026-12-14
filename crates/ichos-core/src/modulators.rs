//! The LFO and envelope sources, re-exported from [`crate::modulation`].

use crate::tempo::{BeatClock, LfoShape, NoteValue, lfo_value};

/// How fast an [`Lfo`] runs.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum LfoRate {
    /// Cycles per second.
    Hz(f32),
    /// One cycle per note length at the host's tempo (see [`Lfo::sync`]).
    Sync(NoteValue),
}

/// Where an [`Lfo`]'s cycle starts.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum LfoTrigger {
    /// Runs on regardless of notes; synced to the song when the rate is
    /// [`LfoRate::Sync`] and the host is playing, so it stays in phase with
    /// the music (and with every voice).
    #[default]
    Free,
    /// Restarts at [`LfoSettings::phase`] on each [`Lfo::trigger`] (each note).
    Retrigger,
    /// As `Retrigger`, but stops after one cycle, holding its end value:
    /// a one-shot shape, like an extra envelope.
    OneShot,
}

/// An [`Lfo`]'s settings.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct LfoSettings {
    pub rate: LfoRate,
    pub shape: LfoShape,
    pub trigger: LfoTrigger,
    /// Where a retriggered cycle starts, and the offset from the song's
    /// beat for a free synced one, in cycles (`0.25` is a quarter in).
    pub phase: f64,
    /// Seconds of silence (output 0) after a trigger before it starts.
    pub delay: f32,
    /// Seconds over which it then fades in from 0 to full depth.
    pub fade: f32,
    /// Seconds to round off jumps (square, saw, sample-and-hold) so they
    /// don't click when routed to levels or cutoffs: a time constant, the
    /// output moving 63 % of the way to a jump in this time. 0 is none.
    pub smoothing: f32,
    /// Picks the random sequence, so several random LFOs differ.
    pub seed: u32,
}

impl Default for LfoSettings {
    fn default() -> Self {
        Self {
            rate: LfoRate::Hz(2.0),
            shape: LfoShape::Sine,
            trigger: LfoTrigger::Free,
            phase: 0.0,
            delay: 0.0,
            fade: 0.0,
            smoothing: 0.0,
            seed: 0,
        }
    }
}

/// A low-frequency oscillator for modulation, in `-1..=1`. See the
/// [module docs](crate::modulation).
#[derive(Debug, Clone)]
pub struct Lfo {
    settings: LfoSettings,
    sample_rate: f64,
    /// Cycles run, whole and fractional: the whole part counts cycles for
    /// the random shapes, the fraction is the phase.
    position: f64,
    /// Cycles per sample.
    step: f64,
    /// Samples since the last trigger, for the delay and fade.
    since_trigger: u64,
    delay_samples: u64,
    fade_samples: u64,
    /// One-pole smoothing: coefficient per sample and state.
    smooth_coef: f32,
    smoothed: f32,
    started: bool,
}

impl Lfo {
    pub fn new(sample_rate: f64) -> Self {
        let sample_rate = sample_rate as f32;
        let mut lfo = Self {
            settings: LfoSettings::default(),
            sample_rate: f64::from(sample_rate.max(1.0)),
            position: 0.0,
            step: 0.0,
            since_trigger: 0,
            delay_samples: 0,
            fade_samples: 0,
            smooth_coef: 0.0,
            smoothed: 0.0,
            started: false,
        };
        lfo.set(LfoSettings::default());
        lfo
    }

    pub fn settings(&self) -> &LfoSettings {
        &self.settings
    }

    /// Changes the settings, keeping its place: a new rate carries on
    /// from the current phase. Real-time safe; set it per block.
    pub fn set(&mut self, settings: LfoSettings) {
        let phase_moved = settings.phase - self.settings.phase;
        self.settings = settings;
        if settings.trigger != LfoTrigger::Free {
            self.position += phase_moved;
        }
        self.step = match settings.rate {
            LfoRate::Hz(hz) => f64::from(hz.max(0.0)) / self.sample_rate,
            // until `sync` gives the tempo: 120 BPM
            LfoRate::Sync(note) => 2.0 / note.beats().max(1e-9) / self.sample_rate,
        };
        let samples = |s: f32| (f64::from(s.max(0.0)) * self.sample_rate).round() as u64;
        self.delay_samples = samples(settings.delay);
        self.fade_samples = samples(settings.fade);
        self.smooth_coef = if settings.smoothing > 0.0 {
            (-1.0 / (f64::from(settings.smoothing) * self.sample_rate)).exp() as f32
        } else {
            0.0
        };
    }

    pub fn set_sample_rate(&mut self, sample_rate: f64) {
        let sample_rate = sample_rate as f32;
        self.sample_rate = f64::from(sample_rate.max(1.0));
        self.set(self.settings);
    }

    /// Follows the host's tempo for a [`LfoRate::Sync`] rate, once per
    /// block. A free synced LFO also locks its phase to the song position
    /// while the host plays (`clock` already [synced](BeatClock::sync) for
    /// the block).
    pub fn sync(&mut self, clock: &BeatClock) {
        if let LfoRate::Sync(note) = self.settings.rate {
            let beats = note.beats().max(1e-9);
            self.step = clock.beats_per_sample() / beats;
            if self.settings.trigger == LfoTrigger::Free && clock.is_following() {
                self.position = clock.beats() / beats + self.settings.phase;
            }
        }
    }

    /// Starts a note: restarts the delay and fade, and the cycle unless
    /// it runs free.
    pub fn trigger(&mut self) {
        self.since_trigger = 0;
        if self.settings.trigger != LfoTrigger::Free {
            self.position = self.settings.phase;
            self.started = false;
        }
    }

    /// Back to the start, as at a transport reset.
    pub fn reset(&mut self) {
        self.position = self.settings.phase;
        self.since_trigger = 0;
        self.started = false;
        self.smoothed = 0.0;
    }

    /// The wave's value here, before smoothing, delay and fade.
    fn raw(&self) -> f32 {
        let position = if self.settings.trigger == LfoTrigger::OneShot {
            // one cycle from the start phase, then held at its end
            self.position.min(self.settings.phase + 1.0 - 1e-9)
        } else {
            self.position
        };
        let cycle = position.floor();
        lfo_value(
            self.settings.shape,
            cycle as i64,
            (position - cycle) as f32,
            self.settings.seed,
        )
    }

    fn depth(&self) -> f32 {
        if self.since_trigger < self.delay_samples {
            0.0
        } else if self.fade_samples == 0 {
            1.0
        } else {
            ((self.since_trigger - self.delay_samples) as f32 / self.fade_samples as f32).min(1.0)
        }
    }

    /// The current value, in `-1..=1`.
    #[inline]
    pub fn value(&self) -> f32 {
        if self.smooth_coef > 0.0 {
            self.smoothed
        } else {
            self.raw() * self.depth()
        }
    }

    /// The value for this sample, then advances one.
    #[inline]
    pub fn next_sample(&mut self) -> f32 {
        self.next_block(1)
    }

    /// The value for a chunk of `frames` samples (where it starts), then
    /// advances past it.
    #[inline]
    pub fn next_block(&mut self, frames: usize) -> f32 {
        let target = self.raw() * self.depth();
        if !self.started {
            // the smoothing starts where the wave does, not from 0
            self.smoothed = target;
            self.started = true;
        }
        let out = if self.smooth_coef > 0.0 {
            self.smoothed
        } else {
            target
        };
        if self.smooth_coef > 0.0 {
            // the target held over the chunk: exact per sample
            self.smoothed =
                target + (self.smoothed - target) * self.smooth_coef.powi(frames as i32);
        }
        // the delay holds the cycle at its start too, for a retriggered LFO
        let held = if self.settings.trigger == LfoTrigger::Free {
            0
        } else {
            self.delay_samples
                .saturating_sub(self.since_trigger)
                .min(frames as u64)
        };
        self.position += self.step * (frames as u64 - held) as f64;
        self.since_trigger = self.since_trigger.saturating_add(frames as u64);
        out
    }
}

/// A [`ModEnvelope`]'s settings: times in seconds, sustain in `0..=1`, and
/// a curve per segment in `-1..=1`. A curve of 0 is a straight line;
/// positive curves move fast at first and settle slowly (the shape of an
/// analog decay), negative ones the reverse.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct EnvelopeSettings {
    pub delay: f32,
    pub attack: f32,
    pub hold: f32,
    pub decay: f32,
    pub sustain: f32,
    pub release: f32,
    pub attack_curve: f32,
    pub decay_curve: f32,
    pub release_curve: f32,
}

impl Default for EnvelopeSettings {
    fn default() -> Self {
        Self {
            delay: 0.0,
            attack: 0.01,
            hold: 0.0,
            decay: 0.3,
            sustain: 0.5,
            release: 0.3,
            attack_curve: 0.0,
            decay_curve: 0.6,
            release_curve: 0.6,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
enum Stage {
    #[default]
    Idle,
    Delay,
    Attack,
    Hold,
    Decay,
    Sustain,
    Release,
}

/// One segment in progress: value = `base + scale·g` with `g` multiplied
/// by `ratio` each sample (a curve), or moving `slope` per sample (a line).
#[derive(Debug, Clone, Copy, Default)]
struct Segment {
    left: u64,
    end: f32,
    base: f32,
    scale: f32,
    g: f32,
    ratio: f32,
    slope: f32,
    curved: bool,
}

impl Segment {
    /// From `from` to `to` over `samples`, along `curve`.
    fn new(from: f32, to: f32, samples: u64, curve: f32) -> Self {
        let samples = samples.max(1);
        let k = 6.0 * curve.clamp(-1.0, 1.0);
        if k.abs() < 1e-3 {
            return Self {
                left: samples,
                end: to,
                base: from,
                slope: (to - from) / samples as f32,
                ..Self::default()
            };
        }
        // f(x) = (1 − e^(−kx)) / (1 − e^(−k)), value = from + (to − from)·f
        let big = (-k as f64).exp();
        let span = f64::from(to - from) / (1.0 - big);
        Self {
            left: samples,
            end: to,
            base: (f64::from(from) + span) as f32,
            scale: -span as f32,
            g: 1.0,
            ratio: (-k as f64 / samples as f64).exp() as f32,
            curved: true,
            slope: 0.0,
        }
    }

    fn value(&self) -> f32 {
        if self.curved {
            self.base + self.scale * self.g
        } else {
            self.base
        }
    }

    /// Moves `n` samples on (at most to the end).
    fn advance(&mut self, n: u64) {
        let n = n.min(self.left);
        self.left -= n;
        if self.left == 0 {
            self.base = self.end;
            self.scale = 0.0;
            self.curved = false;
            self.slope = 0.0;
        } else if self.curved {
            self.g *= self.ratio.powi(n as i32);
        } else {
            self.base += self.slope * n as f32;
        }
    }
}

/// A delay-attack-hold-decay-sustain-release envelope for modulation, in
/// `0..=1`. Each segment takes exactly its time (to the sample, at any
/// curve), and a note-on or note-off part way through carries on from the
/// level it's at, so it never jumps. See the [module docs](crate::modulation).
#[derive(Debug, Clone)]
pub struct ModEnvelope {
    settings: EnvelopeSettings,
    sample_rate: f32,
    stage: Stage,
    segment: Segment,
    level: f32,
}

impl ModEnvelope {
    pub fn new(sample_rate: f64) -> Self {
        let sample_rate = sample_rate as f32;
        Self {
            settings: EnvelopeSettings::default(),
            sample_rate: sample_rate.max(1.0),
            stage: Stage::Idle,
            segment: Segment::default(),
            level: 0.0,
        }
    }

    pub fn settings(&self) -> &EnvelopeSettings {
        &self.settings
    }

    /// New settings take effect from the next segment (sustain at once).
    pub fn set(&mut self, settings: EnvelopeSettings) {
        self.settings = EnvelopeSettings {
            sustain: settings.sustain.clamp(0.0, 1.0),
            ..settings
        };
    }

    pub fn set_sample_rate(&mut self, sample_rate: f64) {
        let sample_rate = sample_rate as f32;
        self.sample_rate = sample_rate.max(1.0);
    }

    fn samples(&self, seconds: f32) -> u64 {
        (f64::from(seconds.max(0.0)) * f64::from(self.sample_rate)).round() as u64
    }

    /// Starts (or restarts) from the current level.
    pub fn note_on(&mut self) {
        self.enter(Stage::Delay);
    }

    /// Releases from the current level.
    pub fn note_off(&mut self) {
        if self.stage != Stage::Idle {
            self.enter(Stage::Release);
        }
    }

    /// Silent and idle at once.
    pub fn reset(&mut self) {
        self.stage = Stage::Idle;
        self.level = 0.0;
        self.segment = Segment::default();
    }

    /// `false` once the release has finished.
    pub fn is_active(&self) -> bool {
        self.stage != Stage::Idle
    }

    /// The current level, `0..=1`.
    pub fn value(&self) -> f32 {
        self.level
    }

    fn enter(&mut self, stage: Stage) {
        let s = self.settings;
        let from = self.level;
        self.stage = stage;
        let (to, time, curve) = match stage {
            Stage::Idle | Stage::Sustain => {
                self.level = if stage == Stage::Idle { 0.0 } else { s.sustain };
                return;
            }
            Stage::Delay => (from, s.delay, 0.0),
            Stage::Attack => (1.0, s.attack, s.attack_curve),
            Stage::Hold => (1.0, s.hold, 0.0),
            Stage::Decay => (s.sustain, s.decay, s.decay_curve),
            Stage::Release => (0.0, s.release, s.release_curve),
        };
        let samples = self.samples(time);
        if samples == 0 {
            self.level = to;
            return self.enter(next(stage));
        }
        self.segment = Segment::new(from, to, samples, curve);
    }

    /// The level for this sample, then advances one.
    #[inline]
    pub fn next_sample(&mut self) -> f32 {
        self.next_block(1)
    }

    /// The level for a chunk of `frames` samples (where it starts), then
    /// advances past it, through as many segments as it spans.
    pub fn next_block(&mut self, frames: usize) -> f32 {
        let out = self.level;
        let mut left = frames as u64;
        while left > 0 {
            match self.stage {
                Stage::Idle => break,
                Stage::Sustain => {
                    self.level = self.settings.sustain;
                    break;
                }
                _ => {
                    let n = left.min(self.segment.left);
                    self.segment.advance(n);
                    self.level = self.segment.value();
                    left -= n;
                    if self.segment.left == 0 {
                        let stage = self.stage;
                        self.enter(next(stage));
                    }
                }
            }
        }
        out
    }
}

fn next(stage: Stage) -> Stage {
    match stage {
        Stage::Delay => Stage::Attack,
        Stage::Attack => Stage::Hold,
        Stage::Hold => Stage::Decay,
        Stage::Decay => Stage::Sustain,
        Stage::Sustain => Stage::Sustain,
        Stage::Release | Stage::Idle => Stage::Idle,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Transport;
    use crate::tempo::{Feel, TempoLfo};

    const SR: f32 = 48_000.0;

    fn lfo(settings: LfoSettings) -> Lfo {
        let mut l = Lfo::new(f64::from(SR));
        l.set(settings);
        l
    }

    #[test]
    fn lfo_keeps_exact_time() {
        // 1.7 Hz for ten minutes: the 1020th cycle still starts on the
        // sample it should (f64 phase, no drift)
        let mut l = lfo(LfoSettings {
            rate: LfoRate::Hz(1.7),
            shape: LfoShape::SawUp,
            ..LfoSettings::default()
        });
        let samples = (1020.0 / 1.7 * SR as f64).round() as usize;
        for _ in 0..samples / 4800 {
            l.next_block(4800);
        }
        l.next_block(samples % 4800);
        let v = l.value();
        assert!((v + 1.0).abs() < 1e-3, "{v}");
        // a sine through one cycle against the exact one
        let mut l = lfo(LfoSettings {
            rate: LfoRate::Hz(3.0),
            ..LfoSettings::default()
        });
        let worst = (0..16_000)
            .map(|i| {
                (l.next_sample()
                    - (std::f64::consts::TAU * 3.0 * i as f64 / SR as f64).sin() as f32)
                    .abs()
            })
            .fold(0.0, f32::max);
        assert!(worst < 1e-5, "{worst}");
        // chunks and single samples agree
        let (mut a, mut b) = (
            lfo(LfoSettings {
                rate: LfoRate::Hz(4.3),
                shape: LfoShape::Triangle,
                ..LfoSettings::default()
            }),
            lfo(LfoSettings {
                rate: LfoRate::Hz(4.3),
                shape: LfoShape::Triangle,
                ..LfoSettings::default()
            }),
        );
        for _ in 0..100 {
            let chunk = a.next_block(32);
            let first = b.next_sample();
            (1..32).for_each(|_| {
                b.next_sample();
            });
            assert!((chunk - first).abs() < 1e-5);
        }
    }

    #[test]
    fn retrigger_delay_and_fade() {
        let mut l = lfo(LfoSettings {
            rate: LfoRate::Hz(10.0),
            shape: LfoShape::SawUp,
            trigger: LfoTrigger::Retrigger,
            phase: 0.5,
            delay: 0.1,
            fade: 0.2,
            ..LfoSettings::default()
        });
        l.next_block(12_345);
        l.trigger();
        // silent through the delay, the cycle held at its start phase
        for _ in 0..4800 {
            assert_eq!(l.next_sample(), 0.0);
        }
        // then fading in linearly over 9600 samples from the start phase (0)
        let mut peak = 0.0f32;
        for i in 0..9600 {
            let v = l.next_sample();
            let depth = i as f32 / 9600.0;
            assert!(v.abs() <= depth + 1e-4, "{i}: {v}");
            peak = peak.max(v.abs());
        }
        // the saw's last top during the fade is at three quarters of it
        assert!(peak > 0.7, "{peak}");
        // full depth after: a saw from 0.5 phase is at 0 at the end of the fade
        // plus whole cycles (0.3 s = 3 cycles), rising
        assert!(l.next_sample().abs() < 1e-3);
        // a one-shot runs once and holds its end
        let mut once = lfo(LfoSettings {
            rate: LfoRate::Hz(10.0),
            shape: LfoShape::SawUp,
            trigger: LfoTrigger::OneShot,
            ..LfoSettings::default()
        });
        once.trigger();
        once.next_block(4800 + 100);
        assert!((once.value() - 1.0).abs() < 1e-3);
        // a free LFO isn't restarted by notes
        let mut free = lfo(LfoSettings {
            rate: LfoRate::Hz(1.0),
            shape: LfoShape::SawUp,
            ..LfoSettings::default()
        });
        free.next_block(12_000);
        free.trigger();
        // a quarter-cycle in, as before the note
        assert!((free.value() + 0.5).abs() < 1e-3, "{}", free.value());
    }

    #[test]
    fn synced_lfo_follows_the_song() {
        let quarter = NoteValue::new(1, 4, Feel::Straight);
        let mut clock = BeatClock::new(SR as f64);
        let transport = Transport {
            playing: true,
            tempo: Some(140.0),
            position_beats: Some(10.3),
            ..Transport::default()
        };
        clock.sync(&transport);
        let mut l = lfo(LfoSettings {
            rate: LfoRate::Sync(quarter),
            shape: LfoShape::Triangle,
            phase: 0.1,
            ..LfoSettings::default()
        });
        l.sync(&clock);
        let reference = TempoLfo {
            phase: 0.1,
            ..TempoLfo::new(quarter, LfoShape::Triangle)
        };
        // in phase with the beat, and still after a block at 140 BPM
        assert!((l.value() - reference.value_at(10.3)).abs() < 1e-5);
        l.next_block(1000);
        let beats = 10.3 + 1000.0 * 140.0 / 60.0 / SR as f64;
        assert!((l.value() - reference.value_at(beats)).abs() < 1e-4);
        // retriggered and synced: a quarter note per cycle from the trigger
        let mut r = lfo(LfoSettings {
            rate: LfoRate::Sync(quarter),
            shape: LfoShape::SawUp,
            trigger: LfoTrigger::Retrigger,
            ..LfoSettings::default()
        });
        r.sync(&clock);
        r.trigger();
        let quarter_samples = (60.0 / 140.0 * SR as f64) as usize;
        r.next_block(quarter_samples / 2);
        assert!(r.value().abs() < 1e-3, "{}", r.value());
    }

    #[test]
    fn smoothing_rounds_jumps_without_overshoot() {
        let square = LfoSettings {
            rate: LfoRate::Hz(2.0),
            shape: LfoShape::Square,
            ..LfoSettings::default()
        };
        let mut sharp = lfo(square);
        let mut soft = lfo(LfoSettings {
            smoothing: 0.002,
            ..square
        });
        let (mut sharp_step, mut soft_step) = (0.0f32, 0.0f32);
        let (mut last_sharp, mut last_soft) = (sharp.next_sample(), soft.next_sample());
        for _ in 0..48_000 {
            let (a, b) = (sharp.next_sample(), soft.next_sample());
            sharp_step = sharp_step.max((a - last_sharp).abs());
            soft_step = soft_step.max((b - last_soft).abs());
            assert!(b.abs() <= 1.0);
            (last_sharp, last_soft) = (a, b);
        }
        assert_eq!(sharp_step, 2.0);
        // a 2 ms time constant: the biggest step is 2·(1 − e^(−1/96))
        assert!(
            (soft_step - 2.0 * (1.0 - (-1.0f32 / 96.0).exp())).abs() < 1e-4,
            "{soft_step}"
        );
        // random shapes stay in range and repeat with the seed
        for shape in [LfoShape::SampleAndHold, LfoShape::SmoothRandom] {
            let s = LfoSettings {
                rate: LfoRate::Hz(50.0),
                shape,
                seed: 7,
                ..LfoSettings::default()
            };
            let (mut a, mut b) = (lfo(s), lfo(s));
            let va: Vec<f32> = (0..20_000).map(|_| a.next_sample()).collect();
            assert!(va.iter().all(|v| v.abs() <= 1.0));
            assert!(
                va.iter()
                    .zip((0..20_000).map(|_| b.next_sample()))
                    .all(|(x, y)| *x == y)
            );
            assert!(va.iter().cloned().fold(0.0f32, f32::max) > 0.5);
        }
    }

    fn envelope(settings: EnvelopeSettings) -> ModEnvelope {
        let mut e = ModEnvelope::new(f64::from(SR));
        e.set(settings);
        e
    }

    #[test]
    fn envelope_segments_take_exactly_their_time() {
        for curve in [0.0, 0.8, -0.8] {
            let s = EnvelopeSettings {
                delay: 0.01,
                attack: 0.02,
                hold: 0.005,
                decay: 0.1,
                sustain: 0.3,
                release: 0.05,
                attack_curve: curve,
                decay_curve: curve,
                release_curve: curve,
            };
            let mut e = envelope(s);
            e.note_on();
            let v: Vec<f32> = (0..10_000).map(|_| e.next_sample()).collect();
            // delay 480 samples, attack 960 to exactly 1.0, hold 240, decay 4800
            assert_eq!(v[479], 0.0, "curve {curve}");
            // each value is where its sample starts: the attack leaves 0 after it
            assert!(v[480] == 0.0 && v[481] > 0.0 && v[1439] < 1.0);
            assert_eq!(v[1440], 1.0);
            assert_eq!(v[1679], 1.0);
            assert!(v[1681] < 1.0 && v[6479] > 0.3);
            assert_eq!(v[6480], 0.3);
            // curves bend the segment: halfway through the attack
            let half = v[480 + 480];
            match curve {
                c if c > 0.0 => assert!(half > 0.75, "{half}"),
                c if c < 0.0 => assert!(half < 0.25, "{half}"),
                _ => assert!((half - 0.5).abs() < 1e-5),
            }
            // release: exactly 2400 samples from wherever it is
            e.note_off();
            let r: Vec<f32> = (0..2401).map(|_| e.next_sample()).collect();
            assert_eq!(r[0], 0.3);
            assert!(r[2399] > 0.0);
            assert_eq!(r[2400], 0.0);
            assert!(!e.is_active());
        }
    }

    #[test]
    fn envelope_never_jumps_and_chunks_agree() {
        let s = EnvelopeSettings {
            attack: 0.05,
            decay: 0.05,
            sustain: 0.6,
            release: 0.05,
            ..EnvelopeSettings::default()
        };
        // released mid-attack, retriggered mid-release: no jumps bigger than
        // the steepest segment moves in a sample
        let mut e = envelope(s);
        e.note_on();
        let mut last = e.next_sample();
        let mut worst = 0.0f32;
        for i in 0..20_000 {
            match i {
                1000 => e.note_off(),
                1500 => e.note_on(),
                9000 => e.note_off(),
                _ => {}
            }
            let v = e.next_sample();
            worst = worst.max((v - last).abs());
            last = v;
        }
        // a 0.6-curve decay of 2400 samples starts steepest: under 6/2400 a sample
        assert!(worst < 6.0 / 2400.0, "{worst}");
        // whole chunks give what single samples give at each chunk start
        let (mut a, mut b) = (envelope(s), envelope(s));
        a.note_on();
        b.note_on();
        for i in 0..400 {
            if i == 200 {
                a.note_off();
                b.note_off();
            }
            let chunk = a.next_block(32);
            let first = b.next_sample();
            (1..32).for_each(|_| {
                b.next_sample();
            });
            assert!(
                (chunk - first).abs() < 1e-4,
                "chunk {i}: {chunk} vs {first}"
            );
        }
        // zero times skip straight through
        let mut instant = envelope(EnvelopeSettings {
            attack: 0.0,
            decay: 0.0,
            sustain: 0.4,
            release: 0.0,
            ..EnvelopeSettings::default()
        });
        instant.note_on();
        assert_eq!(instant.next_sample(), 0.4);
        instant.note_off();
        assert_eq!(instant.next_sample(), 0.0);
        assert!(!instant.is_active());
    }
}
