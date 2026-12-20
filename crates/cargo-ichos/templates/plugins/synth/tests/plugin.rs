//! Renders __DISPLAY__ offline and checks what comes out. Add your own:
//! anything `process` should (or shouldn't) do can be checked this way.

use ichos::prelude::*;
use ichos::{OfflineRender, render_offline};

use __CRATE__::__TYPE__;

fn note(key: u8, on: bool) -> EventKind {
    if on {
        EventKind::NoteOn {
            channel: 0,
            key,
            velocity: 1.0,
            note_id: -1,
        }
    } else {
        EventKind::NoteOff {
            channel: 0,
            key,
            velocity: 0.0,
            note_id: -1,
        }
    }
}

/// Plays `events` over `frames` and returns the left channel.
fn play(events: &[Event], frames: usize) -> Vec<f32> {
    let before = ichos::audio_thread::violations();
    let out = render_offline(
        &mut __TYPE__::default(),
        &OfflineRender {
            frames,
            block_frames: 256,
            events,
            ..OfflineRender::default()
        },
    );
    // debug builds count allocations made in `process`: there must be none
    assert_eq!(
        ichos::audio_thread::violations(),
        before,
        "process allocated"
    );
    out.audio[0].clone()
}

fn rms(samples: &[f32]) -> f32 {
    (samples.iter().map(|s| s * s).sum::<f32>() / samples.len() as f32).sqrt()
}

#[test]
fn parameters_are_valid() {
    ichos::params::validate(&*__TYPE__::default().params()).unwrap();
}

#[test]
fn silent_until_a_note_plays() {
    assert!(play(&[], 4_800).iter().all(|s| *s == 0.0));
}

#[test]
fn a_note_sounds_then_releases_to_silence() {
    let audio = play(
        &[
            Event::new(0, note(60, true)),
            Event::new(24_000, note(60, false)),
        ],
        96_000,
    );
    assert!(audio.iter().all(|s| s.is_finite() && s.abs() <= 1.0));
    assert!(rms(&audio[4_800..24_000]) > 0.01, "held note is audible");
    assert!(rms(&audio[90_000..]) < 1e-4, "silent after the release");
}

#[test]
fn chords_play_every_note() {
    let one = play(&[Event::new(0, note(60, true))], 9_600);
    let chord: Vec<_> = [60, 64, 67].map(|k| Event::new(0, note(k, true))).into();
    let three = play(&chord, 9_600);
    assert!(rms(&three[4_800..]) > rms(&one[4_800..]) * 1.3);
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
