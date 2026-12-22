//! Audio Unit hosting, against the units every Mac has.

#![cfg(target_os = "macos")]

use ichos_core::{Event, EventKind, Transport};
use ichos_host::sandbox::Sandbox;
use ichos_host::{
    HostedPlugin, PluginDescription, PluginFormat, ProcessBuffers, audio_units, load,
};

fn find(id: &str) -> PluginDescription {
    audio_units()
        .into_iter()
        .find(|d| d.id == id)
        .unwrap_or_else(|| panic!("no {id}"))
}

/// Runs `blocks` blocks of `frames`, `x` on every input; returns the left
/// output of each.
fn run(
    p: &mut dyn HostedPlugin,
    x: f32,
    frames: usize,
    blocks: usize,
    first: &[Event],
) -> Vec<Vec<f32>> {
    let (ins, _, outs) = p.channels();
    let input = vec![x; frames];
    let inputs: Vec<&[f32]> = (0..ins).map(|_| &input[..]).collect();
    let mut left = Vec::new();
    for b in 0..blocks {
        let mut out = vec![vec![9.0f32; frames]; outs];
        let mut outputs: Vec<&mut [f32]> = out.iter_mut().map(|o| &mut o[..]).collect();
        p.process(
            ProcessBuffers {
                frames,
                inputs: &inputs,
                sidechain: &[],
                outputs: &mut outputs,
            },
            if b == 0 { first } else { &[] },
            Transport::default(),
        )
        .unwrap();
        left.push(out.swap_remove(0));
    }
    left
}

#[test]
fn the_registry_lists_apples_units() {
    let all = audio_units();
    let delay = all
        .iter()
        .find(|d| d.id == "aufx:dely:appl")
        .expect("AUDelay");
    assert_eq!(delay.format, PluginFormat::Au);
    assert_eq!(
        (delay.name.as_str(), delay.vendor.as_str()),
        ("AUDelay", "Apple")
    );
    assert!(!delay.instrument);
    assert!(all.iter().any(|d| d.id == "aumu:dls :appl" && d.instrument));
}

#[test]
fn an_effect_runs_with_parameters_and_state() {
    let mut p = load(&find("aufx:lpas:appl")).unwrap();
    assert_eq!(p.channels(), (2, 0, 2));
    let params = p.params();
    let cutoff = params
        .iter()
        .find(|p| p.name.to_lowercase().contains("cutoff"))
        .unwrap_or_else(|| panic!("no cutoff in {params:?}"));
    p.activate(48_000.0, 512).unwrap();
    // a low-pass filter passes a constant
    let out = run(&mut *p, 0.5, 512, 8, &[]);
    let last = *out.last().unwrap().last().unwrap();
    assert!((last - 0.5).abs() < 0.01, "DC through a low-pass: {last}");

    p.set_param(cutoff.id, 0.25);
    let v = p.param(cutoff.id).unwrap();
    assert!((v - 0.25).abs() < 0.01, "{v}");
    let text = p.param_text(cutoff.id, v).unwrap();
    assert!(text.chars().any(|c| c.is_ascii_digit()), "{text}");

    let saved = p.save_state().unwrap();
    p.set_param(cutoff.id, 0.9);
    p.load_state(&saved).unwrap();
    assert!((p.param(cutoff.id).unwrap() - 0.25).abs() < 0.01);
    assert!(p.load_state(b"junk").is_err());
}

#[test]
fn a_delay_delays() {
    let mut p = load(&find("aufx:dely:appl")).unwrap();
    let params = p.params();
    let id = |word: &str| {
        params
            .iter()
            .find(|p| p.name.to_lowercase().contains(word))
            .unwrap_or_else(|| panic!("no {word} in {params:?}"))
            .id
    };
    let (mix, time, feedback) = (id("mix"), id("time"), id("feedback"));
    p.set_param(mix, 1.0); // all wet
    p.set_param(feedback, 0.5); // feedback runs -100..100: 0 is the middle
    p.set_param(time, 0.005); // 0..2 s: 10 ms
    p.activate(48_000.0, 256).unwrap();
    let t = p.param_text(time, p.param(time).unwrap()).unwrap();
    let out: Vec<f32> = run(&mut *p, 1.0, 256, 4, &[]).concat();
    // all wet: silence until the delay line's 480 samples come round
    let first = out.iter().position(|s| s.abs() > 0.5).unwrap();
    assert!(
        (470..=490).contains(&first),
        "echo at {first} (delay time {t})"
    );
    assert!(out[..first - 10].iter().all(|s| s.abs() < 1e-3));
}

#[test]
fn an_instrument_plays_midi() {
    let mut p = load(&find("aumu:dls :appl")).unwrap();
    assert_eq!(p.channels().0, 0);
    p.activate(44_100.0, 512).unwrap();
    let on = Event::new(
        0,
        EventKind::NoteOn {
            channel: 0,
            key: 60,
            velocity: 0.9,
            note_id: -1,
        },
    );
    let silent = run(&mut *p, 0.0, 512, 4, &[]);
    assert!(silent.iter().flatten().all(|s| s.abs() < 1e-6));
    let out = run(&mut *p, 0.0, 512, 20, &[on]);
    let peak = out.iter().flatten().fold(0.0f32, |m, s| m.max(s.abs()));
    assert!(peak > 0.01, "a note sounds (peak {peak})");
}

#[test]
fn an_audio_unit_runs_sandboxed() {
    let mut p = Sandbox::new()
        .helper(env!("CARGO_BIN_EXE_ichos-scan-helper"))
        .load(&find("aufx:lpas:appl"))
        .unwrap();
    assert_ne!(p.helper_id(), Some(std::process::id()));
    p.activate(48_000.0, 512).unwrap();
    let out = run(&mut p, 0.5, 512, 8, &[]);
    assert!((out.last().unwrap()[511] - 0.5).abs() < 0.01);
}
