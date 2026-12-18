//! MIDI 2.0 Universal MIDI Packets (UMP), to and from [`EventKind`]s.
//!
//! MIDI 2.0 sends 16-bit velocities and 32-bit controllers, pitch bend and
//! pressure, plus messages MIDI 1.0 has no single form for: per-note
//! controllers, per-note pitch bend, RPN and NRPN as one message, and
//! note-ons carrying an exact microtonal pitch. [`EventKind`]'s values are
//! `f32`s, so the extra resolution survives; [`EventKind::PerNoteController`]
//! and [`EventKind::ParameterNumber`] carry the new messages.
//!
//! The plugin wrappers use this for hosts that send MIDI 2.0 (CLAP's MIDI 2
//! note dialect), so a plugin gets the same events either way.
//!
//! ```
//! use ichos_core::EventKind;
//! use ichos_core::ump::{UmpDecoder, encode};
//!
//! let on = EventKind::NoteOn { channel: 0, key: 60, velocity: 1.0, note_id: -1 };
//! let packet = encode(&on, 0).unwrap();
//! let mut decoded = Vec::new();
//! UmpDecoder::default().decode(&packet, |kind| decoded.push(kind));
//! assert_eq!(decoded, [on]);
//! ```

use crate::{EventKind, NoteExpression};

const FULL16: f64 = u16::MAX as f64;
const FULL32: f64 = u32::MAX as f64;
const CENTER32: f64 = 2_147_483_648.0;

/// Turns UMP packets into events.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct UmpDecoder {
    /// Semitones a full per-note pitch bend moves its note. MIDI 2.0 lets a
    /// controller set this per note; 48, MPE's default, unless told otherwise.
    pub per_note_bend_range: f32,
}

impl Default for UmpDecoder {
    fn default() -> Self {
        Self {
            per_note_bend_range: 48.0,
        }
    }
}

impl UmpDecoder {
    /// Decodes one packet (its first word decides how many it uses: one for
    /// MIDI 1.0 channel voice messages, two for MIDI 2.0 ones), calling
    /// `emit` for each event it holds: none for messages with no event form
    /// (system messages, SysEx, per-note management, relative controllers),
    /// two for a note-on with an exact pitch (the note, then its tuning).
    /// All 16 groups are treated alike.
    pub fn decode(&self, words: &[u32], mut emit: impl FnMut(EventKind)) {
        let Some(&w0) = words.first() else { return };
        let channel = ((w0 >> 16) & 0x0F) as u8;
        let status = ((w0 >> 20) & 0x0F) as u8;
        let b1 = ((w0 >> 8) & 0xFF) as u8;
        let b2 = (w0 & 0xFF) as u8;
        match w0 >> 28 {
            // MIDI 1.0 channel voice, in a 32-bit packet
            0x2 => {
                if let Some(kind) = EventKind::from_midi(&[((w0 >> 16) & 0xFF) as u8, b1, b2]) {
                    emit(kind);
                }
            }
            // MIDI 2.0 channel voice, 64-bit
            0x4 => {
                let Some(&w1) = words.get(1) else { return };
                let unit32 = w1 as f64 / FULL32;
                let bend32 = ((w1 as f64 - CENTER32) / CENTER32).clamp(-1.0, 1.0) as f32;
                let key = b1 & 0x7F;
                match status {
                    0x8 | 0x9 => {
                        let velocity = ((w1 >> 16) as f64 / FULL16) as f32;
                        if status == 0x8 {
                            emit(EventKind::NoteOff {
                                channel,
                                key,
                                velocity,
                                note_id: -1,
                            });
                            return;
                        }
                        emit(EventKind::NoteOn {
                            channel,
                            key,
                            velocity,
                            note_id: -1,
                        });
                        // attribute 3: the note's exact pitch, 7.9 fixed point
                        if b2 == 3 {
                            let pitch = (w1 & 0xFFFF) as f32 / 512.0;
                            emit(EventKind::NoteExpression {
                                note_id: -1,
                                channel: channel as i16,
                                key: key as i16,
                                expression: NoteExpression::Tuning,
                                value: pitch - key as f32,
                            });
                        }
                    }
                    0xA => emit(EventKind::PolyPressure {
                        channel,
                        key,
                        pressure: unit32 as f32,
                    }),
                    0x0 | 0x1 => emit(EventKind::PerNoteController {
                        channel,
                        key,
                        controller: b2,
                        registered: status == 0x0,
                        value: unit32 as f32,
                    }),
                    0x2 | 0x3 => emit(EventKind::ParameterNumber {
                        channel,
                        registered: status == 0x2,
                        number: u16::from(b1 & 0x7F) << 7 | u16::from(b2 & 0x7F),
                        value: unit32 as f32,
                    }),
                    0x6 => emit(EventKind::NoteExpression {
                        note_id: -1,
                        channel: channel as i16,
                        key: key as i16,
                        expression: NoteExpression::Tuning,
                        value: bend32 * self.per_note_bend_range,
                    }),
                    0xB => emit(EventKind::ControlChange {
                        channel,
                        cc: key,
                        value: unit32 as f32,
                    }),
                    0xC => emit(EventKind::ProgramChange {
                        channel,
                        program: ((w1 >> 24) & 0x7F) as u8,
                    }),
                    0xD => emit(EventKind::ChannelPressure {
                        channel,
                        pressure: unit32 as f32,
                    }),
                    0xE => emit(EventKind::PitchBend {
                        channel,
                        value: bend32,
                    }),
                    _ => {}
                }
            }
            _ => {}
        }
    }
}

/// Encodes an event as a MIDI 2.0 channel voice packet in `group`, or
/// `None` for events with no MIDI form (note ends, host modulation, note
/// expressions).
pub fn encode(kind: &EventKind, group: u8) -> Option<[u32; 2]> {
    let unit16 = |v: f32| (f64::from(v.clamp(0.0, 1.0)) * FULL16).round() as u32;
    let unit32 = |v: f32| (f64::from(v.clamp(0.0, 1.0)) * FULL32).round() as u32;
    let bend32 = |v: f32| {
        ((f64::from(v.clamp(-1.0, 1.0)) + 1.0) * CENTER32)
            .round()
            .min(FULL32) as u32
    };
    let head = |status: u32, channel: u8, b1: u8, b2: u8| {
        0x4 << 28
            | u32::from(group & 0x0F) << 24
            | status << 20
            | u32::from(channel & 0x0F) << 16
            | u32::from(b1) << 8
            | u32::from(b2)
    };
    Some(match *kind {
        EventKind::NoteOn {
            channel,
            key,
            velocity,
            ..
        } => [head(0x9, channel, key & 0x7F, 0), unit16(velocity) << 16],
        EventKind::NoteOff {
            channel,
            key,
            velocity,
            ..
        } => [head(0x8, channel, key & 0x7F, 0), unit16(velocity) << 16],
        EventKind::PolyPressure {
            channel,
            key,
            pressure,
        } => [head(0xA, channel, key & 0x7F, 0), unit32(pressure)],
        EventKind::PerNoteController {
            channel,
            key,
            controller,
            registered,
            value,
        } => [
            head(
                if registered { 0x0 } else { 0x1 },
                channel,
                key & 0x7F,
                controller,
            ),
            unit32(value),
        ],
        EventKind::ParameterNumber {
            channel,
            registered,
            number,
            value,
        } => [
            head(
                if registered { 0x2 } else { 0x3 },
                channel,
                ((number >> 7) & 0x7F) as u8,
                (number & 0x7F) as u8,
            ),
            unit32(value),
        ],
        EventKind::ControlChange { channel, cc, value } => {
            [head(0xB, channel, cc & 0x7F, 0), unit32(value)]
        }
        EventKind::ProgramChange { channel, program } => {
            [head(0xC, channel, 0, 0), u32::from(program & 0x7F) << 24]
        }
        EventKind::ChannelPressure { channel, pressure } => {
            [head(0xD, channel, 0, 0), unit32(pressure)]
        }
        EventKind::PitchBend { channel, value } => [head(0xE, channel, 0, 0), bend32(value)],
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn decode(words: &[u32]) -> Vec<EventKind> {
        let mut out = Vec::new();
        UmpDecoder::default().decode(words, |k| out.push(k));
        out
    }

    #[test]
    fn every_encodable_kind_round_trips() {
        let kinds = [
            EventKind::NoteOn {
                channel: 3,
                key: 64,
                velocity: 0.25,
                note_id: -1,
            },
            EventKind::NoteOff {
                channel: 3,
                key: 64,
                velocity: 1.0,
                note_id: -1,
            },
            EventKind::PolyPressure {
                channel: 1,
                key: 10,
                pressure: 0.125,
            },
            EventKind::PerNoteController {
                channel: 0,
                key: 60,
                controller: 74,
                registered: false,
                value: 0.75,
            },
            EventKind::PerNoteController {
                channel: 0,
                key: 60,
                controller: 3,
                registered: true,
                value: 0.0,
            },
            EventKind::ParameterNumber {
                channel: 2,
                registered: true,
                number: 0,
                value: 0.5,
            },
            EventKind::ParameterNumber {
                channel: 2,
                registered: false,
                number: 0x3FFF,
                value: 1.0,
            },
            EventKind::ControlChange {
                channel: 15,
                cc: 1,
                value: 0.5,
            },
            EventKind::ProgramChange {
                channel: 0,
                program: 127,
            },
            EventKind::ChannelPressure {
                channel: 0,
                pressure: 1.0,
            },
            EventKind::PitchBend {
                channel: 0,
                value: -1.0,
            },
            EventKind::PitchBend {
                channel: 0,
                value: 0.0,
            },
            EventKind::PitchBend {
                channel: 0,
                value: 1.0,
            },
        ];
        // the value each kind carries, to compare to within MIDI 2.0's resolution
        let level = |k: &EventKind| match *k {
            EventKind::NoteOn { velocity, .. } | EventKind::NoteOff { velocity, .. } => velocity,
            EventKind::PolyPressure { pressure, .. }
            | EventKind::ChannelPressure { pressure, .. } => pressure,
            EventKind::PerNoteController { value, .. }
            | EventKind::ParameterNumber { value, .. }
            | EventKind::ControlChange { value, .. }
            | EventKind::PitchBend { value, .. } => value,
            _ => 0.0,
        };
        for kind in kinds {
            let packet = encode(&kind, 5).unwrap();
            assert_eq!(packet[0] >> 28, 4);
            assert_eq!((packet[0] >> 24) & 0xF, 5, "group");
            let decoded = decode(&packet);
            assert_eq!(decoded.len(), 1);
            assert_eq!(
                std::mem::discriminant(&decoded[0]),
                std::mem::discriminant(&kind)
            );
            assert!(
                (level(&decoded[0]) - level(&kind)).abs() < 1e-4,
                "{kind:?} -> {decoded:?}"
            );
            assert_eq!(
                encode(&decoded[0], 5),
                Some(packet),
                "the packet survives exactly"
            );
        }
        assert_eq!(
            encode(
                &EventKind::NoteEnd {
                    channel: 0,
                    key: 1,
                    note_id: 2
                },
                0
            ),
            None
        );
    }

    #[test]
    fn keeps_midi_2_resolution() {
        // a 32-bit controller value one step above the bottom stays non-zero,
        // where MIDI 1.0 would round it to 0
        let w1 = 1u32 << 20;
        let [EventKind::ControlChange { value, .. }] = decode(&[0x40B0_0700, w1])[..] else {
            panic!()
        };
        assert!(value > 0.0 && value < 1.0 / 127.0 / 2.0);
        // 16-bit velocity
        let [EventKind::NoteOn { velocity, .. }] = decode(&[0x4090_3C00, 300 << 16])[..] else {
            panic!()
        };
        assert!((velocity - 300.0 / 65535.0).abs() < 1e-7);
    }

    #[test]
    fn note_on_with_an_exact_pitch_adds_its_tuning() {
        // key 60, attribute 3 (pitch 7.9): 60.5 semitones
        let pitch = (60 << 9) | 256;
        let events = decode(&[0x4090_3C03, 0x8000_0000 | pitch]);
        assert!(matches!(events[0], EventKind::NoteOn { key: 60, .. }));
        assert_eq!(
            events[1],
            EventKind::NoteExpression {
                note_id: -1,
                channel: 0,
                key: 60,
                expression: NoteExpression::Tuning,
                value: 0.5
            }
        );
    }

    #[test]
    fn per_note_pitch_bend_is_a_tuning_expression() {
        let events = decode(&[0x4060_4000, u32::MAX]);
        let [
            EventKind::NoteExpression {
                key: 64,
                expression: NoteExpression::Tuning,
                value,
                ..
            },
        ] = events[..]
        else {
            panic!("{events:?}")
        };
        assert!((value - 48.0).abs() < 1e-3);
    }

    #[test]
    fn midi_1_packets_and_unknown_messages() {
        assert_eq!(
            decode(&[0x2091_3C7F]),
            [EventKind::NoteOn {
                channel: 1,
                key: 60,
                velocity: 1.0,
                note_id: -1
            }]
        );
        assert!(decode(&[0x1000_F800]).is_empty(), "system real-time");
        assert!(decode(&[0x40F0_3C00, 0]).is_empty(), "per-note management");
        assert!(decode(&[0x4090_3C00]).is_empty(), "truncated");
        assert!(decode(&[]).is_empty());
    }
}
