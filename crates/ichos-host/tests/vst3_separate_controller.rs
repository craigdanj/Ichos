//! Hosting VST3 plugins whose controller is a separate object from their
//! processor, as most commercial VST3s are (and every JUCE-made one).
//!
//! Uses Steinberg's own example plugins, which aren't in this repository.
//! Build them from the VST3 SDK with
//!
//! ```text
//! cmake <vst3sdk> -DSMTG_ENABLE_VST3_PLUGIN_EXAMPLES=ON -DSMTG_ENABLE_VSTGUI_SUPPORT=OFF \
//!       -DSMTG_CREATE_PLUGIN_LINK=OFF -DCMAKE_BUILD_TYPE=Release && make
//! ```
//!
//! and point `ICHOS_VST3_EXAMPLES` at the folder holding the `.vst3`
//! bundles (`VST3/Release` in the build). Without it these tests pass
//! without checking anything, and say so.

use ichos_core::{Event, EventKind, Transport};
use ichos_host::{HostedPlugin, ProcessBuffers, describe, load};
use std::path::PathBuf;

fn examples() -> Option<PathBuf> {
    let dir = std::env::var_os("ICHOS_VST3_EXAMPLES").map(PathBuf::from);
    if dir.is_none() {
        eprintln!("skipped: set ICHOS_VST3_EXAMPLES to the VST3 SDK's built examples");
    }
    dir
}

fn open(bundle: &str, name: &str) -> Box<dyn HostedPlugin> {
    let dir = examples().unwrap();
    let found = describe(dir.join(bundle)).expect("describe");
    let desc = found
        .iter()
        .find(|d| d.name == name)
        .unwrap_or_else(|| panic!("no {name} in {bundle}"));
    load(desc).expect("load")
}

/// Runs one 256-frame block of constant input and returns the output.
fn run(plugin: &mut dyn HostedPlugin, input: f32, events: &[Event]) -> Vec<Vec<f32>> {
    let (ins, side, outs) = plugin.channels();
    let input = vec![vec![input; 256]; ins];
    let sidechain = vec![vec![0.0; 256]; side];
    let mut out = vec![vec![0.0; 256]; outs];
    let ins: Vec<&[f32]> = input.iter().map(Vec::as_slice).collect();
    let side: Vec<&[f32]> = sidechain.iter().map(Vec::as_slice).collect();
    let mut o: Vec<&mut [f32]> = out.iter_mut().map(Vec::as_mut_slice).collect();
    plugin
        .process(
            ProcessBuffers {
                frames: 256,
                inputs: &ins,
                sidechain: &side,
                outputs: &mut o,
            },
            events,
            Transport::default(),
        )
        .expect("process");
    out
}

fn param(plugin: &dyn HostedPlugin, name: &str) -> u32 {
    plugin
        .params()
        .iter()
        .find(|p| p.name == name)
        .unwrap_or_else(|| panic!("no parameter {name}"))
        .id
}

#[test]
fn parameter_changes_and_state_reach_the_processor() {
    if examples().is_none() {
        return;
    }
    // AGain's processor multiplies by its gain; its controller is separate
    let mut gain = open("again-sample-accurate.vst3", "AGain Sample Accurate");
    gain.activate(48_000.0, 256).unwrap();
    let id = param(&*gain, "Gain");

    gain.set_param(id, 0.5);
    let out = run(&mut *gain, 0.25, &[]);
    assert!(
        (out[0][255] - 0.125).abs() < 1e-6,
        "processor got the change: {}",
        out[0][255]
    );

    let state = gain.save_state().unwrap();
    gain.set_param(id, 0.9);
    assert!((run(&mut *gain, 0.25, &[])[0][255] - 0.225).abs() < 1e-6);

    // restoring sets both halves: the processor's audio and the controller's value
    gain.load_state(&state).unwrap();
    assert!(
        (gain.param(id).unwrap() - 0.5).abs() < 1e-9,
        "controller restored"
    );
    assert!(
        (run(&mut *gain, 0.25, &[])[0][255] - 0.125).abs() < 1e-6,
        "processor restored"
    );
}

#[test]
fn separate_controller_instruments_play() {
    if examples().is_none() {
        return;
    }
    for name in ["mda JX10", "mda DX10", "mda Piano", "mda EPiano"] {
        let mut synth = open("mda-vst3.vst3", name);
        synth.activate(48_000.0, 256).unwrap();
        let note = EventKind::NoteOn {
            channel: 0,
            key: 60,
            velocity: 0.9,
            note_id: -1,
        };
        // 0.4 s: some patches fade in slowly
        let (mut energy, mut samples) = (0.0, 0);
        for block in 0..80 {
            let events = if block == 0 {
                vec![Event::new(0, note)]
            } else {
                Vec::new()
            };
            let out = run(&mut *synth, 0.0, &events);
            energy += out.iter().flatten().map(|s| s * s).sum::<f32>();
            samples += out.iter().map(Vec::len).sum::<usize>();
        }
        let rms = (energy / samples as f32).sqrt();
        assert!(rms > 0.01, "{name} made no sound (RMS {rms})");
        synth.deactivate();
    }
}

#[test]
fn every_mda_plugin_loads_runs_and_round_trips_its_state() {
    if examples().is_none() {
        return;
    }
    let dir = examples().unwrap();
    let found = describe(dir.join("mda-vst3.vst3")).unwrap();
    assert!(found.len() > 30);
    for desc in &found {
        let mut plugin = load(desc).unwrap_or_else(|e| panic!("{}: {e}", desc.name));
        plugin.activate(48_000.0, 256).unwrap();
        let out = run(&mut *plugin, 0.25, &[]);
        assert!(out.iter().flatten().all(|s| s.is_finite()), "{}", desc.name);
        if let Some(p) = plugin
            .params()
            .into_iter()
            .find(|p| p.automatable && !p.bypass && p.steps == 0)
        {
            plugin.set_param(p.id, 0.25);
            run(&mut *plugin, 0.25, &[]);
            let state = plugin.save_state().unwrap();
            plugin.set_param(p.id, 0.75);
            plugin.load_state(&state).unwrap();
            assert!(
                (plugin.param(p.id).unwrap() - 0.25).abs() < 1e-6,
                "{} {}",
                desc.name,
                p.name
            );
        }
        plugin.deactivate();
    }
}
