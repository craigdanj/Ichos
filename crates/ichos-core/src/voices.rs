//! Voice management for instruments: which voice plays which note.
//!
//! [`Voices`] owns a fixed pool of your [`Voice`]s and turns note events into
//! calls on them: allocation and stealing, polyphonic, mono and legato modes,
//! glide, unison, the sustain and sostenuto pedals, pitch bend, channel
//! pressure, per-note expression (MPE and CLAP/VST3 note expressions) and
//! CLAP polyphonic modulation ([`NoteState::modulate`]).
//! It reports finished notes back to the host ([`EventKind::NoteEnd`]). It
//! never allocates after [`Voices::new`].
//!
//! A voice only makes sound; [`NoteState`] says what it should be playing,
//! with glide, bend and expressions already applied:
//!
//! ```
//! use ichos_core::voices::{NoteState, Voice, VoiceConfig, Voices};
//!
//! #[derive(Default)]
//! struct Sine { phase: f32, level: f32, gate: bool }
//!
//! impl Voice for Sine {
//!     fn start(&mut self, _note: &NoteState) { self.gate = true; }
//!     fn release(&mut self, _note: &NoteState) { self.gate = false; }
//!     fn is_active(&self) -> bool { self.gate || self.level > 1e-4 }
//!     fn reset(&mut self) { *self = Self::default(); }
//! }
//!
//! let mut voices = Voices::new(VoiceConfig::default(), 48_000.0, |_| Sine::default());
//! # let (events, mut out) = (Vec::new(), vec![0.0f32; 64]);
//! // in process():
//! voices.process(&events, out.len(), |voices, range| {
//!     for (voice, note) in voices.active_mut() {
//!         let step = note.frequency() / 48_000.0;
//!         for s in &mut out[range.clone()] {
//!             let target = if voice.gate { note.velocity } else { 0.0 };
//!             voice.level += (target - voice.level) * 0.001;
//!             voice.phase = (voice.phase + step).fract();
//!             *s += (voice.phase * std::f32::consts::TAU).sin() * voice.level;
//!         }
//!     }
//! });
//! ```

use crate::tuning::Tuning;
use crate::{Event, EventKind, EventOutput, NoteExpression};
use ichos_params::Param;
use ichos_params::ParamHash;
use std::ops::Range;

/// Most modulated parameters tracked per note (and globally).
pub const MAX_MODULATED_PARAMS: usize = 8;

/// Modulation offsets by parameter hash, in normalized units.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
struct ModSet {
    entries: [(u32, f32); MAX_MODULATED_PARAMS],
    len: u8,
}

impl ModSet {
    fn get(&self, param: u32) -> f32 {
        self.entries[..self.len as usize]
            .iter()
            .find(|e| e.0 == param)
            .map_or(0.0, |e| e.1)
    }

    fn set(&mut self, param: u32, amount: f32) {
        let len = self.len as usize;
        if let Some(e) = self.entries[..len].iter_mut().find(|e| e.0 == param) {
            e.1 = amount;
        } else if len < MAX_MODULATED_PARAMS {
            self.entries[len] = (param, amount);
            self.len += 1;
        }
    }
}

/// One voice of an instrument: an oscillator, envelope, filter and so on.
pub trait Voice: Send {
    /// Starts playing `note`. Also called on a voice that's still sounding
    /// (a stolen voice, or the same key played again): carry on smoothly from
    /// where it is, for example by restarting the envelope from its level.
    fn start(&mut self, note: &NoteState);

    /// The note was released (after the pedals let it go). Start the release
    /// stage; keep [`is_active`](Self::is_active) true until it's silent.
    fn release(&mut self, note: &NoteState);

    /// Whether the voice still makes sound. Once it's false after a release
    /// the voice is free and the note's end is reported.
    fn is_active(&self) -> bool;

    /// Stops at once and clears internal state (all sound off, transport reset).
    fn reset(&mut self);

    /// How loud the voice is now, for [`Stealing::Quietest`]. Defaults to 1.
    fn level(&self) -> f32 {
        1.0
    }
}

/// How notes share voices.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum VoiceMode {
    /// Each note gets its own voice (or voices, with unison).
    Poly,
    /// One note at a time; each new note restarts the voice. Releasing a key
    /// goes back to the previous one still held.
    Mono,
    /// One note at a time; a note played while another is held changes the
    /// pitch without restarting.
    Legato,
}

/// Which voice to take when every voice is busy. Voices whose key is already
/// released are always taken before held ones.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum Stealing {
    /// The note that started first.
    Oldest,
    /// The quietest, by [`Voice::level`].
    Quietest,
    /// The lowest note (keeps melodies on top).
    Lowest,
    /// The highest note (keeps the bass).
    Highest,
    /// Don't steal: the new note is dropped.
    None,
}

/// When the pitch slides from the previous note.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum Glide {
    Off,
    /// From the last note played, every time.
    Always,
    /// Only when a note is played while another is held.
    Legato,
}

/// How many notes a plugin can play at once, returned by
/// [`Plugin::voice_info`](crate::Plugin::voice_info).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct VoiceInfo {
    /// Notes the current settings allow: 1 for a mono patch. Not how many are
    /// sounding.
    pub count: u32,
    /// The most any settings allow.
    pub capacity: u32,
    /// Whether a key can sound several times over, each note told apart by
    /// its ID. If not, the host ends a key's old note before a new one.
    pub overlapping: bool,
}

/// How [`Voices`] behaves. Change it any time with [`Voices::set_config`].
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct VoiceConfig {
    /// Voices in use, at most the pool size given to [`Voices::new`].
    pub polyphony: usize,
    pub mode: VoiceMode,
    pub stealing: Stealing,
    pub glide: Glide,
    /// Seconds to slide from one note to the next.
    pub glide_time: f32,
    /// Voices per note (spread them with [`NoteState::unison_spread`]).
    pub unison: usize,
    /// Pitch bend range in semitones (48 is usual for MPE).
    pub pitch_bend_range: f32,
    /// Most frames between calls to the render callback of
    /// [`Voices::process`], so glides and controls move smoothly.
    pub control_frames: usize,
}

impl Default for VoiceConfig {
    fn default() -> Self {
        Self {
            polyphony: 16,
            mode: VoiceMode::Poly,
            stealing: Stealing::Oldest,
            glide: Glide::Off,
            glide_time: 0.08,
            unison: 1,
            pitch_bend_range: 2.0,
            control_frames: 32,
        }
    }
}

fn expression_index(e: NoteExpression) -> usize {
    NoteExpression::ALL
        .iter()
        .position(|x| *x == e)
        .unwrap_or(0)
}

/// What a voice is playing.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct NoteState {
    pub key: u8,
    pub channel: u8,
    /// The host's note ID, or -1 (plain MIDI).
    pub note_id: i32,
    /// `0.0..=1.0`.
    pub velocity: f32,
    /// Which of the note's unison voices this is, `0..unison_count`.
    pub unison_index: u8,
    pub unison_count: u8,
    /// The key is down (or held by a pedal).
    held: bool,
    /// The key's pitch in the current [`Tuning`], in semitones.
    target: f32,
    /// Current glide pitch in semitones (without bend or tuning expression).
    glide_pitch: f32,
    glide_step: f32,
    glide_left: u32,
    bend: f32,
    channel_pressure: f32,
    expressions: [f32; 7],
    /// Modulation for this note, and for every note.
    poly_mods: ModSet,
    global_mods: ModSet,
    started: u64,
}

impl NoteState {
    fn tuned(self, pitch: f32) -> Self {
        Self {
            target: pitch,
            glide_pitch: pitch,
            ..self
        }
    }

    fn new(key: u8, channel: u8, note_id: i32, velocity: f32) -> Self {
        Self {
            key,
            channel,
            note_id,
            velocity,
            unison_index: 0,
            unison_count: 1,
            held: true,
            target: key as f32,
            glide_pitch: key as f32,
            glide_step: 0.0,
            glide_left: 0,
            bend: 0.0,
            channel_pressure: 0.0,
            expressions: NoteExpression::ALL.map(NoteExpression::default_value),
            poly_mods: ModSet::default(),
            global_mods: ModSet::default(),
            started: 0,
        }
    }

    /// The pitch to play, in semitones (MIDI note numbers, fractional):
    /// the key's pitch in the [`Tuning`] or the glide towards it, plus pitch
    /// bend and tuning expression.
    pub fn pitch(&self) -> f32 {
        self.glide_pitch + self.bend + self.expression(NoteExpression::Tuning)
    }

    /// [`pitch`](Self::pitch) in Hz (A4 = 440).
    pub fn frequency(&self) -> f32 {
        440.0 * ((self.pitch() - 69.0) / 12.0).exp2()
    }

    /// The note's value for a per-note expression (its default until one
    /// arrives). Polyphonic aftertouch arrives as [`NoteExpression::Pressure`].
    pub fn expression(&self, e: NoteExpression) -> f32 {
        self.expressions[expression_index(e)]
    }

    /// The host's modulation of `param` for this note, in normalized units:
    /// its polyphonic modulation plus any monophonic (all-notes) modulation.
    /// 0 when nothing modulates it.
    pub fn param_mod(&self, param: ParamHash) -> f32 {
        self.poly_mods.get(param) + self.global_mods.get(param)
    }

    /// `param`'s value for this note, in plain units, with modulation applied.
    pub fn modulated(&self, param: &dyn Param) -> f32 {
        self.modulate(param, param.plain())
    }

    /// `value` (in `param`'s plain units, such as a smoothed copy of it) with
    /// this note's modulation applied in normalized space, so modulation
    /// sweeps a log-scaled cutoff evenly.
    pub fn modulate(&self, param: &dyn Param, value: f32) -> f32 {
        let amount = self.param_mod(param.hash());
        if amount == 0.0 {
            return value;
        }
        param.plain_of((param.normalized_of(value) + amount).clamp(0.0, 1.0))
    }

    /// Channel pressure on the note's channel (per-note pressure under MPE).
    pub fn channel_pressure(&self) -> f32 {
        self.channel_pressure
    }

    /// The greater of the note's own pressure and its channel's.
    pub fn pressure(&self) -> f32 {
        self.expression(NoteExpression::Pressure)
            .max(self.channel_pressure)
    }

    /// This unison voice's place in `-1.0..=1.0` (0 without unison), to
    /// spread detune or pan.
    pub fn unison_spread(&self) -> f32 {
        if self.unison_count < 2 {
            0.0
        } else {
            self.unison_index as f32 / (self.unison_count - 1) as f32 * 2.0 - 1.0
        }
    }

    /// A value in `-1..=1` that differs from note to note but stays put for
    /// the life of one (and is shared by its unison voices), for per-note
    /// variation.
    pub fn random(&self) -> f32 {
        // splitmix64 of the note's start number
        let mut z = self.started.wrapping_add(0x9E37_79B9_7F4A_7C15);
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^= z >> 31;
        (z >> 40) as f32 / (1u64 << 23) as f32 - 1.0
    }

    /// Whether the key (or a pedal) still holds the note.
    pub fn is_held(&self) -> bool {
        self.held
    }

    /// Whether this note is still gliding.
    pub fn is_gliding(&self) -> bool {
        self.glide_left > 0
    }

    fn glide_from(&mut self, from: f32, samples: u32) {
        let to = self.target;
        if samples == 0 || (from - to).abs() < 1e-4 {
            self.glide_pitch = to;
            self.glide_left = 0;
        } else {
            self.glide_pitch = from;
            self.glide_step = (to - from) / samples as f32;
            self.glide_left = samples;
        }
    }

    fn advance(&mut self, frames: u32) {
        let n = frames.min(self.glide_left);
        self.glide_left -= n;
        self.glide_pitch = if self.glide_left == 0 {
            self.target
        } else {
            self.glide_pitch + self.glide_step * n as f32
        };
    }

    /// Moves the note to a new tuned pitch, still gliding if it was.
    fn retune(&mut self, target: f32) {
        if self.glide_left > 0 {
            self.glide_step += (target - self.target) / self.glide_left as f32;
        } else {
            self.glide_pitch = target;
        }
        self.target = target;
    }

    fn matches(&self, note_id: i32, channel: i16, key: i16) -> bool {
        NoteExpression::matches(
            note_id,
            channel,
            key,
            (self.note_id, self.channel, self.key),
        )
    }
}

#[derive(Debug)]
struct Slot<V> {
    voice: V,
    note: NoteState,
    /// Assigned to a note that hasn't ended.
    playing: bool,
    /// Key up, but the sustain pedal holds it.
    sustained: bool,
    /// Held by the sostenuto pedal.
    sostenuto: bool,
}

/// A held key, for mono and legato modes.
#[derive(Debug, Clone, Copy, PartialEq)]
struct HeldKey {
    key: u8,
    channel: u8,
    note_id: i32,
    velocity: f32,
}

/// A pool of voices and the note logic around them. See the [module docs](self).
#[derive(Debug)]
pub struct Voices<V> {
    slots: Vec<Slot<V>>,
    config: VoiceConfig,
    sample_rate: f32,
    counter: u64,
    last_pitch: Option<f32>,
    bend: [f32; 16],
    pressure: [f32; 16],
    sustain: [bool; 16],
    sostenuto: [bool; 16],
    /// Held keys, oldest first (mono and legato).
    stack: Vec<HeldKey>,
    ended: Vec<(u8, u8, i32)>,
    global_mods: ModSet,
    tuning: Tuning,
}

impl<V: Voice> Voices<V> {
    /// A pool of `config.polyphony` voices made by `make(index)`. This is the
    /// most the pool will ever hold; [`set_config`](Self::set_config) can use fewer.
    pub fn new(config: VoiceConfig, sample_rate: f64, mut make: impl FnMut(usize) -> V) -> Self {
        let sample_rate = sample_rate as f32;
        let size = config.polyphony.max(1);
        Self {
            slots: (0..size)
                .map(|i| Slot {
                    voice: make(i),
                    note: NoteState::new(0, 0, -1, 0.0),
                    playing: false,
                    sustained: false,
                    sostenuto: false,
                })
                .collect(),
            config: VoiceConfig {
                polyphony: size,
                ..config
            },
            sample_rate,
            counter: 0,
            last_pitch: None,
            bend: [0.0; 16],
            pressure: [0.0; 16],
            sustain: [false; 16],
            sostenuto: [false; 16],
            stack: Vec::with_capacity(128),
            ended: Vec::with_capacity(size * 2 + 16),
            global_mods: ModSet::default(),
            tuning: Tuning::equal(),
        }
    }

    pub fn config(&self) -> &VoiceConfig {
        &self.config
    }

    /// How many notes the current settings can play at once, to return from
    /// [`Plugin::voice_info`](crate::Plugin::voice_info).
    pub fn info(&self) -> VoiceInfo {
        VoiceInfo {
            count: match self.config.mode {
                VoiceMode::Poly => (self.config.polyphony / self.config.unison.max(1)).max(1),
                VoiceMode::Mono | VoiceMode::Legato => 1,
            } as u32,
            capacity: self.slots.len() as u32,
            // playing a key again takes over its voice
            overlapping: false,
        }
    }

    /// Changes the settings, for example from parameters once per block.
    /// Lowering the polyphony stops the voices above it. Real-time safe.
    pub fn set_config(&mut self, config: VoiceConfig) {
        let polyphony = config.polyphony.clamp(1, self.slots.len());
        self.config = VoiceConfig {
            polyphony,
            unison: config.unison.clamp(1, polyphony),
            ..config
        };
        for i in polyphony..self.slots.len() {
            self.stop(i);
        }
    }

    /// Plays every note in `tuning` from now on (see [`crate::tuning`]).
    /// Notes already playing move to their key's new pitch at once (a glide
    /// carries on to it); keys the tuning leaves silent don't start notes.
    /// Real-time safe: call it from `process` when the tuning changes, or
    /// every block for a tuning that moves (MTS-ESP).
    pub fn set_tuning(&mut self, tuning: &Tuning) {
        if *tuning == self.tuning {
            return;
        }
        self.tuning = *tuning;
        for slot in self.slots.iter_mut().filter(|s| s.playing) {
            if let Some(p) = tuning.pitch(slot.note.key) {
                slot.note.retune(p);
            }
        }
    }

    pub fn tuning(&self) -> &Tuning {
        &self.tuning
    }

    pub fn set_sample_rate(&mut self, sample_rate: f64) {
        let sample_rate = sample_rate as f32;
        self.sample_rate = sample_rate;
    }

    /// The voice objects, for passing settings to every voice.
    pub fn voices_mut(&mut self) -> impl Iterator<Item = &mut V> {
        self.slots.iter_mut().map(|s| &mut s.voice)
    }

    /// The voices playing notes, with what they play.
    pub fn active_mut(&mut self) -> impl Iterator<Item = (&mut V, &NoteState)> {
        self.slots
            .iter_mut()
            .filter(|s| s.playing)
            .map(|s| (&mut s.voice, &s.note))
    }

    /// Whether any voice is playing.
    pub fn is_active(&self) -> bool {
        self.slots.iter().any(|s| s.playing)
    }

    /// Stops every voice, lets go of the pedals and forgets held keys
    /// (`Plugin::reset`). Real-time safe.
    pub fn reset(&mut self) {
        for slot in &mut self.slots {
            slot.voice.reset();
            slot.playing = false;
            slot.sustained = false;
            slot.sostenuto = false;
        }
        self.stack.clear();
        self.ended.clear();
        self.bend = [0.0; 16];
        self.pressure = [0.0; 16];
        self.sustain = [false; 16];
        self.sostenuto = [false; 16];
        self.last_pitch = None;
        self.global_mods = ModSet::default();
    }

    /// Stops every playing note at once, as MIDI "all sound off" does (such
    /// as after fading out to change the sound), and reports their ends with
    /// the next [`take_note_ends`](Self::take_note_ends). Unlike
    /// [`reset`](Self::reset) it keeps the pedals, pitch bend and
    /// modulation. Real-time safe.
    pub fn stop_all(&mut self) {
        (0..self.slots.len()).for_each(|i| self.stop(i));
    }

    /// Runs a block: handles `events` at their times and calls `render` for
    /// each stretch of frames between them (never more than
    /// `config.control_frames` at once), moving glides along between calls.
    /// Note ends are left for [`take_note_ends`](Self::take_note_ends).
    pub fn process(
        &mut self,
        events: &[Event],
        frames: usize,
        mut render: impl FnMut(&mut Self, Range<usize>),
    ) {
        let chunk = self.config.control_frames.max(1);
        let mut next = 0;
        let mut start = 0;
        while start < frames {
            while let Some(e) = events.get(next).filter(|e| (e.time as usize) <= start) {
                self.handle(&e.kind);
                next += 1;
            }
            let next_time = events
                .get(next)
                .map_or(frames, |e| (e.time as usize).min(frames));
            let end = next_time.min(start + chunk).max(start + 1).min(frames);
            render(self, start..end);
            self.advance((end - start) as u32);
            start = end;
        }
        for e in &events[next..] {
            self.handle(&e.kind);
        }
    }

    /// Moves glides on by `frames` and frees voices that have gone quiet.
    /// [`process`](Self::process) calls this; call it yourself if you
    /// handle events and render your own way.
    pub fn advance(&mut self, frames: u32) {
        for i in 0..self.slots.len() {
            let slot = &mut self.slots[i];
            if !slot.playing {
                continue;
            }
            slot.note.advance(frames);
            if !slot.voice.is_active() {
                slot.playing = false;
                self.end_note(i);
            }
        }
    }

    /// Sends [`EventKind::NoteEnd`] for each note that finished since the
    /// last call, at `time`, so hosts that track notes know.
    pub fn take_note_ends(&mut self, out: &mut EventOutput, time: u32) {
        for (channel, key, note_id) in self.ended.drain(..) {
            out.push(Event::new(
                time,
                EventKind::NoteEnd {
                    channel,
                    key,
                    note_id,
                },
            ));
        }
    }

    fn end_note(&mut self, i: usize) {
        let n = &self.slots[i].note;
        // unison voices share one note: report it once, with its last voice
        let others = self.slots.iter().enumerate().any(|(j, s)| {
            j != i
                && s.playing
                && s.note.key == n.key
                && s.note.channel == n.channel
                && s.note.started == n.started
        });
        if !others && self.ended.len() < self.ended.capacity() {
            self.ended.push((n.channel, n.key, n.note_id));
        }
    }

    /// Stops slot `i` at once (stolen for nothing, or above the polyphony).
    fn stop(&mut self, i: usize) {
        let slot = &mut self.slots[i];
        if slot.playing {
            slot.voice.reset();
            slot.playing = false;
            self.end_note(i);
        }
    }

    /// Handles one event. Returns whether it was for the voices (notes,
    /// pedals, bend, pressure, expressions, all notes/sound off).
    pub fn handle(&mut self, event: &EventKind) -> bool {
        match *event {
            EventKind::NoteOn {
                channel,
                key,
                velocity,
                note_id,
            } => {
                if self.tuning.pitch(key).is_none() {
                    return true;
                }
                let held = HeldKey {
                    key,
                    channel,
                    note_id,
                    velocity,
                };
                match self.config.mode {
                    VoiceMode::Poly => self.poly_on(held),
                    VoiceMode::Mono | VoiceMode::Legato => self.mono_on(held),
                }
            }
            EventKind::NoteOff {
                channel,
                key,
                note_id,
                ..
            } => self.note_off(channel, key, note_id),
            EventKind::ControlChange { channel, cc, value } => {
                let ch = channel as usize & 15;
                match cc {
                    64 => self.set_sustain(ch, value >= 0.5),
                    66 => self.set_sostenuto(ch, value >= 0.5),
                    120 => self.stop_all(),
                    123 => self.all_notes_off(channel),
                    _ => return false,
                }
            }
            EventKind::PitchBend { channel, value } => {
                let ch = channel as usize & 15;
                self.bend[ch] = value * self.config.pitch_bend_range;
                for s in self
                    .slots
                    .iter_mut()
                    .filter(|s| s.note.channel as usize == ch)
                {
                    s.note.bend = self.bend[ch];
                }
            }
            EventKind::ChannelPressure { channel, pressure } => {
                let ch = channel as usize & 15;
                self.pressure[ch] = pressure;
                for s in self
                    .slots
                    .iter_mut()
                    .filter(|s| s.note.channel as usize == ch)
                {
                    s.note.channel_pressure = pressure;
                }
            }
            EventKind::PolyPressure {
                channel,
                key,
                pressure,
            } => {
                let i = expression_index(NoteExpression::Pressure);
                for s in self
                    .slots
                    .iter_mut()
                    .filter(|s| s.playing && s.note.matches(-1, channel as i16, key as i16))
                {
                    s.note.expressions[i] = pressure;
                }
            }
            EventKind::ParamMod {
                param,
                note_id,
                channel,
                key,
                amount,
            } => {
                if note_id < 0 && channel < 0 && key < 0 {
                    self.global_mods.set(param, amount);
                    let global = self.global_mods;
                    self.slots
                        .iter_mut()
                        .for_each(|s| s.note.global_mods = global);
                } else {
                    for s in self
                        .slots
                        .iter_mut()
                        .filter(|s| s.playing && s.note.matches(note_id, channel, key))
                    {
                        s.note.poly_mods.set(param, amount);
                    }
                }
            }
            EventKind::NoteExpression {
                note_id,
                channel,
                key,
                expression,
                value,
            } => {
                let i = expression_index(expression);
                for s in self
                    .slots
                    .iter_mut()
                    .filter(|s| s.playing && s.note.matches(note_id, channel, key))
                {
                    s.note.expressions[i] = value;
                }
            }
            _ => return false,
        }
        true
    }

    fn glide_samples(&self, legato: bool) -> u32 {
        let on = match self.config.glide {
            Glide::Off => false,
            Glide::Always => true,
            Glide::Legato => legato,
        };
        if on {
            (self.config.glide_time.max(0.0) * self.sample_rate) as u32
        } else {
            0
        }
    }

    fn fresh_note(&mut self, held: HeldKey) -> NoteState {
        self.counter += 1;
        let ch = held.channel as usize & 15;
        NoteState {
            bend: self.bend[ch],
            channel_pressure: self.pressure[ch],
            global_mods: self.global_mods,
            started: self.counter,
            ..NoteState::new(held.key, held.channel, held.note_id, held.velocity)
        }
        .tuned(self.tuning.pitch(held.key).unwrap_or(held.key as f32))
    }

    fn poly_on(&mut self, held: HeldKey) {
        let legato = self.slots.iter().any(|s| s.playing && s.note.held);
        let glide = self.glide_samples(legato);
        let from = self.last_pitch;
        let mut note = self.fresh_note(held);
        let unison = self.config.unison.clamp(1, self.config.polyphony);
        note.unison_count = unison as u8;
        let mut taken = [false; 256];
        for u in 0..unison {
            let Some(i) = self.pick_slot(held.channel, held.key, &taken) else {
                break;
            };
            taken[i.min(255)] = true;
            let replacing_other = {
                let s = &self.slots[i];
                s.playing && !(s.note.key == held.key && s.note.channel == held.channel)
            };
            if replacing_other {
                self.end_note(i);
            } else if self.slots[i].playing && self.slots[i].note.started != note.started {
                // the same key again: the old note ends here too
                self.end_note(i);
            }
            let slot = &mut self.slots[i];
            slot.note = NoteState {
                unison_index: u as u8,
                ..note
            };
            if let Some(from) = from {
                slot.note.glide_from(from, glide);
            }
            slot.playing = true;
            slot.sustained = false;
            slot.sostenuto = false;
            slot.voice.start(&slot.note);
        }
        self.last_pitch = Some(self.tuning.pitch(held.key).unwrap_or(held.key as f32));
    }

    /// A slot for a new note: one already on this key, a free one, then a stolen one.
    fn pick_slot(&self, channel: u8, key: u8, taken: &[bool; 256]) -> Option<usize> {
        let n = self.config.polyphony;
        let usable = |i: &usize| !taken[(*i).min(255)];
        let same = (0..n).filter(usable).find(|&i| {
            let s = &self.slots[i];
            s.playing && s.note.key == key && s.note.channel == channel
        });
        let free = || (0..n).filter(usable).find(|&i| !self.slots[i].playing);
        same.or_else(free).or_else(|| {
            let score = |i: usize| -> f32 {
                let s = &self.slots[i];
                match self.config.stealing {
                    Stealing::Oldest | Stealing::None => s.note.started as f32,
                    Stealing::Quietest => s.voice.level(),
                    Stealing::Lowest => s.note.key as f32,
                    Stealing::Highest => -(s.note.key as f32),
                }
            };
            if self.config.stealing == Stealing::None {
                return None;
            }
            // released voices first
            (0..n).filter(usable).min_by(|&a, &b| {
                let ha = self.slots[a].note.held;
                let hb = self.slots[b].note.held;
                ha.cmp(&hb).then(score(a).total_cmp(&score(b)))
            })
        })
    }

    fn mono_slots(&self) -> Range<usize> {
        0..self.config.unison.clamp(1, self.config.polyphony)
    }

    fn mono_on(&mut self, held: HeldKey) {
        let legato_played = !self.stack.is_empty();
        self.stack
            .retain(|k| !(k.key == held.key && k.channel == held.channel));
        if self.stack.len() == self.stack.capacity() {
            self.stack.remove(0);
        }
        self.stack.push(held);
        self.mono_play(held, legato_played, true);
    }

    /// Plays `held` on the mono voices. `fresh_key` is false when returning
    /// to an older held key.
    fn mono_play(&mut self, held: HeldKey, legato: bool, fresh_key: bool) {
        let glide = self.glide_samples(legato);
        let sounding = self.mono_slots().any(|i| self.slots[i].playing);
        let restart = !(self.config.mode == VoiceMode::Legato && legato && sounding);
        let mut note = self.fresh_note(held);
        if !fresh_key || !restart {
            // keep the old note's velocity when sliding
            if let Some(s) = self
                .mono_slots()
                .map(|i| &self.slots[i])
                .find(|s| s.playing)
            {
                note.velocity = s.note.velocity;
            }
        }
        let unison = self.mono_slots().len();
        note.unison_count = unison as u8;
        let from = self
            .mono_slots()
            .find(|&i| self.slots[i].playing)
            .map(|i| self.slots[i].note.glide_pitch)
            .or(self.last_pitch);
        for (u, i) in self.mono_slots().enumerate() {
            if self.slots[i].playing && restart {
                self.end_note(i);
            }
            let keep_expressions = !restart && self.slots[i].playing;
            let old = self.slots[i].note;
            let slot = &mut self.slots[i];
            slot.note = NoteState {
                unison_index: u as u8,
                ..note
            };
            if keep_expressions {
                slot.note.expressions = old.expressions;
                slot.note.poly_mods = old.poly_mods;
                slot.note.started = old.started;
            }
            if let Some(from) = from {
                slot.note.glide_from(from, glide);
            }
            slot.sustained = false;
            slot.sostenuto = false;
            if restart || !slot.playing {
                slot.playing = true;
                slot.voice.start(&slot.note);
            }
        }
        self.last_pitch = Some(self.tuning.pitch(held.key).unwrap_or(held.key as f32));
    }

    fn note_off(&mut self, channel: u8, key: u8, note_id: i32) {
        let ch = channel as usize & 15;
        if self.config.mode != VoiceMode::Poly {
            let was_top = self
                .stack
                .last()
                .is_some_and(|k| k.key == key && k.channel == channel);
            self.stack
                .retain(|k| !(k.key == key && k.channel == channel));
            if !was_top {
                return;
            }
            if let Some(&back) = self.stack.last() {
                self.mono_play(back, true, false);
                return;
            }
        }
        for i in 0..self.config.polyphony {
            let pedal = self.sustain[ch];
            let slot = &mut self.slots[i];
            let n = &slot.note;
            let mine = slot.playing
                && n.held
                && n.channel == channel
                && (self.config.mode != VoiceMode::Poly || n.key == key)
                && (note_id < 0 || n.note_id < 0 || n.note_id == note_id);
            if !mine {
                continue;
            }
            if pedal || slot.sostenuto {
                slot.sustained = true;
            } else {
                slot.note.held = false;
                slot.voice.release(&slot.note);
            }
        }
    }

    fn set_sustain(&mut self, ch: usize, down: bool) {
        self.sustain[ch] = down;
        if !down {
            self.let_go(ch);
        }
    }

    fn set_sostenuto(&mut self, ch: usize, down: bool) {
        self.sostenuto[ch] = down;
        for s in self
            .slots
            .iter_mut()
            .filter(|s| s.playing && s.note.channel as usize == ch)
        {
            if down {
                // holds only the notes down when the pedal goes down
                s.sostenuto = s.note.held && !s.sustained;
            } else {
                s.sostenuto = false;
            }
        }
        if !down {
            self.let_go(ch);
        }
    }

    /// Releases notes on `ch` whose key is up and no pedal holds any more.
    fn let_go(&mut self, ch: usize) {
        let sustain = self.sustain[ch];
        for s in self
            .slots
            .iter_mut()
            .filter(|s| s.playing && s.note.channel as usize == ch)
        {
            if s.sustained && !sustain && !s.sostenuto {
                s.sustained = false;
                s.note.held = false;
                s.voice.release(&s.note);
            }
        }
    }

    fn all_notes_off(&mut self, channel: u8) {
        self.stack.retain(|k| k.channel != channel);
        for s in self
            .slots
            .iter_mut()
            .filter(|s| s.playing && s.note.channel == channel && s.note.held)
        {
            s.sustained = false;
            s.sostenuto = false;
            s.note.held = false;
            s.voice.release(&s.note);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Records what it's told; rings for `tail` samples after release.
    #[derive(Debug, Default)]
    struct Probe {
        starts: u32,
        gate: bool,
        tail: u32,
        level: f32,
    }

    impl Voice for Probe {
        fn start(&mut self, note: &NoteState) {
            self.starts += 1;
            self.gate = true;
            self.tail = 100;
            self.level = note.velocity;
        }
        fn release(&mut self, _: &NoteState) {
            self.gate = false;
        }
        fn is_active(&self) -> bool {
            self.gate || self.tail > 0
        }
        fn reset(&mut self) {
            self.gate = false;
            self.tail = 0;
        }
        fn level(&self) -> f32 {
            self.level
        }
    }

    fn voices(config: VoiceConfig) -> Voices<Probe> {
        Voices::new(config, 1000.0, |_| Probe::default())
    }

    fn on(key: u8) -> EventKind {
        EventKind::NoteOn {
            channel: 0,
            key,
            velocity: key as f32 / 127.0,
            note_id: key as i32,
        }
    }

    fn off(key: u8) -> EventKind {
        EventKind::NoteOff {
            channel: 0,
            key,
            velocity: 0.5,
            note_id: -1,
        }
    }

    fn cc(cc: u8, value: f32) -> EventKind {
        EventKind::ControlChange {
            channel: 0,
            cc,
            value,
        }
    }

    fn keys(v: &mut Voices<Probe>) -> Vec<u8> {
        let mut k: Vec<u8> = v.active_mut().map(|(_, n)| n.key).collect();
        k.sort_unstable();
        k
    }

    /// Lets released voices ring out.
    fn ring_out(v: &mut Voices<Probe>) {
        for s in v.voices_mut() {
            if !s.gate {
                s.tail = 0;
            }
        }
        v.advance(1);
    }

    #[test]
    fn steals_released_voices_before_held_ones() {
        let mut v = voices(VoiceConfig {
            polyphony: 3,
            ..VoiceConfig::default()
        });
        for k in [60, 62, 64] {
            v.handle(&on(k));
        }
        v.handle(&off(62)); // still ringing
        v.handle(&on(65));
        assert_eq!(keys(&mut v), [60, 64, 65], "the released note goes first");
        v.handle(&on(67));
        assert_eq!(keys(&mut v), [64, 65, 67], "then the oldest");

        let mut out = EventOutput::with_capacity(8);
        v.take_note_ends(&mut out, 0);
        let ended: Vec<_> = out.events().iter().map(|e| e.kind).collect();
        assert_eq!(
            ended,
            [
                EventKind::NoteEnd {
                    channel: 0,
                    key: 62,
                    note_id: 62
                },
                EventKind::NoteEnd {
                    channel: 0,
                    key: 60,
                    note_id: 60
                }
            ]
        );
    }

    #[test]
    fn stealing_modes() {
        for (stealing, expect) in [
            (Stealing::Lowest, vec![64, 65, 67]),
            (Stealing::Highest, vec![60, 64, 67]),
            (Stealing::Quietest, vec![64, 65, 67]),
            (Stealing::None, vec![60, 64, 65]),
        ] {
            let mut v = voices(VoiceConfig {
                polyphony: 3,
                stealing,
                ..VoiceConfig::default()
            });
            for k in [64, 60, 65, 67] {
                v.handle(&on(k));
            }
            assert_eq!(keys(&mut v), expect, "{stealing:?}");
        }
    }

    #[test]
    fn the_same_key_reuses_its_voice_and_voices_end_after_their_tail() {
        let mut v = voices(VoiceConfig::default());
        v.handle(&on(60));
        v.handle(&off(60));
        v.handle(&on(60));
        assert_eq!(keys(&mut v), [60]);
        assert_eq!(v.voices_mut().map(|p| p.starts).sum::<u32>(), 2);
        v.handle(&off(60));
        v.advance(1);
        assert!(v.is_active(), "still ringing");
        ring_out(&mut v);
        assert!(!v.is_active());
    }

    #[test]
    fn sustain_and_sostenuto_pedals() {
        let mut v = voices(VoiceConfig::default());
        v.handle(&on(60));
        v.handle(&cc(64, 1.0));
        v.handle(&off(60));
        v.handle(&on(62));
        v.handle(&off(62));
        assert!(v.active_mut().all(|(p, _)| p.gate), "sustained");
        v.handle(&cc(64, 0.0));
        assert!(
            v.active_mut().all(|(p, _)| !p.gate),
            "released with the pedal"
        );

        // sostenuto holds only the notes down when it's pressed
        let mut v = voices(VoiceConfig::default());
        v.handle(&on(48));
        v.handle(&cc(66, 1.0));
        v.handle(&on(60));
        v.handle(&off(48));
        v.handle(&off(60));
        let gates: Vec<_> = v.active_mut().map(|(p, n)| (n.key, p.gate)).collect();
        assert_eq!(gates, [(48, true), (60, false)]);
        v.handle(&cc(66, 0.0));
        assert!(v.active_mut().all(|(p, _)| !p.gate));
    }

    #[test]
    fn legato_slides_without_restarting_and_returns_to_held_keys() {
        let mut v = voices(VoiceConfig {
            mode: VoiceMode::Legato,
            glide: Glide::Legato,
            glide_time: 0.1, // 100 samples at 1 kHz
            ..VoiceConfig::default()
        });
        v.handle(&on(60));
        v.handle(&on(72));
        let (starts, pitch) = v
            .active_mut()
            .map(|(p, n)| (p.starts, n.pitch()))
            .next()
            .unwrap();
        assert_eq!(starts, 1, "legato: no restart");
        assert_eq!(pitch, 60.0, "the glide starts at the old note");
        v.advance(50);
        let pitch = v.active_mut().next().unwrap().1.pitch();
        assert!((pitch - 66.0).abs() < 1e-3, "halfway: {pitch}");
        v.advance(50);
        assert_eq!(v.active_mut().next().unwrap().1.pitch(), 72.0);

        v.handle(&off(72));
        let (gate, note) = v.active_mut().map(|(p, n)| (p.gate, *n)).next().unwrap();
        assert!(gate && note.key == 60, "back to the key still held");
        v.handle(&off(60));
        assert!(v.active_mut().all(|(p, _)| !p.gate));
    }

    #[test]
    fn mono_restarts_each_note() {
        let mut v = voices(VoiceConfig {
            mode: VoiceMode::Mono,
            ..VoiceConfig::default()
        });
        v.handle(&on(60));
        v.handle(&on(64));
        assert_eq!(keys(&mut v), [64]);
        assert_eq!(v.voices_mut().map(|p| p.starts).sum::<u32>(), 2);
        let mut out = EventOutput::with_capacity(4);
        v.take_note_ends(&mut out, 0);
        assert_eq!(
            out.events().len(),
            1,
            "the first note ended when the second took over"
        );
    }

    #[test]
    fn unison_bend_and_expressions() {
        let mut v = voices(VoiceConfig {
            unison: 3,
            pitch_bend_range: 12.0,
            ..VoiceConfig::default()
        });
        v.handle(&EventKind::PitchBend {
            channel: 0,
            value: 0.5,
        });
        v.handle(&on(60));
        let spreads: Vec<_> = v.active_mut().map(|(_, n)| n.unison_spread()).collect();
        assert_eq!(spreads, [-1.0, 0.0, 1.0]);
        assert!(
            v.active_mut().all(|(_, n)| n.pitch() == 66.0),
            "bend carried into new notes"
        );
        v.handle(&EventKind::NoteExpression {
            note_id: 60,
            channel: -1,
            key: -1,
            expression: NoteExpression::Tuning,
            value: 0.5,
        });
        v.handle(&EventKind::PolyPressure {
            channel: 0,
            key: 60,
            pressure: 0.7,
        });
        for (_, n) in v.active_mut() {
            assert_eq!(n.pitch(), 66.5);
            assert_eq!(n.pressure(), 0.7);
        }
        // three voices, one note: it ends once
        v.handle(&cc(120, 1.0));
        let mut out = EventOutput::with_capacity(8);
        v.take_note_ends(&mut out, 5);
        assert_eq!(
            out.events(),
            [Event::new(
                5,
                EventKind::NoteEnd {
                    channel: 0,
                    key: 60,
                    note_id: 60
                }
            )]
        );
    }

    #[test]
    fn polyphonic_and_global_modulation() {
        use ichos_params::{FloatParam, FloatRange};
        let cutoff = FloatParam::new(
            "cutoff",
            "Cutoff",
            1000.0,
            FloatRange::Linear {
                min: 0.0,
                max: 2000.0,
            },
        )
        .with_poly_modulation();
        let id = cutoff.hash();
        let mut v = voices(VoiceConfig::default());
        v.handle(&on(60));
        v.handle(&on(64));
        let m = |note_id, amount| EventKind::ParamMod {
            param: id,
            note_id,
            channel: -1,
            key: -1,
            amount,
        };
        v.handle(&m(64, 0.25));
        let got: Vec<_> = v.active_mut().map(|(_, n)| n.modulated(&cutoff)).collect();
        assert_eq!(got, [1000.0, 1500.0], "only note 64");
        v.handle(&m(-1, -0.1));
        let got: Vec<_> = v
            .active_mut()
            .map(|(_, n)| n.modulate(&cutoff, 1000.0))
            .collect();
        assert_eq!(got, [800.0, 1300.0], "global adds to every note");
        // a new note starts with no polyphonic modulation, but the global one
        v.handle(&on(67));
        let n = v
            .active_mut()
            .find(|(_, n)| n.key == 67)
            .unwrap()
            .1
            .param_mod(id);
        assert!((n + 0.1).abs() < 1e-6);
        assert_eq!(cutoff.plain(), 1000.0, "the parameter itself never moves");
    }

    #[test]
    fn process_splits_at_events_and_control_frames() {
        let mut v = voices(VoiceConfig {
            control_frames: 16,
            ..VoiceConfig::default()
        });
        let events = [Event::new(5, on(60)), Event::new(40, off(60))];
        let mut seen = Vec::new();
        v.process(&events, 64, |v, range| seen.push((range, v.is_active())));
        let ranges: Vec<_> = seen.iter().map(|(r, _)| r.clone()).collect();
        assert_eq!(ranges, [0..5, 5..21, 21..37, 37..40, 40..56, 56..64]);
        assert!(!seen[0].1 && seen[1].1);
    }

    #[test]
    fn lowering_polyphony_stops_extra_voices() {
        let mut v = voices(VoiceConfig {
            polyphony: 4,
            ..VoiceConfig::default()
        });
        for k in [60, 62, 64, 65] {
            v.handle(&on(k));
        }
        v.set_config(VoiceConfig {
            polyphony: 2,
            ..*v.config()
        });
        assert_eq!(keys(&mut v).len(), 2);
        v.set_config(VoiceConfig {
            polyphony: 99,
            ..*v.config()
        });
        assert_eq!(v.config().polyphony, 4, "never past the pool");
    }

    #[test]
    fn notes_play_in_the_tuning_and_follow_changes() {
        use crate::tuning::{KeyboardMap, Scale, Tuning};
        let pitches = |v: &mut Voices<Probe>| -> Vec<f32> {
            v.active_mut().map(|(_, n)| n.pitch()).collect()
        };
        // 19 equal steps from middle C, and a map leaving C#4 silent
        let mut map = KeyboardMap::default();
        map.degrees = (0..12).map(|d| (d != 1).then_some(d)).collect();
        map.octave_degree = 12;
        let nineteen = Tuning::new(&Scale::equal(19, 1200.0), &map);
        let mut v = voices(VoiceConfig::default());
        v.set_tuning(&nineteen);
        v.handle(&on(62));
        let p = pitches(&mut v)[0];
        assert!((p - (60.0 + 2.0 * 12.0 / 19.0)).abs() < 1e-4, "{p}");
        // a silent key starts nothing
        v.handle(&on(61));
        assert_eq!(keys(&mut v), [62]);
        // back to equal temperament: the held note moves at once, with bend
        v.handle(&EventKind::PitchBend {
            channel: 0,
            value: 0.5,
        });
        v.set_tuning(&Tuning::equal());
        assert!((pitches(&mut v)[0] - 63.0).abs() < 1e-4);
        assert_eq!(v.tuning(), &Tuning::equal());

        // a glide runs between tuned pitches, and a retune mid-glide still
        // lands on the new pitch on time
        let mut v = voices(VoiceConfig {
            mode: VoiceMode::Mono,
            glide: Glide::Always,
            glide_time: 0.1,
            ..VoiceConfig::default()
        });
        v.set_tuning(&nineteen);
        v.handle(&on(60));
        v.handle(&on(64));
        v.advance(50);
        let half = pitches(&mut v)[0];
        let (from, to) = (nineteen.pitch(60).unwrap(), nineteen.pitch(64).unwrap());
        assert!((half - (from + to) / 2.0).abs() < 1e-3, "{half}");
        v.set_tuning(&Tuning::equal());
        v.advance(50);
        assert!((pitches(&mut v)[0] - 64.0).abs() < 1e-4);
    }

    #[test]
    fn info_counts_notes_not_voices() {
        let config = VoiceConfig {
            polyphony: 16,
            ..VoiceConfig::default()
        };
        let mut v = Voices::new(config, 48_000.0, |_| Probe::default());
        let mut counts = |config| {
            v.set_config(config);
            (v.info().count, v.info().capacity)
        };
        assert_eq!(counts(config), (16, 16));
        let fewer = VoiceConfig {
            polyphony: 8,
            ..config
        };
        assert_eq!(counts(fewer), (8, 16));
        assert_eq!(counts(VoiceConfig { unison: 3, ..fewer }), (2, 16));
        let mono = VoiceConfig {
            mode: VoiceMode::Mono,
            ..config
        };
        assert_eq!(counts(mono), (1, 16));
    }
}
