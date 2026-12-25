//! CLAP event lists owned by the host.

use crate::ParamChange;
use clap_sys::events::*;
use ichos_core::{Event, EventKind, NoteExpression};

/// Storage big enough for any event we send.
#[repr(C)]
#[derive(Clone, Copy)]
union Slot {
    header: clap_event_header,
    note: clap_event_note,
    midi: clap_event_midi,
    midi2: clap_event_midi2,
    param: clap_event_param_value,
    expression: clap_event_note_expression,
}

/// CLAP's expression IDs, indexed by the ID.
const EXPRESSIONS: [NoteExpression; 7] = [
    NoteExpression::Volume,
    NoteExpression::Pan,
    NoteExpression::Tuning,
    NoteExpression::Vibrato,
    NoteExpression::Expression,
    NoteExpression::Brightness,
    NoteExpression::Pressure,
];

fn header<T>(type_: u16, time: u32) -> clap_event_header {
    clap_event_header {
        size: std::mem::size_of::<T>() as u32,
        time,
        space_id: CLAP_CORE_EVENT_SPACE_ID,
        type_,
        flags: 0,
    }
}

/// Events from the host to the plugin.
pub(crate) struct InputEvents {
    slots: Vec<Slot>,
    list: clap_input_events,
}

impl Default for InputEvents {
    fn default() -> Self {
        Self {
            slots: Vec::with_capacity(1024),
            list: clap_input_events {
                ctx: std::ptr::null_mut(),
                size: Some(size),
                get: Some(get),
            },
        }
    }
}

unsafe extern "C" fn size(list: *const clap_input_events) -> u32 {
    let slots = unsafe { &*((*list).ctx as *const Vec<Slot>) };
    slots.len() as u32
}

unsafe extern "C" fn get(list: *const clap_input_events, index: u32) -> *const clap_event_header {
    let slots = unsafe { &*((*list).ctx as *const Vec<Slot>) };
    slots
        .get(index as usize)
        .map_or(std::ptr::null(), |s| unsafe { &s.header as *const _ })
}

impl InputEvents {
    pub fn clear(&mut self) {
        self.slots.clear();
    }

    pub fn push_param(&mut self, time: u32, id: u32, value: f64) {
        self.slots.push(Slot {
            param: clap_event_param_value {
                header: header::<clap_event_param_value>(CLAP_EVENT_PARAM_VALUE, time),
                param_id: id,
                cookie: std::ptr::null_mut(),
                note_id: -1,
                port_index: -1,
                channel: -1,
                key: -1,
                value,
            },
        });
    }

    pub fn push_event(&mut self, e: &Event) {
        let note = |type_, channel: u8, key: u8, velocity: f32, note_id: i32| Slot {
            note: clap_event_note {
                header: header::<clap_event_note>(type_, e.time),
                note_id,
                port_index: 0,
                channel: channel as i16,
                key: key as i16,
                velocity: velocity as f64,
            },
        };
        let slot = match e.kind {
            EventKind::NoteOn {
                channel,
                key,
                velocity,
                note_id,
            } => note(CLAP_EVENT_NOTE_ON, channel, key, velocity, note_id),
            EventKind::NoteOff {
                channel,
                key,
                velocity,
                note_id,
            } => note(CLAP_EVENT_NOTE_OFF, channel, key, velocity, note_id),
            EventKind::NoteExpression {
                note_id,
                channel,
                key,
                expression,
                value,
            } => Slot {
                expression: clap_event_note_expression {
                    header: header::<clap_event_note_expression>(
                        CLAP_EVENT_NOTE_EXPRESSION,
                        e.time,
                    ),
                    expression_id: EXPRESSIONS
                        .iter()
                        .position(|x| *x == expression)
                        .unwrap_or(0) as i32,
                    note_id,
                    port_index: 0,
                    channel,
                    key,
                    value: value as f64,
                },
            },
            other => match (other.to_midi(), ichos_core::ump::encode(&other, 0)) {
                ((data, len), _) if len > 0 => Slot {
                    midi: clap_event_midi {
                        header: header::<clap_event_midi>(CLAP_EVENT_MIDI, e.time),
                        port_index: 0,
                        data,
                    },
                },
                // MIDI 2.0 only (per-note controllers, RPN/NRPN)
                (_, Some([w0, w1])) => Slot {
                    midi2: clap_event_midi2 {
                        header: header::<clap_event_midi2>(CLAP_EVENT_MIDI2, e.time),
                        port_index: 0,
                        data: [w0, w1, 0, 0],
                    },
                },
                _ => return, // no CLAP form
            },
        };
        self.slots.push(slot);
    }

    pub fn as_clap(&mut self) -> *const clap_input_events {
        self.list.ctx = (&mut self.slots as *mut Vec<Slot>).cast();
        &self.list
    }
}

#[derive(Default)]
struct Collected {
    events: Vec<Event>,
    /// Changes in the plugin's plain units, converted by the caller.
    raw: Vec<ParamChange>,
}

/// Events from the plugin to the host.
pub(crate) struct OutputEvents {
    collected: Box<Collected>,
    changes: Vec<ParamChange>,
    list: clap_output_events,
}

impl Default for OutputEvents {
    fn default() -> Self {
        let collected = Box::new(Collected {
            events: Vec::with_capacity(1024),
            raw: Vec::with_capacity(256),
        });
        Self {
            collected,
            changes: Vec::with_capacity(256),
            list: clap_output_events {
                ctx: std::ptr::null_mut(),
                try_push: Some(try_push),
            },
        }
    }
}

unsafe extern "C" fn try_push(
    list: *const clap_output_events,
    event: *const clap_event_header,
) -> bool {
    if event.is_null() {
        return false;
    }
    let c = unsafe { &mut *((*list).ctx as *mut Collected) };
    let h = unsafe { &*event };
    if h.space_id != CLAP_CORE_EVENT_SPACE_ID {
        return true;
    }
    match h.type_ {
        CLAP_EVENT_NOTE_ON | CLAP_EVENT_NOTE_OFF => {
            let n = unsafe { &*(event as *const clap_event_note) };
            let (channel, key, velocity) = (
                n.channel.clamp(0, 15) as u8,
                n.key.clamp(0, 127) as u8,
                n.velocity as f32,
            );
            let kind = if h.type_ == CLAP_EVENT_NOTE_ON {
                EventKind::NoteOn {
                    channel,
                    key,
                    velocity,
                    note_id: n.note_id,
                }
            } else {
                EventKind::NoteOff {
                    channel,
                    key,
                    velocity,
                    note_id: n.note_id,
                }
            };
            c.events.push(Event::new(h.time, kind));
        }
        CLAP_EVENT_MIDI => {
            let m = unsafe { &*(event as *const clap_event_midi) };
            if let Some(kind) = EventKind::from_midi(&m.data) {
                c.events.push(Event::new(h.time, kind));
            }
        }
        CLAP_EVENT_MIDI2 => {
            let m = unsafe { &*(event as *const clap_event_midi2) };
            ichos_core::ump::UmpDecoder::default()
                .decode(&m.data, |kind| c.events.push(Event::new(h.time, kind)));
        }
        CLAP_EVENT_NOTE_EXPRESSION => {
            let n = unsafe { &*(event as *const clap_event_note_expression) };
            if let Some(&expression) = usize::try_from(n.expression_id)
                .ok()
                .and_then(|i| EXPRESSIONS.get(i))
            {
                c.events.push(Event::new(
                    h.time,
                    EventKind::NoteExpression {
                        note_id: n.note_id,
                        channel: n.channel,
                        key: n.key,
                        expression,
                        value: n.value as f32,
                    },
                ));
            }
        }
        CLAP_EVENT_PARAM_VALUE => {
            let p = unsafe { &*(event as *const clap_event_param_value) };
            c.raw.push(ParamChange::Set(p.param_id, p.value));
        }
        CLAP_EVENT_PARAM_GESTURE_BEGIN | CLAP_EVENT_PARAM_GESTURE_END => {
            let g = unsafe { &*(event as *const clap_event_param_gesture) };
            c.raw.push(if h.type_ == CLAP_EVENT_PARAM_GESTURE_BEGIN {
                ParamChange::Begin(g.param_id)
            } else {
                ParamChange::End(g.param_id)
            });
        }
        _ => {}
    }
    true
}

impl OutputEvents {
    /// Clears note events; parameter changes accumulate until taken.
    pub fn clear(&mut self) {
        self.collected.events.clear();
    }

    pub fn as_clap(&mut self) -> *const clap_output_events {
        self.list.ctx = (&mut *self.collected as *mut Collected).cast();
        &self.list
    }

    pub fn events(&self) -> &[Event] {
        &self.collected.events
    }

    /// Moves new changes out of the raw list, converting values with `f`.
    pub fn convert(&mut self, mut f: impl FnMut(u32, f64) -> f64) {
        for c in self.collected.raw.drain(..) {
            self.changes.push(match c {
                ParamChange::Set(id, v) => ParamChange::Set(id, f(id, v)),
                other => other,
            });
        }
    }

    /// Copies the changes out rather than giving the list away, so the next
    /// ones don't allocate on the audio thread.
    pub fn take_param_changes(&mut self) -> Vec<ParamChange> {
        let taken = self.changes.clone();
        self.changes.clear();
        taken
    }
}
