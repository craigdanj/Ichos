//! A MIDI effect: each note played becomes a chord, built on it.
//!
//! It shows what a MIDI effect needs to get right: the notes a chord started
//! are remembered, so the note-off ends the same chord even if the settings
//! change while it's held, and two chords sharing a note don't cut each other
//! off. Everything else (controllers, pitch bend, pressure) passes through.

use ichos::prelude::*;

/// The chord built on each note, as semitones above it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Chord {
    Octave,
    Fifth,
    Major,
    Minor,
    Sus4,
    Major7,
    Minor7,
}

impl Chord {
    const ALL: [Self; 7] = [
        Self::Octave,
        Self::Fifth,
        Self::Major,
        Self::Minor,
        Self::Sus4,
        Self::Major7,
        Self::Minor7,
    ];

    /// Semitones above the root, root included.
    pub fn intervals(self) -> &'static [i8] {
        match self {
            Self::Octave => &[0, 12],
            Self::Fifth => &[0, 7, 12],
            Self::Major => &[0, 4, 7],
            Self::Minor => &[0, 3, 7],
            Self::Sus4 => &[0, 5, 7],
            Self::Major7 => &[0, 4, 7, 11],
            Self::Minor7 => &[0, 3, 7, 10],
        }
    }
}

impl ParamEnum for Chord {
    const NAMES: &'static [&'static str] = &[
        "Octave", "Fifth", "Major", "Minor", "Sus4", "Major 7", "Minor 7",
    ];
    fn from_index(index: usize) -> Self {
        Self::ALL[index]
    }
    fn index(self) -> usize {
        self as usize
    }
}

#[derive(Params)]
#[allow(missing_debug_implementations)]
pub struct ChordParams {
    pub chord: EnumParam<Chord>,
    pub transpose: IntParam,
    /// Velocity of the added notes against the one played.
    pub added_velocity: FloatParam,
}

impl Default for ChordParams {
    fn default() -> Self {
        Self {
            chord: EnumParam::new("chord", "Chord", Chord::Major),
            transpose: IntParam::new("transpose", "Transpose", 0, -24..=24).with_unit(" st"),
            added_velocity: FloatParam::new(
                "added_velocity",
                "Added velocity",
                0.8,
                FloatRange::Linear { min: 0.0, max: 1.0 },
            ),
        }
    }
}

/// Most notes one chord holds.
const MAX_CHORD: usize = 4;

#[allow(missing_debug_implementations)]
pub struct Chords {
    params: Arc<ChordParams>,
    /// The notes each held input note started, by channel and key.
    held: Box<[[[Option<u8>; MAX_CHORD]; 128]; 16]>,
    /// How many held chords use each output note, so shared notes end only
    /// when the last chord using them does.
    sounding: Box<[[u8; 128]; 16]>,
}

impl Default for Chords {
    fn default() -> Self {
        Self {
            params: Arc::new(ChordParams::default()),
            held: Box::new([[[None; MAX_CHORD]; 128]; 16]),
            sounding: Box::new([[0; 128]; 16]),
        }
    }
}

impl Plugin for Chords {
    const INFO: PluginInfo = PluginInfo {
        name: "Ichos Chords",
        vendor: "Ichos",
        id: "dev.ichos.chords",
        ..PluginInfo::midi_effect()
    };
    type Params = ChordParams;

    fn params(&self) -> Arc<ChordParams> {
        self.params.clone()
    }

    fn reset(&mut self) {
        self.held
            .iter_mut()
            .flatten()
            .for_each(|n| *n = [None; MAX_CHORD]);
        self.sounding.iter_mut().for_each(|c| c.fill(0));
    }

    fn process(&mut self, _: &mut Buffer, context: &mut ProcessContext) -> ProcessStatus {
        let chord = self.params.chord.value();
        let transpose = self.params.transpose.value();
        let added_velocity = self.params.added_velocity.value();
        for event in context.events {
            let at = event.time;
            match event.kind {
                EventKind::NoteOn {
                    channel,
                    key,
                    velocity,
                    ..
                } => {
                    let ch = usize::from(channel & 0x0F);
                    // a repeated key ends its previous chord first
                    self.release(ch, key, at, context.output_events);
                    let mut notes = [None; MAX_CHORD];
                    for (slot, &interval) in notes.iter_mut().zip(chord.intervals()) {
                        let Ok(note) =
                            u8::try_from(i32::from(key) + transpose + i32::from(interval))
                        else {
                            continue;
                        };
                        if note > 127 {
                            continue;
                        }
                        *slot = Some(note);
                        let count = &mut self.sounding[ch][usize::from(note)];
                        if *count == 0 {
                            let velocity = if interval == 0 {
                                velocity
                            } else {
                                velocity * added_velocity
                            };
                            context.output_events.push(Event::new(
                                at,
                                EventKind::NoteOn {
                                    channel,
                                    key: note,
                                    velocity: velocity.max(1.0 / 127.0),
                                    note_id: -1,
                                },
                            ));
                        }
                        *count = count.saturating_add(1);
                    }
                    self.held[ch][usize::from(key & 0x7F)] = notes;
                }
                EventKind::NoteOff { channel, key, .. } => {
                    self.release(usize::from(channel & 0x0F), key, at, context.output_events);
                }
                // played keys turn into other keys, so per-key pressure has nowhere to go
                EventKind::PolyPressure { .. } => {}
                other => {
                    context.output_events.push(Event::new(at, other));
                }
            }
        }
        ProcessStatus::Normal
    }

    fn editor(&mut self) -> Option<Box<dyn Editor>> {
        let params = self.params.clone();
        Some(ichos::gui::create_editor(
            (320, 150),
            params,
            |ui, params| {
                ui.heading(Self::INFO.name);
                ichos::gui::generic_ui(ui, &**params);
            },
        ))
    }
}

impl Chords {
    /// Ends the chord `key` started on channel `ch`, if any.
    fn release(&mut self, ch: usize, key: u8, at: u32, out: &mut EventOutput) {
        let notes = std::mem::replace(
            &mut self.held[ch][usize::from(key & 0x7F)],
            [None; MAX_CHORD],
        );
        for note in notes.into_iter().flatten() {
            let count = &mut self.sounding[ch][usize::from(note)];
            *count = count.saturating_sub(1);
            if *count == 0 {
                out.push(Event::new(
                    at,
                    EventKind::NoteOff {
                        channel: ch as u8,
                        key: note,
                        velocity: 0.5,
                        note_id: -1,
                    },
                ));
            }
        }
    }
}

ichos::clap::export_clap!(Chords);
ichos::vst3::export_vst3!(Chords);
ichos::lv2::export_lv2!(Chords);
