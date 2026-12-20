//! Plays notes into __DISPLAY__ offline and checks the notes that come out.

use ichos::prelude::*;
use ichos::{OfflineRender, render_offline};

use __CRATE__::__TYPE__;

fn on(key: u8) -> EventKind {
    EventKind::NoteOn {
        channel: 0,
        key,
        velocity: 0.8,
        note_id: -1,
    }
}
fn off(key: u8) -> EventKind {
    EventKind::NoteOff {
        channel: 0,
        key,
        velocity: 0.0,
        note_id: -1,
    }
}

/// The notes played over `frames` at 120 BPM, as (time, key, on?), with
/// `set` applied to the parameters first.
fn notes(events: &[Event], frames: usize, set: &[(&str, f32)]) -> Vec<(u32, u8, bool)> {
    let mut plugin = __TYPE__::default();
    let params = plugin.params();
    for (id, value) in set {
        let param = params
            .list()
            .into_iter()
            .find(|p| p.id() == *id)
            .expect("a parameter");
        param.set_normalized(param.normalized_of(*value));
    }
    let transport = Transport {
        playing: true,
        tempo: Some(120.0),
        ..Transport::default()
    };
    let before = ichos::audio_thread::violations();
    let out = render_offline(
        &mut plugin,
        &OfflineRender {
            frames,
            block_frames: 256,
            events,
            transport,
            ..OfflineRender::default()
        },
    );
    // debug builds count allocations made in `process`: there must be none
    assert_eq!(
        ichos::audio_thread::violations(),
        before,
        "process allocated"
    );
    assert!(out.audio.is_empty(), "a MIDI effect has no audio");
    out.events
        .iter()
        .filter_map(|e| match e.kind {
            EventKind::NoteOn { key, .. } => Some((e.time, key, true)),
            EventKind::NoteOff { key, .. } => Some((e.time, key, false)),
            _ => None,
        })
        .collect()
}

fn keys_on(notes: &[(u32, u8, bool)]) -> Vec<u8> {
    notes.iter().filter(|n| n.2).map(|n| n.1).collect()
}

/// A sixteenth at 120 BPM and 48 kHz.
const SIXTEENTH: u32 = 6_000;

#[test]
fn parameters_are_valid() {
    ichos::params::validate(&*__TYPE__::default().params()).unwrap();
}

#[test]
fn a_held_chord_plays_upwards_in_sixteenths() {
    // pressed out of order: Up sorts them
    let chord = [
        Event::new(0, on(67)),
        Event::new(0, on(60)),
        Event::new(0, on(64)),
    ];
    let played = notes(&chord, 6 * SIXTEENTH as usize, &[]);
    assert_eq!(keys_on(&played), [60, 64, 67, 60, 64, 67]);
    let starts: Vec<u32> = played.iter().filter(|n| n.2).map(|n| n.0).collect();
    assert_eq!(starts, [0, 6_000, 12_000, 18_000, 24_000, 30_000]);
    // half-step gates: each note ends halfway to the next
    assert_eq!(played[1], (3_000, 60, false));
}

#[test]
fn directions_and_octaves() {
    let chord = [Event::new(0, on(60)), Event::new(0, on(64))];
    let frames = 6 * SIXTEENTH as usize;
    assert_eq!(
        keys_on(&notes(&chord, frames, &[("direction", 1.0)])),
        [64, 60, 64, 60, 64, 60]
    );
    assert_eq!(
        keys_on(&notes(&chord, frames, &[("octaves", 2.0)])),
        [60, 64, 72, 76, 60, 64]
    );
    assert_eq!(
        keys_on(&notes(
            &chord,
            frames,
            &[("direction", 2.0), ("octaves", 2.0)]
        )),
        [60, 64, 72, 76, 72, 64]
    );
}

#[test]
fn every_note_on_gets_its_note_off() {
    let events = [
        Event::new(0, on(60)),
        Event::new(0, on(63)),
        Event::new(20_000, off(60)),
        Event::new(31_000, off(63)),
    ];
    let played = notes(&events, 48_000, &[("gate", 1.0)]);
    let mut sounding = 0i32;
    for (_, _, on) in &played {
        sounding += if *on { 1 } else { -1 };
        assert!((0..=1).contains(&sounding), "one note at a time");
    }
    assert_eq!(sounding, 0, "nothing left hanging");
    assert!(
        played.iter().all(|n| n.0 < 37_000),
        "stops once the keys are up"
    );
}

#[test]
fn other_events_pass_through() {
    let bend = EventKind::PitchBend {
        channel: 0,
        value: 0.25,
    };
    let mut plugin = __TYPE__::default();
    let out = render_offline(
        &mut plugin,
        &OfflineRender {
            frames: 512,
            events: &[Event::new(100, bend)],
            ..OfflineRender::default()
        },
    );
    assert_eq!(out.events, [Event::new(100, bend)]);
}

#[test]
fn factory_presets_load() {
    let presets = __TYPE__::factory_presets();
    assert!(!presets.is_empty());
    let plugin = __TYPE__::default();
    for preset in &presets {
        preset.values(&*plugin.params()).unwrap();
    }
}
