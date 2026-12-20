//! Renders __DISPLAY__ offline and checks what comes out. Add your own:
//! anything `process` should (or shouldn't) do can be checked this way.

use ichos::prelude::*;
use ichos::{OfflineRender, Rendered, render_offline};

use __CRATE__::__TYPE__;

/// A stereo sine at `hz`, one second at 48 kHz.
fn sine(hz: f32) -> Vec<Vec<f32>> {
    let wave: Vec<f32> = (0..48_000)
        .map(|i| 0.5 * (std::f32::consts::TAU * hz * i as f32 / 48_000.0).sin())
        .collect();
    vec![wave.clone(), wave]
}

/// Runs `input` through a plugin with `set` applied to its parameters.
fn run(input: &[Vec<f32>], set: &[(&str, f32)]) -> Rendered {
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
    out
}

fn rms(samples: &[f32]) -> f32 {
    (samples.iter().map(|s| s * s).sum::<f32>() / samples.len() as f32).sqrt()
}

#[test]
fn parameters_are_valid() {
    ichos::params::validate(&*__TYPE__::default().params()).unwrap();
}

#[test]
fn drive_adds_harmonics_and_stays_bounded() {
    let out = run(
        &sine(200.0),
        &[
            ("drive", 40.0),
            ("character", 2.0),
            ("output", 0.0),
            ("tone", 20_000.0),
        ],
    )
    .audio;
    assert!(out.iter().flatten().all(|s| s.is_finite() && s.abs() < 1.5));
    // a hard-clipped sine is nearly square: its RMS approaches its peak
    let tail = &out[0][9_600..];
    let peak = tail.iter().fold(0.0f32, |m, s| m.max(s.abs()));
    assert!(rms(tail) > peak * 0.85, "rms {} peak {peak}", rms(tail));
}

#[test]
fn a_dry_mix_is_the_input_delayed_by_the_reported_latency() {
    // oversampling's filters delay the sound a little; hosts compensate
    // for the latency the plugin reports
    let input = sine(1_000.0);
    let out = run(&input, &[("mix", 0.0)]);
    assert_eq!(__TYPE__::OVERSAMPLING.factor(), 4);
    assert!(out.latency > 0);
    let latency = out.latency as usize;
    let worst = (4_800..48_000)
        .map(|i| (out.audio[0][i] - input[0][i - latency]).abs())
        .fold(0.0, f32::max);
    assert!(worst < 1e-3, "off by {worst}");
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
