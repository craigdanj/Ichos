//! Renders __DISPLAY__ offline and checks what comes out. Add your own:
//! anything `process` should (or shouldn't) do can be checked this way.

use ichos::prelude::*;
use ichos::{OfflineRender, render_offline};

use __CRATE__::__TYPE__;

/// A stereo sine at `hz`, one second at 48 kHz.
fn sine(hz: f32) -> Vec<Vec<f32>> {
    let wave: Vec<f32> = (0..48_000)
        .map(|i| 0.5 * (std::f32::consts::TAU * hz * i as f32 / 48_000.0).sin())
        .collect();
    vec![wave.clone(), wave]
}

/// Runs `input` through a plugin with `set` applied to its parameters.
fn run(input: &[Vec<f32>], set: &[(&str, f32)]) -> Vec<Vec<f32>> {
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
    let before = ichos::audio_thread::violations();
    let out = render_offline(
        &mut plugin,
        &OfflineRender {
            frames: input[0].len(),
            input,
            ..OfflineRender::default()
        },
    );
    // debug builds count allocations made in `process`: there must be none
    assert_eq!(
        ichos::audio_thread::violations(),
        before,
        "process allocated"
    );
    out.audio
}

fn rms(samples: &[f32]) -> f32 {
    (samples.iter().map(|s| s * s).sum::<f32>() / samples.len() as f32).sqrt()
}

#[test]
fn parameters_are_valid() {
    ichos::params::validate(&*__TYPE__::default().params()).unwrap();
}

#[test]
fn the_defaults_leave_the_sound_alone() {
    let input = sine(1_000.0);
    let out = run(&input, &[]);
    let ratio = rms(&out[0][4_800..]) / rms(&input[0][4_800..]);
    assert!((ratio - 1.0).abs() < 0.01, "level changed by {ratio}");
}

#[test]
fn tone_cuts_the_highs() {
    let input = sine(8_000.0);
    let out = run(&input, &[("tone", 500.0)]);
    assert!(rms(&out[1][4_800..]) < rms(&input[1][4_800..]) * 0.1);
}

#[test]
fn a_dry_mix_passes_the_input_through() {
    let input = sine(8_000.0);
    let out = run(&input, &[("tone", 500.0), ("gain", 12.0), ("mix", 0.0)]);
    let worst = out[0]
        .iter()
        .zip(&input[0])
        .map(|(a, b)| (a - b).abs())
        .fold(0.0, f32::max);
    assert!(worst < 1e-6);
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
