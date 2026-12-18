use chords::{Chord, Chords};
use ichos::params::validate;
use ichos::prelude::*;
use ichos::{OfflineRender, render_offline};

fn on(key: u8) -> EventKind {
    EventKind::NoteOn {
        channel: 0,
        key,
        velocity: 1.0,
        note_id: -1,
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

/// The notes sent, as (time, key, on?).
fn notes(plugin: &mut Chords, events: &[Event]) -> Vec<(u32, u8, bool)> {
    let before = ichos::audio_thread::violations();
    let rendered = render_offline(
        plugin,
        &OfflineRender {
            frames: 1024,
            block_frames: 256,
            events,
            ..OfflineRender::default()
        },
    );
    assert_eq!(
        ichos::audio_thread::violations(),
        before,
        "allocated in process"
    );
    assert!(rendered.audio.is_empty(), "a MIDI effect has no audio");
    rendered
        .events
        .iter()
        .filter_map(|e| match e.kind {
            EventKind::NoteOn { key, .. } => Some((e.time, key, true)),
            EventKind::NoteOff { key, .. } => Some((e.time, key, false)),
            _ => None,
        })
        .collect()
}

#[test]
fn params_are_valid() {
    validate(&*Chords::default().params()).unwrap();
}

#[test]
fn a_note_becomes_a_chord_at_the_same_sample() {
    let mut c = Chords::default();
    let sent = notes(&mut c, &[Event::new(300, on(60)), Event::new(700, off(60))]);
    assert_eq!(
        sent,
        [
            (300, 60, true),
            (300, 64, true),
            (300, 67, true),
            (700, 60, false),
            (700, 64, false),
            (700, 67, false)
        ]
    );
}

/// One block straight through `process`, without the reset `render_offline` does.
fn block(plugin: &mut Chords, events: &[Event]) -> Vec<(u8, bool)> {
    let mut output = EventOutput::with_capacity(64);
    let mut storage = ichos::OwnedBuffer::new(0, 64);
    storage.with_buffer(64, |buffer| {
        let mut context = ProcessContext::new(events, &mut output, 48_000.0);
        plugin.process(buffer, &mut context);
    });
    output
        .events()
        .iter()
        .filter_map(|e| match e.kind {
            EventKind::NoteOn { key, .. } => Some((key, true)),
            EventKind::NoteOff { key, .. } => Some((key, false)),
            _ => None,
        })
        .collect()
}

#[test]
fn note_offs_end_the_chord_that_was_started() {
    let mut c = Chords::default();
    assert!(c.prepare(&ProcessConfig::default()));
    let params = c.params();
    // play a major chord, switch to a transposed minor while it's held, release
    assert_eq!(
        block(&mut c, &[Event::new(0, on(60))]),
        [(60, true), (64, true), (67, true)]
    );
    params
        .chord
        .set_normalized(params.chord.normalized_of(Chord::Minor.index() as f32));
    params.transpose.set_plain(12.0);
    assert_eq!(
        block(&mut c, &[Event::new(0, off(60))]),
        [(60, false), (64, false), (67, false)],
        "the major chord ends"
    );
    assert_eq!(
        block(&mut c, &[Event::new(0, on(60))]),
        [(72, true), (75, true), (79, true)],
        "the new chord"
    );
}

#[test]
fn shared_notes_last_until_the_last_chord_using_them_ends() {
    let mut c = Chords::default();
    let params = c.params();
    params
        .chord
        .set_normalized(params.chord.normalized_of(Chord::Octave.index() as f32));
    // C4 + C5, then C5 + C6: C5 is in both
    let sent = notes(
        &mut c,
        &[
            Event::new(0, on(60)),
            Event::new(10, on(72)),
            Event::new(20, off(60)),
            Event::new(30, off(72)),
        ],
    );
    assert_eq!(
        sent,
        [
            (0, 60, true),
            (0, 72, true),
            (10, 84, true),
            (20, 60, false),
            (30, 72, false),
            (30, 84, false)
        ]
    );
}

#[test]
fn other_events_pass_through() {
    let mut c = Chords::default();
    let bend = EventKind::PitchBend {
        channel: 0,
        value: 0.25,
    };
    let cc = EventKind::PerNoteController {
        channel: 0,
        key: 60,
        controller: 74,
        registered: false,
        value: 0.5,
    };
    let rendered = render_offline(
        &mut c,
        &OfflineRender {
            frames: 64,
            events: &[Event::new(5, bend), Event::new(6, cc)],
            ..OfflineRender::default()
        },
    );
    assert_eq!(rendered.events, [Event::new(5, bend), Event::new(6, cc)]);
}
