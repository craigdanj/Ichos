//! Sample-accurate note and MIDI events.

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
