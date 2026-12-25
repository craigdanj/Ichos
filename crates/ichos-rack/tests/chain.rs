//! The rack's chain, rendered without an audio device.

mod common;

use ichos_rack::{Engine, Rack};

fn rack() -> (Engine, Rack) {
    let mut rack = Rack::new();
    rack.helper = Some(env!("CARGO_BIN_EXE_ichos-rack").into());
    (Engine::new(48_000.0), rack)
}

/// The last sample of each channel after `frames` of constant input.
fn out(engine: &Engine, input: f32) -> [f32; 2] {
    let o = engine.lock().render_offline(input, 1024, &[]);
    [o[0][1023], o[1][1023]]
}

#[test]
fn an_empty_rack_passes_its_input() {
    let (engine, rack) = rack();
    rack.rewire(&engine);
    assert_eq!(out(&engine, 0.8), [0.8, 0.8]);
}

#[test]
fn plugins_run_in_order_and_can_be_bypassed_moved_and_removed() {
    let Some(half) = common::half(2) else { return };
    let Some(mono) = common::half(1) else { return };
    let (engine, mut rack) = rack();
    rack.add(&engine, &half, false).unwrap();
    assert_eq!(out(&engine, 0.8), [0.4, 0.4]);
    rack.add(&engine, &half, false).unwrap();
    assert_eq!(out(&engine, 0.8), [0.2, 0.2]);

    rack.set_bypass(&engine, 0, true);
    assert_eq!(out(&engine, 0.8), [0.4, 0.4]);
    rack.set_bypass(&engine, 0, false);

    // a mono plugin first feeds both channels of the next
    let m = rack.add(&engine, &mono, false).unwrap();
    rack.move_slot(&engine, m, 0);
    assert_eq!(rack.slots[0].description.name, "Half mono");
    assert_eq!(out(&engine, 0.8), [0.1, 0.1]);

    rack.remove(&engine, 0);
    rack.remove(&engine, 0);
    assert_eq!(rack.slots.len(), 1);
    assert_eq!(out(&engine, 0.8), [0.4, 0.4]);
}

#[test]
fn a_crashed_plugin_is_wired_around_and_restarted() {
    let Some(half) = common::half(2) else { return };
    let (engine, mut rack) = rack();
    rack.add(&engine, &half, true).unwrap();
    rack.add(&engine, &half, false).unwrap();
    assert!(rack.slots[0].sandboxed);
    assert_eq!(out(&engine, 0.8), [0.2, 0.2]);

    // several times: how long the system takes over a crash varies
    for _ in 0..5 {
        // input of 100 crashes the sandboxed one; the rack carries on
        out(&engine, 100.0);
        rack.idle(&engine);
        let why = rack.slots[0].crashed.clone().expect("noticed the crash");
        assert!(why.contains("exited"), "{why}");
        assert_eq!(out(&engine, 0.8), [0.4, 0.4], "the chain goes around it");

        rack.restart(&engine, 0);
        rack.idle(&engine);
        assert!(rack.slots[0].crashed.is_none());
        assert_eq!(out(&engine, 0.8), [0.2, 0.2]);
    }
}

#[cfg(target_os = "macos")]
#[test]
fn audio_units_play_in_the_rack() {
    let find = |id: &str| {
        ichos_host::audio_units()
            .into_iter()
            .find(|d| d.id == id)
            .unwrap()
    };
    let (engine, mut rack) = rack();
    // an instrument starts the signal; the effect after it gets its output
    rack.add(&engine, &find("aumu:dls :appl"), false).unwrap();
    rack.add(&engine, &find("aufx:lpas:appl"), false).unwrap();
    assert_eq!(rack.slots[0].channels.0, 0);
    let on = ichos_core::EventKind::NoteOn {
        channel: 0,
        key: 64,
        velocity: 0.9,
        note_id: -1,
    };
    let o = engine.lock().render_offline(0.7, 48_000, &[on]);
    let peak = o[0].iter().fold(0.0f32, |m, s| m.max(s.abs()));
    assert!(
        peak > 0.01,
        "the note sounds through the filter (peak {peak})"
    );
    assert!(
        o[0].iter().all(|s| (s - 0.7).abs() > 1e-6 || *s == 0.0),
        "the input doesn't leak past the instrument"
    );

    let cutoff = rack.slots[1]
        .params
        .iter()
        .position(|p| p.name.to_lowercase().contains("cutoff"))
        .unwrap();
    rack.set_param(&engine, 1, cutoff, 0.1);
    rack.read_values(&engine);
    assert!((rack.slots[1].values[cutoff] - 0.1).abs() < 0.01);
    assert!(rack.param_text(&engine, 1, cutoff).is_some());
}
