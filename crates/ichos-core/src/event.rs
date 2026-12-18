//! Sample-accurate note and MIDI events.

use ichos_params::ParamHash;

/// An event at a sample offset within the current block.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Event {
    /// Sample offset from the start of the block.
    pub time: u32,
    pub kind: EventKind,
}

impl Event {
    pub fn new(time: u32, kind: EventKind) -> Self {
        Self { time, kind }
    }
}

/// What happened. Values are normalized: velocity, pressure and CC values are
/// `0.0..=1.0`, pitch bend is `-1.0..=1.0`. `note_id` is `-1` when the source
/// doesn't provide one (plain MIDI).
#[derive(Debug, Clone, Copy, PartialEq)]
#[non_exhaustive]
pub enum EventKind {
    NoteOn {
        channel: u8,
        key: u8,
        velocity: f32,
        note_id: i32,
    },
    NoteOff {
        channel: u8,
        key: u8,
        velocity: f32,
        note_id: i32,
    },
    PolyPressure {
        channel: u8,
        key: u8,
        pressure: f32,
    },
    ControlChange {
        channel: u8,
        cc: u8,
        value: f32,
    },
    ChannelPressure {
        channel: u8,
        pressure: f32,
    },
    PitchBend {
        channel: u8,
        value: f32,
    },
    ProgramChange {
        channel: u8,
        program: u8,
    },
    /// An instrument's voice for this note has finished (its release is
    /// over, or it was stolen). Output only: sent so hosts that track notes,
    /// such as CLAP hosts with note IDs and polyphonic modulation, know it
    /// ended. Has no MIDI form. See [`crate::voices`].
    NoteEnd {
        channel: u8,
        key: u8,
        note_id: i32,
    },
    /// Host modulation of a parameter (CLAP): an offset to add to its
    /// normalized value without changing the parameter. With `note_id`,
    /// `channel` and `key` all `-1` it applies to every voice (monophonic
    /// modulation); otherwise to the matching notes only (polyphonic).
    /// Only parameters marked [`is_poly_modulatable`](ichos_params::Param::is_poly_modulatable)
    /// get it. [`crate::voices::Voices`] keeps track of it per note.
    ParamMod {
        /// The parameter's hash.
        param: ParamHash,
        note_id: i32,
        channel: i16,
        key: i16,
        /// Offset in normalized units.
        amount: f32,
    },
    /// A per-note expression change (CLAP note expressions, VST3 note
    /// expressions). `note_id`, `channel` and `key` select the notes it applies
    /// to; `-1` in any of them matches everything. `value` is in the
    /// expression's [`NoteExpression::range`].
    NoteExpression {
        note_id: i32,
        channel: i16,
        key: i16,
        expression: NoteExpression,
        value: f32,
    },
    /// A MIDI 2.0 per-note controller: one of 256 controllers for one note,
    /// at 32-bit resolution. `registered` ones have meanings set by the MIDI
    /// standard (modulation, breath, timbre…), assignable ones are the
    /// plugin's to define. `value` is `0..=1`. No MIDI 1.0 form; it arrives
    /// through MIDI 2.0 (see [`crate::ump`]).
    PerNoteController {
        channel: u8,
        key: u8,
        controller: u8,
        registered: bool,
        value: f32,
    },
    /// A registered (RPN) or assignable (NRPN) parameter number set to a
    /// value, in one message: MIDI 2.0's form of the four MIDI 1.0 controller
    /// messages. `number` is 14 bits, `bank << 7 | index` (pitch bend range is
    /// registered number 0). `value` is `0..=1`, at 32-bit resolution.
    ParameterNumber {
        channel: u8,
        registered: bool,
        number: u16,
        value: f32,
    },
}

/// The kinds of per-note expression.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum NoteExpression {
    /// Pitch offset in semitones, `-120..=120`.
    Tuning,
    /// Gain, `0..=4` (1 is unity).
    Volume,
    /// Pan, `0..=1` (0.5 is centre).
    Pan,
    /// `0..=1`.
    Vibrato,
    /// `0..=1`.
    Expression,
    /// Timbre or "slide", `0..=1`.
    Brightness,
    /// Per-note aftertouch, `0..=1`.
    Pressure,
}

impl NoteExpression {
    pub const ALL: [Self; 7] = [
        Self::Tuning,
        Self::Volume,
        Self::Pan,
        Self::Vibrato,
        Self::Expression,
        Self::Brightness,
        Self::Pressure,
    ];

    /// The range of [`EventKind::NoteExpression`] values.
    pub fn range(self) -> std::ops::RangeInclusive<f32> {
        match self {
            Self::Tuning => -120.0..=120.0,
            Self::Volume => 0.0..=4.0,
            _ => 0.0..=1.0,
        }
    }

    /// The value a note starts with.
    pub fn default_value(self) -> f32 {
        match self {
            Self::Tuning => 0.0,
            Self::Volume => 1.0,
            Self::Pan | Self::Brightness => 0.5,
            _ => 0.0,
        }
    }

    /// Whether this expression applies to a note.
    pub(crate) fn matches(note_id: i32, channel: i16, key: i16, note: (i32, u8, u8)) -> bool {
        (note_id < 0 || note_id == note.0)
            && (channel < 0 || channel == note.1 as i16)
            && (key < 0 || key == note.2 as i16)
    }
}

impl EventKind {
    /// Parses a MIDI 1.0 channel-voice message. Returns `None` for system
    /// messages, running status and malformed input.
    pub fn from_midi(bytes: &[u8]) -> Option<Self> {
        let (&status, data) = bytes.split_first()?;
        if !(0x80..0xF0).contains(&status) {
            return None;
        }
        let channel = status & 0x0F;
        let d0 = || data.first().copied().filter(|b| *b < 0x80);
        let d1 = || data.get(1).copied().filter(|b| *b < 0x80);
        let unit = |b: u8| b as f32 / 127.0;
        Some(match status & 0xF0 {
            0x80 => Self::NoteOff {
                channel,
                key: d0()?,
                velocity: unit(d1()?),
                note_id: -1,
            },
            0x90 => {
                let (key, velocity) = (d0()?, d1()?);
                if velocity == 0 {
                    Self::NoteOff {
                        channel,
                        key,
                        velocity: 0.5,
                        note_id: -1,
                    }
                } else {
                    Self::NoteOn {
                        channel,
                        key,
                        velocity: unit(velocity),
                        note_id: -1,
                    }
                }
            }
            0xA0 => Self::PolyPressure {
                channel,
                key: d0()?,
                pressure: unit(d1()?),
            },
            0xB0 => Self::ControlChange {
                channel,
                cc: d0()?,
                value: unit(d1()?),
            },
            0xC0 => Self::ProgramChange {
                channel,
                program: d0()?,
            },
            0xD0 => Self::ChannelPressure {
                channel,
                pressure: unit(d0()?),
            },
            0xE0 => {
                let raw = (d1()? as i32) << 7 | d0()? as i32;
                Self::PitchBend {
                    channel,
                    value: ((raw - 8192) as f32 / 8192.0).clamp(-1.0, 1.0),
                }
            }
            _ => return None,
        })
    }
}

impl EventKind {
    /// Encodes as a MIDI 1.0 message: the bytes and how many of them are used.
    /// Note IDs are lost. Note expressions have no MIDI 1.0 form and give a
    /// length of `0`.
    pub fn to_midi(&self) -> ([u8; 3], usize) {
        let byte = |v: f32| (v.clamp(0.0, 1.0) * 127.0).round() as u8;
        let ch = |c: u8| c & 0x0F;
        match *self {
            Self::NoteOn {
                channel,
                key,
                velocity,
                ..
            } => ([0x90 | ch(channel), key & 0x7F, byte(velocity).max(1)], 3),
            Self::NoteOff {
                channel,
                key,
                velocity,
                ..
            } => ([0x80 | ch(channel), key & 0x7F, byte(velocity)], 3),
            Self::PolyPressure {
                channel,
                key,
                pressure,
            } => ([0xA0 | ch(channel), key & 0x7F, byte(pressure)], 3),
            Self::ControlChange { channel, cc, value } => {
                ([0xB0 | ch(channel), cc & 0x7F, byte(value)], 3)
            }
            Self::ProgramChange { channel, program } => {
                ([0xC0 | ch(channel), program & 0x7F, 0], 2)
            }
            Self::ChannelPressure { channel, pressure } => {
                ([0xD0 | ch(channel), byte(pressure), 0], 2)
            }
            Self::PitchBend { channel, value } => {
                let raw = ((value.clamp(-1.0, 1.0) * 8192.0) as i32 + 8192).clamp(0, 16383) as u16;
                (
                    [0xE0 | ch(channel), (raw & 0x7F) as u8, (raw >> 7) as u8],
                    3,
                )
            }
            Self::NoteExpression { .. }
            | Self::NoteEnd { .. }
            | Self::ParamMod { .. }
            | Self::PerNoteController { .. }
            | Self::ParameterNumber { .. } => ([0; 3], 0),
        }
    }
}

/// A fixed-capacity list of events a plugin sends to the host during
/// [`crate::Plugin::process`]. Pushing never allocates: once full, events are
/// dropped and counted.
#[derive(Debug, Clone)]
pub struct EventOutput {
    events: Vec<Event>,
    dropped: u32,
}

impl EventOutput {
    /// Allocates room for `capacity` events. Call off the audio thread.
    pub fn with_capacity(capacity: usize) -> Self {
        Self {
            events: Vec::with_capacity(capacity),
            dropped: 0,
        }
    }

    /// Adds an event. Returns `false` (and counts a drop) when full.
    #[inline]
    pub fn push(&mut self, event: Event) -> bool {
        if self.events.len() < self.events.capacity() {
            self.events.push(event);
            true
        } else {
            self.dropped = self.dropped.saturating_add(1);
            false
        }
    }

    pub fn events(&self) -> &[Event] {
        &self.events
    }

    /// Events dropped since the last [`EventOutput::clear`].
    pub fn dropped(&self) -> u32 {
        self.dropped
    }

    /// Empties the list, keeping its capacity. Wrappers call this each block.
    pub fn clear(&mut self) {
        self.events.clear();
        self.dropped = 0;
    }
}

/// Sends events from a non-audio thread (GUI, MIDI input) to the audio thread.
///
/// Wraps a lock-free single-producer, single-consumer ring buffer.
#[derive(Debug)]
pub struct EventSender(rtrb::Producer<EventKind>);

/// The audio-thread end of [`event_queue`].
#[derive(Debug)]
pub struct EventReceiver(rtrb::Consumer<EventKind>);

/// Creates a lock-free event queue holding up to `capacity` events.
pub fn event_queue(capacity: usize) -> (EventSender, EventReceiver) {
    let (tx, rx) = rtrb::RingBuffer::new(capacity);
    (EventSender(tx), EventReceiver(rx))
}

impl EventSender {
    /// Queues an event. Returns `false` (and drops the event) if the queue is full.
    pub fn send(&mut self, event: EventKind) -> bool {
        self.0.push(event).is_ok()
    }
}

impl EventReceiver {
    /// Takes the next queued event, if any. Real-time safe.
    #[inline]
    pub fn try_recv(&mut self) -> Option<EventKind> {
        self.0.pop().ok()
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn note_expressions_match_wildcards_and_have_no_midi_form() {
        let e = NoteExpression::Tuning;
        assert!(NoteExpression::matches(-1, -1, 60, (3, 0, 60)));
        assert!(!NoteExpression::matches(4, -1, -1, (3, 0, 60)));
        assert!(NoteExpression::matches(3, 0, -1, (3, 0, 61)));
        assert!(e.range().contains(&e.default_value()));
        let kind = EventKind::NoteExpression {
            note_id: 1,
            channel: 0,
            key: 60,
            expression: e,
            value: 2.0,
        };
        assert_eq!(kind.to_midi().1, 0);
    }

    use super::*;

    #[test]
    fn parses_midi() {
        assert_eq!(
            EventKind::from_midi(&[0x91, 60, 127]),
            Some(EventKind::NoteOn {
                channel: 1,
                key: 60,
                velocity: 1.0,
                note_id: -1
            })
        );
        assert!(matches!(
            EventKind::from_midi(&[0x90, 60, 0]),
            Some(EventKind::NoteOff { key: 60, .. })
        ));
        assert_eq!(
            EventKind::from_midi(&[0xE0, 0x00, 0x40]),
            Some(EventKind::PitchBend {
                channel: 0,
                value: 0.0
            })
        );
        assert_eq!(
            EventKind::from_midi(&[0xE0, 0x7F, 0x7F]),
            Some(EventKind::PitchBend {
                channel: 0,
                value: 8191.0 / 8192.0
            })
        );
        assert_eq!(EventKind::from_midi(&[0xF8]), None);
        assert_eq!(EventKind::from_midi(&[0x90, 60]), None);
        assert_eq!(EventKind::from_midi(&[0x90, 200, 1]), None);
        assert_eq!(EventKind::from_midi(&[]), None);
    }

    #[test]
    fn midi_round_trips() {
        for bytes in [
            [0x93u8, 64, 100],
            [0x82, 10, 3],
            [0xB0, 7, 127],
            [0xE5, 0x12, 0x34],
            [0xA1, 60, 5],
        ] {
            let kind = EventKind::from_midi(&bytes).unwrap();
            assert_eq!(kind.to_midi(), (bytes, 3), "{kind:?}");
        }
        let kind = EventKind::from_midi(&[0xC4, 9]).unwrap();
        assert_eq!(kind.to_midi(), ([0xC4, 9, 0], 2));
    }

    #[test]
    fn output_never_grows() {
        let mut out = EventOutput::with_capacity(2);
        let e = Event::new(
            0,
            EventKind::ProgramChange {
                channel: 0,
                program: 1,
            },
        );
        assert!(out.push(e) && out.push(e));
        assert!(!out.push(e));
        assert_eq!((out.events().len(), out.dropped()), (2, 1));
        out.clear();
        assert_eq!((out.events().len(), out.dropped()), (0, 0));
    }

    #[test]
    fn queue_drops_when_full() {
        let (mut tx, mut rx) = event_queue(1);
        let e = EventKind::ProgramChange {
            channel: 0,
            program: 1,
        };
        assert!(tx.send(e));
        assert!(!tx.send(e));
        assert_eq!(rx.try_recv(), Some(e));
        assert_eq!(rx.try_recv(), None);
    }
}
