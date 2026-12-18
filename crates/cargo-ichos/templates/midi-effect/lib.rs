//! __DISPLAY__: an arpeggiator. Hold a chord and it plays the notes one at a
//! time, at the host's tempo, over one or more octaves. Put it before an
//! instrument: it takes notes in and sends notes out, and makes no sound.
//!
//! Everything that isn't a note (controllers, pitch bend, pressure) passes
//! straight through.

use ichos::Preset;
use ichos::prelude::*;

/// How long each step is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Rate {
    Quarter,
    Eighth,
    Sixteenth,
    ThirtySecond,
}

impl ParamEnum for Rate {
    const NAMES: &'static [&'static str] = &["1/4", "1/8", "1/16", "1/32"];
    fn from_index(index: usize) -> Self {
        [
            Self::Quarter,
            Self::Eighth,
            Self::Sixteenth,
            Self::ThirtySecond,
        ][index]
    }
    fn index(self) -> usize {
        self as usize
    }
}

impl Rate {
    fn beats(self) -> f64 {
        match self {
            Self::Quarter => 1.0,
            Self::Eighth => 0.5,
            Self::Sixteenth => 0.25,
            Self::ThirtySecond => 0.125,
        }
    }
}

/// The order the held notes play in.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Direction {
    Up,
    Down,
    UpDown,
    /// In the order the keys were pressed.
    AsPlayed,
}

impl ParamEnum for Direction {
    const NAMES: &'static [&'static str] = &["Up", "Down", "Up/Down", "As played"];
    fn from_index(index: usize) -> Self {
        [Self::Up, Self::Down, Self::UpDown, Self::AsPlayed][index]
    }
    fn index(self) -> usize {
        self as usize
    }
}

#[derive(Params)]
pub struct __TYPE__Params {
    pub rate: EnumParam<Rate>,
    pub direction: EnumParam<Direction>,
    pub octaves: IntParam,
    /// How much of each step the note holds for.
    pub gate: FloatParam,
}

impl Default for __TYPE__Params {
    fn default() -> Self {
        Self {
            rate: EnumParam::new("rate", "Rate", Rate::Sixteenth),
            direction: EnumParam::new("direction", "Direction", Direction::Up),
            octaves: IntParam::new("octaves", "Octaves", 1, 1..=4),
            gate: FloatParam::new(
                "gate",
                "Gate",
                0.5,
                FloatRange::Linear {
                    min: 0.05,
                    max: 1.0,
                },
            ),
        }
    }
}

/// Most keys held at once.
const MAX_HELD: usize = 32;

#[derive(Debug, Clone, Copy, Default)]
struct Held {
    channel: u8,
    key: u8,
    velocity: f32,
}

pub struct __TYPE__ {
    params: Arc<__TYPE__Params>,
    /// Held keys in the order they were pressed. A fixed array: `process`
    /// mustn't allocate.
    held: [Held; MAX_HELD],
    held_len: usize,
    /// Which step of the pattern plays next.
    step: usize,
    /// Samples until the next step, and until the sounding note ends.
    until_step: f64,
    until_off: f64,
    sounding: Option<Held>,
}

impl Default for __TYPE__ {
    fn default() -> Self {
        Self {
            params: Arc::new(__TYPE__Params::default()),
            held: [Held::default(); MAX_HELD],
            held_len: 0,
            step: 0,
            until_step: 0.0,
            until_off: 0.0,
            sounding: None,
        }
    }
}

/// The parameter values one block uses.
struct Settings {
    step_len: f64,
    gate_len: f64,
    direction: Direction,
    octaves: usize,
}

impl __TYPE__ {
    /// The note for pattern step `step`.
    fn note_at(&self, step: usize, s: &Settings) -> Held {
        let mut notes = self.held;
        let notes = &mut notes[..self.held_len];
        if s.direction != Direction::AsPlayed {
            notes.sort_unstable_by_key(|n| n.key); // in place: no allocation
        }
        let span = notes.len() * s.octaves; // notes over every octave
        let index = match s.direction {
            Direction::Down => span - 1 - step % span,
            Direction::UpDown if span > 1 => {
                let i = step % (2 * span - 2); // up, then back down without repeating the ends
                if i < span { i } else { 2 * span - 2 - i }
            }
            _ => step % span,
        };
        let note = notes[index % notes.len()];
        let key = note.key as usize + 12 * (index / notes.len());
        Held {
            key: key.min(127) as u8,
            ..note
        }
    }

    /// Plays the pattern from `from` up to `to` (frames in this block).
    fn run(&mut self, from: u32, to: u32, s: &Settings, out: &mut EventOutput) {
        let mut now = f64::from(from);
        loop {
            let off_at = if self.sounding.is_some() {
                now + self.until_off
            } else {
                f64::INFINITY
            };
            let step_at = if self.held_len > 0 {
                now + self.until_step
            } else {
                f64::INFINITY
            };
            let next = off_at.min(step_at);
            if next >= f64::from(to) {
                let elapsed = f64::from(to) - now;
                self.until_off -= elapsed;
                self.until_step -= elapsed;
                return;
            }
            self.until_off -= next - now;
            self.until_step -= next - now;
            now = next;
            let time = now as u32;
            if let Some(n) = self.sounding.filter(|_| off_at <= next || step_at <= next) {
                // the gate ended, or a new step starts while it still sounds
                out.push(Event::new(
                    time,
                    EventKind::NoteOff {
                        channel: n.channel,
                        key: n.key,
                        velocity: 0.0,
                        note_id: -1,
                    },
                ));
                self.sounding = None;
            }
            if step_at <= next {
                let n = self.note_at(self.step, s);
                out.push(Event::new(
                    time,
                    EventKind::NoteOn {
                        channel: n.channel,
                        key: n.key,
                        velocity: n.velocity,
                        note_id: -1,
                    },
                ));
                self.sounding = Some(n);
                self.step += 1;
                self.until_step = s.step_len;
                self.until_off = s.gate_len;
            }
        }
    }
}

impl Plugin for __TYPE__ {
    const INFO: PluginInfo = PluginInfo {
        name: "__DISPLAY__",
        vendor: "Example",
        id: "com.example.__CRATE__",
        version: env!("CARGO_PKG_VERSION"),
        ..PluginInfo::midi_effect()
    };
    type Params = __TYPE__Params;

    fn params(&self) -> Arc<__TYPE__Params> {
        self.params.clone()
    }

    fn reset(&mut self) {
        self.held_len = 0;
        self.sounding = None;
        self.step = 0;
    }

    fn process(&mut self, buffer: &mut Buffer, context: &mut ProcessContext) -> ProcessStatus {
        let p = &*self.params;
        let tempo = context.transport.tempo.unwrap_or(120.0);
        let step_len = 60.0 / tempo * p.rate.value().beats() * context.sample_rate;
        let s = Settings {
            step_len,
            gate_len: step_len * f64::from(p.gate.value()),
            direction: p.direction.value(),
            octaves: p.octaves.value() as usize,
        };
        let mut now = 0;
        for event in context.events {
            self.run(now, event.time, &s, context.output_events);
            now = event.time;
            match event.kind {
                EventKind::NoteOn {
                    channel,
                    key,
                    velocity,
                    ..
                } => {
                    if self.held_len == 0 {
                        // the first key starts the pattern at once
                        self.step = 0;
                        self.until_step = 0.0;
                    }
                    if self.held_len < MAX_HELD
                        && !self.held[..self.held_len].iter().any(|h| h.key == key)
                    {
                        self.held[self.held_len] = Held {
                            channel,
                            key,
                            velocity,
                        };
                        self.held_len += 1;
                    }
                }
                EventKind::NoteOff { key, .. } => {
                    if let Some(i) = self.held[..self.held_len].iter().position(|h| h.key == key) {
                        self.held.copy_within(i + 1..self.held_len, i);
                        self.held_len -= 1;
                    }
                }
                // keys turn into other keys, so per-key pressure has nowhere to go
                EventKind::PolyPressure { .. } => {}
                other => {
                    context.output_events.push(Event::new(event.time, other));
                }
            }
        }
        self.run(now, buffer.frames() as u32, &s, context.output_events);
        ProcessStatus::Normal
    }

    fn factory_presets() -> Vec<Preset> {
        [
            include_str!("../presets/init.ichospreset"),
            include_str!("../presets/fast-up-down.ichospreset"),
        ]
        .iter()
        .map(|text| Preset::parse(text).expect("factory presets are valid"))
        .collect()
    }

    fn editor(&mut self) -> Option<Box<dyn Editor>> {
        Some(ichos::gui::create_editor(
            (340, 190),
            self.params.clone(),
            |ui, params| {
                ui.heading("__DISPLAY__");
                ichos::gui::generic_ui(ui, &**params);
            },
        ))
    }
}

ichos::clap::export_clap!(__TYPE__);
ichos::vst3::export_vst3!(__TYPE__);
ichos::lv2::export_lv2!(__TYPE__);
