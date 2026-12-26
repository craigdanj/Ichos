use crate::params::{from_clap_value, to_clap_value};
use clap_sys::events::*;
use ichos_core::wrapper::Shell;
use ichos_core::{Event, EventKind, NoteExpression, ParamEdit, Plugin, QueuedHost};
use std::sync::Arc;

/// Converts host events into shell events and parameter changes.
///
/// # Safety
/// `list` must be null or a valid CLAP input event list.
pub(crate) unsafe fn read_input_events<P: Plugin>(
    list: *const clap_input_events,
    shell: &mut Shell<P>,
) {
    if list.is_null() {
        return;
    }
    let list = unsafe { &*list };
    let (Some(size), Some(get)) = (list.size, list.get) else {
        return;
    };
    for i in 0..unsafe { size(list) } {
        let header = unsafe { get(list, i) };
        if header.is_null() {
            continue;
        }
        let h = unsafe { &*header };
        if h.space_id != CLAP_CORE_EVENT_SPACE_ID {
            continue;
        }
        match h.type_ {
            CLAP_EVENT_NOTE_ON | CLAP_EVENT_NOTE_OFF | CLAP_EVENT_NOTE_CHOKE => {
                let note = unsafe { &*(header as *const clap_event_note) };
                let (channel, key) = (
                    note.channel.clamp(0, 15) as u8,
                    note.key.clamp(0, 127) as u8,
                );
                let velocity = note.velocity.clamp(0.0, 1.0) as f32;
                let kind = if h.type_ == CLAP_EVENT_NOTE_ON {
                    EventKind::NoteOn {
                        channel,
                        key,
                        velocity,
                        note_id: note.note_id,
                    }
                } else {
                    EventKind::NoteOff {
                        channel,
                        key,
                        velocity,
                        note_id: note.note_id,
                    }
                };
                // Wildcard keys (-1) mean "all notes": skip rather than guess.
                if note.key >= 0 {
                    shell.push_event(Event::new(h.time, kind));
                }
            }
            CLAP_EVENT_NOTE_EXPRESSION => {
                let e = unsafe { &*(header as *const clap_event_note_expression) };
                if let Some(expression) = from_clap_expression(e.expression_id) {
                    let r = expression.range();
                    let value = (e.value as f32).clamp(*r.start(), *r.end());
                    if value.is_finite() {
                        shell.push_event(Event::new(
                            h.time,
                            EventKind::NoteExpression {
                                note_id: e.note_id.max(-1),
                                channel: e.channel.clamp(-1, 15),
                                key: e.key.clamp(-1, 127),
                                expression,
                                value,
                            },
                        ));
                    }
                }
            }
            CLAP_EVENT_MIDI => {
                let midi = unsafe { &*(header as *const clap_event_midi) };
                if let Some(kind) = EventKind::from_midi(&midi.data) {
                    shell.push_event(Event::new(h.time, kind));
                }
            }
            CLAP_EVENT_MIDI2 => {
                let midi = unsafe { &*(header as *const clap_event_midi2) };
                ichos_core::ump::UmpDecoder::default().decode(&midi.data, |kind| {
                    shell.push_event(Event::new(h.time, kind));
                });
            }
            CLAP_EVENT_PARAM_MOD => {
                let pm = unsafe { &*(header as *const clap_event_param_mod) };
                if let Some(param) = shell
                    .table()
                    .by_hash(pm.param_id)
                    .filter(|p| p.is_poly_modulatable())
                {
                    // CLAP amounts are in the parameter's CLAP units: 0..1, or steps
                    let amount = match param.step_count() {
                        Some(steps) if steps > 0 => pm.amount / steps as f64,
                        // on the scale hosts have, from where the knob is
                        _ => {
                            let now = param.normalized();
                            let moved = param.host_of(now) as f64 + pm.amount;
                            match param.units_since() {
                                1 => pm.amount,
                                _ => (param.normalized_of_host(moved as f32) - now) as f64,
                            }
                        }
                    } as f32;
                    if amount.is_finite() {
                        shell.push_event(Event::new(
                            h.time,
                            EventKind::ParamMod {
                                param: pm.param_id,
                                note_id: pm.note_id.max(-1),
                                channel: pm.channel.clamp(-1, 15),
                                key: pm.key.clamp(-1, 127),
                                amount,
                            },
                        ));
                    }
                }
            }
            CLAP_EVENT_PARAM_VALUE => {
                let pv = unsafe { &*(header as *const clap_event_param_value) };
                // Per-note/per-channel targets aren't supported; apply globally.
                if let Some(param) = shell.table().by_hash(pv.param_id) {
                    let normalized = from_clap_value(param, pv.value);
                    shell.push_param(h.time, pv.param_id, normalized);
                }
            }
            _ => {}
        }
    }
}

pub(crate) fn from_clap_expression(id: clap_note_expression) -> Option<NoteExpression> {
    Some(match id {
        CLAP_NOTE_EXPRESSION_VOLUME => NoteExpression::Volume,
        CLAP_NOTE_EXPRESSION_PAN => NoteExpression::Pan,
        CLAP_NOTE_EXPRESSION_TUNING => NoteExpression::Tuning,
        CLAP_NOTE_EXPRESSION_VIBRATO => NoteExpression::Vibrato,
        CLAP_NOTE_EXPRESSION_EXPRESSION => NoteExpression::Expression,
        CLAP_NOTE_EXPRESSION_BRIGHTNESS => NoteExpression::Brightness,
        CLAP_NOTE_EXPRESSION_PRESSURE => NoteExpression::Pressure,
        _ => return None,
    })
}

pub(crate) fn to_clap_expression(e: NoteExpression) -> clap_note_expression {
    match e {
        NoteExpression::Volume => CLAP_NOTE_EXPRESSION_VOLUME,
        NoteExpression::Pan => CLAP_NOTE_EXPRESSION_PAN,
        NoteExpression::Tuning => CLAP_NOTE_EXPRESSION_TUNING,
        NoteExpression::Vibrato => CLAP_NOTE_EXPRESSION_VIBRATO,
        NoteExpression::Expression => CLAP_NOTE_EXPRESSION_EXPRESSION,
        NoteExpression::Brightness => CLAP_NOTE_EXPRESSION_BRIGHTNESS,
        NoteExpression::Pressure => CLAP_NOTE_EXPRESSION_PRESSURE,
    }
}

fn header<T>(type_: u16, time: u32) -> clap_event_header {
    clap_event_header {
        size: std::mem::size_of::<T>() as u32,
        time,
        space_id: CLAP_CORE_EVENT_SPACE_ID,
        type_,
        flags: 0,
    }
}

unsafe fn push<T>(list: &clap_output_events, event: &T) -> bool {
    match list.try_push {
        Some(f) => unsafe { f(list, (event as *const T).cast()) },
        None => false,
    }
}

/// Sends GUI parameter edits and the plugin's output events to the host.
///
/// # Safety
/// `list` must be null or a valid CLAP output event list.
pub(crate) unsafe fn write_output_events<P: Plugin>(
    list: *const clap_output_events,
    shell: &Shell<P>,
    gui: Option<&Arc<QueuedHost>>,
) {
    if list.is_null() {
        return;
    }
    let list = unsafe { &*list };
    if let Some(gui) = gui {
        unsafe { write_param_edits(list, shell.table(), gui) };
    }
    // Parameters moved by mapped MIDI controllers, in time order with the rest.
    let midi = shell.midi_param_changes();
    let mut next_midi = 0;
    let send_midi = |&(time, hash, normalized): &(u32, u32, f32)| {
        if let Some(param) = shell.table().by_hash(hash) {
            let event = clap_event_param_value {
                header: header::<clap_event_param_value>(CLAP_EVENT_PARAM_VALUE, time),
                param_id: hash,
                cookie: std::ptr::null_mut(),
                note_id: -1,
                port_index: -1,
                channel: -1,
                key: -1,
                value: to_clap_value(param, normalized),
            };
            unsafe { push(list, &event) };
        }
    };
    for e in shell.output_events() {
        while let Some(change) = midi.get(next_midi).filter(|c| c.0 <= e.time) {
            send_midi(change);
            next_midi += 1;
        }
        let sent = match e.kind {
            EventKind::NoteOn {
                channel,
                key,
                velocity,
                note_id,
            }
            | EventKind::NoteOff {
                channel,
                key,
                velocity,
                note_id,
            } => {
                let type_ = if matches!(e.kind, EventKind::NoteOn { .. }) {
                    CLAP_EVENT_NOTE_ON
                } else {
                    CLAP_EVENT_NOTE_OFF
                };
                let note = clap_event_note {
                    header: header::<clap_event_note>(type_, e.time),
                    note_id,
                    port_index: 0,
                    channel: channel as i16,
                    key: key as i16,
                    velocity: velocity as f64,
                };
                unsafe { push(list, &note) }
            }
            EventKind::NoteExpression {
                note_id,
                channel,
                key,
                expression,
                value,
            } => {
                let event = clap_event_note_expression {
                    header: header::<clap_event_note_expression>(
                        CLAP_EVENT_NOTE_EXPRESSION,
                        e.time,
                    ),
                    expression_id: to_clap_expression(expression),
                    note_id,
                    port_index: 0,
                    channel,
                    key,
                    value: value as f64,
                };
                unsafe { push(list, &event) }
            }
            EventKind::NoteEnd {
                channel,
                key,
                note_id,
            } => {
                let note = clap_event_note {
                    header: header::<clap_event_note>(CLAP_EVENT_NOTE_END, e.time),
                    note_id,
                    port_index: 0,
                    channel: channel as i16,
                    key: key as i16,
                    velocity: 0.0,
                };
                unsafe { push(list, &note) }
            }
            other => match (other.to_midi(), ichos_core::ump::encode(&other, 0)) {
                ((data, len), _) if len > 0 => {
                    let midi = clap_event_midi {
                        header: header::<clap_event_midi>(CLAP_EVENT_MIDI, e.time),
                        port_index: 0,
                        data,
                    };
                    unsafe { push(list, &midi) }
                }
                // MIDI 2.0 only: per-note controllers, RPN/NRPN in one message
                (_, Some([w0, w1])) => {
                    let midi = clap_event_midi2 {
                        header: header::<clap_event_midi2>(CLAP_EVENT_MIDI2, e.time),
                        port_index: 0,
                        data: [w0, w1, 0, 0],
                    };
                    unsafe { push(list, &midi) }
                }
                _ => true, // no CLAP form (host modulation is input only)
            },
        };
        if !sent {
            break; // host queue full
        }
    }
    midi[next_midi.min(midi.len())..].iter().for_each(send_midi);
}

/// Drains the GUI's queued edits into host events (at time 0).
pub(crate) unsafe fn write_param_edits(
    list: &clap_output_events,
    table: &ichos_core::wrapper::ParamTable,
    gui: &QueuedHost,
) {
    gui.drain(|edit| {
        let gesture = |type_, id| clap_event_param_gesture {
            header: header::<clap_event_param_gesture>(type_, 0),
            param_id: id,
        };
        match edit {
            ParamEdit::Begin(id) => unsafe {
                push(list, &gesture(CLAP_EVENT_PARAM_GESTURE_BEGIN, id));
            },
            ParamEdit::End(id) => unsafe {
                push(list, &gesture(CLAP_EVENT_PARAM_GESTURE_END, id));
            },
            ParamEdit::Set(id, normalized) => {
                if let Some(param) = table.by_hash(id) {
                    let event = clap_event_param_value {
                        header: header::<clap_event_param_value>(CLAP_EVENT_PARAM_VALUE, 0),
                        param_id: id,
                        cookie: std::ptr::null_mut(),
                        note_id: -1,
                        port_index: -1,
                        channel: -1,
                        key: -1,
                        value: to_clap_value(param, normalized),
                    };
                    unsafe { push(list, &event) };
                }
            }
        }
    });
}
