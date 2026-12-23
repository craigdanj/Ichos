//! Saving a rack and loading it back.

mod common;

use ichos_rack::{Engine, Rack, Setup};

fn new_rack() -> (Engine, Rack) {
    let mut rack = Rack::new();
    rack.helper = Some(env!("CARGO_BIN_EXE_ichos-rack").into());
    (Engine::new(48_000.0), rack)
}

fn out(engine: &Engine, input: f32) -> f32 {
    engine.lock().render_offline(input, 1024, &[])[0][1023]
}

#[test]
fn a_setup_brings_back_the_chain_bypass_and_tempo() {
    let Some(half) = common::half(2) else { return };
    let (engine, mut rack) = new_rack();
    rack.add(&engine, &half, false).unwrap();
    rack.add(&engine, &half, true).unwrap();
    rack.add(&engine, &half, false).unwrap();
    rack.set_bypass(&engine, 2, true);
    engine.lock().transport.tempo = Some(93.0);
    assert_eq!(out(&engine, 0.8), 0.2);

    let (setup, _) = Setup::capture(&rack, &engine);
    let text = setup.to_json();
    let back = Setup::from_json(&text).unwrap();
    assert_eq!(back, setup);
    assert_eq!(back.slots.len(), 3);
    assert!(back.slots[1].sandboxed && back.slots[2].bypassed);

    let (engine2, mut rack2) = new_rack();
    let report = back.apply(&mut rack2, &engine2);
    assert_eq!(report.loaded, 3, "{:?}", report.problems);
    assert_eq!(engine2.lock().transport.tempo, Some(93.0));
    assert!(rack2.slots[1].sandboxed && rack2.slots[2].bypassed);
    assert_eq!(out(&engine2, 0.8), 0.2);

    // loading replaces what's there
    let report = back.apply(&mut rack2, &engine2);
    assert_eq!(report.loaded, 3);
    assert_eq!(rack2.slots.len(), 3);
}

#[test]
fn missing_plugins_are_reported_and_the_rest_still_load() {
    let Some(half) = common::half(2) else { return };
    let (engine, mut rack) = new_rack();
    rack.add(&engine, &half, false).unwrap();
    let (mut setup, _) = Setup::capture(&rack, &engine);
    let mut gone = setup.slots[0].clone();
    gone.path = "/nowhere/gone.clap".into();
    gone.name = "Gone".into();
    setup.slots.insert(0, gone);
    let mut odd = setup.slots[1].clone();
    odd.format = "ladspa".into();
    setup.slots.push(odd);

    let (engine2, mut rack2) = new_rack();
    let report = setup.apply(&mut rack2, &engine2);
    assert_eq!(report.loaded, 1);
    assert_eq!(report.problems.len(), 2, "{:?}", report.problems);
    assert!(report.problems[0].starts_with("Gone: not loaded"));
    assert!(report.problems[1].contains("unknown format"));
    assert_eq!(out(&engine2, 0.8), 0.4);
}

#[test]
fn setups_from_a_newer_version_or_not_setups_are_refused() {
    assert!(
        Setup::from_json("{\"hello\": 1}")
            .unwrap_err()
            .starts_with("not a rack setup")
    );
    let newer = format!(
        "{{\"version\": {}, \"tempo\": 120, \"slots\": []}}",
        ichos_rack::setup::VERSION + 1
    );
    assert!(Setup::from_json(&newer).unwrap_err().contains("newer"));
}

#[cfg(target_os = "macos")]
#[test]
fn plugin_state_comes_back() {
    let Some(lowpass) = ichos_host::audio_units()
        .into_iter()
        .find(|d| d.id == "aufx:lpas:appl")
    else {
        return;
    };
    let (engine, mut rack) = new_rack();
    rack.add(&engine, &lowpass, false).unwrap();
    let k = rack.slots[0]
        .params
        .iter()
        .position(|p| p.name.to_lowercase().contains("cutoff"))
        .unwrap();
    rack.set_param(&engine, 0, k, 0.25);
    let set = rack.slots[0].values[k];
    let (setup, problems) = Setup::capture(&rack, &engine);
    assert!(problems.is_empty(), "{problems:?}");
    assert!(setup.slots[0].state.is_some());

    let (engine2, mut rack2) = new_rack();
    let report = setup.apply(&mut rack2, &engine2);
    assert!(report.problems.is_empty(), "{:?}", report.problems);
    assert!(
        (rack2.slots[0].values[k] - set).abs() < 1e-3,
        "{} vs {set}",
        rack2.slots[0].values[k]
    );
    assert!((rack2.slots[0].values[k] - rack2.slots[0].params[k].default).abs() > 1e-3);
}
