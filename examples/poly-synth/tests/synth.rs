//! End-to-end checks for the example synth, including the real-time rule that
//! `process` never allocates.

use ichos::params::{load_state, save_state, validate};
use ichos::prelude::*;
use ichos::{EventOutput, OwnedBuffer, Transport, render};
use poly_synth::PolySynth;

fn note_on(time: u32, key: u8) -> Event {
    Event::new(
        time,
        EventKind::NoteOn {
            channel: 0,
            key,
            velocity: 1.0,
            note_id: -1,
        },
    )
}

fn note_off(time: u32, key: u8) -> Event {
    Event::new(
        time,
        EventKind::NoteOff {
            channel: 0,
            key,
            velocity: 0.5,
            note_id: -1,
        },
    )
}

fn rms(samples: &[f32]) -> f32 {
    (samples.iter().map(|s| s * s).sum::<f32>() / samples.len().max(1) as f32).sqrt()
}

#[test]
fn parameters_are_valid() {
    let synth = PolySynth::default();
    validate(&*synth.params()).unwrap();
}

#[test]
fn factory_presets_set_only_real_parameters() {
    let synth = PolySynth::default();
    let params = synth.params();
    let presets = poly_synth::factory_presets();
    assert!(!presets.is_empty());
    for preset in &presets {
        for (id, plain) in ichos::params::parse_state(&preset.params).unwrap() {
            let p = params
                .find(id)
                .unwrap_or_else(|| panic!("{}: unknown parameter {id}", preset.name));
            assert!(
                (p.plain_of(p.normalized_of(plain)) - plain).abs() <= plain.abs() * 1e-3 + 1e-3,
                "{}: {id} = {plain} is out of range",
                preset.name
            );
        }
        preset.apply(&*params, &ichos::DirectHost, None).unwrap();
    }
}

#[test]
fn plays_a_note_then_falls_silent() {
    let mut synth = PolySynth::default();
    let sr = 48_000.0;
    let out = render(
        &mut synth,
        sr,
        256,
        96_000,
        &[note_on(100, 57), note_off(24_000, 57)],
    );
    let left = &out[0];

    assert_eq!(out.len(), 2);
    assert_eq!(
        out[0], out[1],
        "mono synth should be identical on both channels"
    );
    assert!(left.iter().all(|s| s.is_finite()));
    assert!(
        left[..100].iter().all(|s| *s == 0.0),
        "nothing before the note starts"
    );
    assert!(
        rms(&left[4_800..24_000]) > 0.01,
        "the note should be audible"
    );
    assert!(
        rms(&left[90_000..]) < 1e-5,
        "the release should have finished"
    );
}

/// The sound itself: see `ichos::io::SoundTest` for what to do when it changes.
#[test]
fn sounds_the_same() {
    let mut synth = PolySynth::default();
    let events = [
        note_on(0, 45),
        note_on(4_000, 64),
        note_off(12_000, 45),
        note_off(14_000, 64),
    ];
    let out = render(&mut synth, 48_000.0, 256, 24_000, &events);
    ichos::io::SoundTest::new("tests/sounds/two-notes.flac")
        .check(&out, 48_000.0)
        .unwrap();
}

#[test]
fn many_notes_steal_voices_without_blowing_up() {
    let mut synth = PolySynth::default();
    let events: Vec<Event> = (0..40).map(|i| note_on(i * 50, 40 + i as u8)).collect();
    let out = render(&mut synth, 44_100.0, 64, 20_000, &events);
    let peak = out[0].iter().fold(0.0f32, |m, s| m.max(s.abs()));
    assert!(peak.is_finite() && peak > 0.0 && peak < 4.0, "peak {peak}");
}

#[test]
fn state_round_trips() {
    let a = PolySynth::default();
    a.params().cutoff.set_plain(440.0);
    a.params().wave.set(poly_synth::Wave::Square);
    let text = save_state(&*a.params());

    let b = PolySynth::default();
    load_state(&*b.params(), &text).unwrap();
    assert_eq!(b.params().cutoff.value(), 440.0);
    assert_eq!(b.params().wave.value(), poly_synth::Wave::Square);
}

#[test]
fn the_guard_detects_allocations() {
    let before = ichos::audio_thread::violations();
    let audio_thread = ichos::audio_thread::enter();
    let v = std::hint::black_box(vec![1u8; 64]);
    drop(audio_thread);
    drop(v);
    if cfg!(debug_assertions) {
        assert_eq!(ichos::audio_thread::violations(), before + 1);
    }
}

#[test]
fn process_never_allocates() {
    let mut synth = PolySynth::default();
    let config = ProcessConfig {
        sample_rate: 48_000.0,
        max_block_frames: 512,
        input_channels: 0,
        output_channels: 2,
        realtime: true,
    };
    assert!(synth.prepare(&config));
    synth.reset();
    let mut buffer = OwnedBuffer::new(2, 512);
    let events: Vec<Event> = (0..24)
        .map(|i| note_on(i * 20, 36 + i as u8))
        .chain([note_off(500, 40)])
        .collect();
    let transport = Transport::default();
    let mut output_events = EventOutput::with_capacity(64);

    let before = ichos::audio_thread::violations();
    for block in 0..50 {
        let block_events = if block == 0 { &events[..] } else { &[][..] };
        let mut context = ProcessContext::new(block_events, &mut output_events, 48_000.0)
            .with_transport(transport);
        buffer.with_buffer(512, |b| {
            let audio_thread = ichos::audio_thread::enter();
            synth.process(b, &mut context);
            drop(audio_thread);
        });
    }
    assert_eq!(
        ichos::audio_thread::violations(),
        before,
        "process() allocated on the audio thread"
    );
}

#[test]
fn polyphonic_modulation_moves_only_its_note() {
    let cutoff = PolySynth::default().params().cutoff.hash();
    let note = |key, note_id| {
        Event::new(
            0,
            EventKind::NoteOn {
                channel: 0,
                key,
                velocity: 1.0,
                note_id,
            },
        )
    };
    let cut = |note_id| {
        Event::new(
            0,
            EventKind::ParamMod {
                param: cutoff,
                note_id,
                channel: -1,
                key: -1,
                amount: -0.6,
            },
        )
    };
    let play = |events: &[Event]| {
        let mut synth = PolySynth::default();
        synth.params().wave.set_normalized(2.0 / 3.0); // saw: plenty of harmonics
        rms(&render(&mut synth, 48_000.0, 256, 24_000, events)[0][4_800..])
    };
    let plain = play(&[note(57, 7)]);
    let other_note = play(&[note(57, 7), cut(8)]);
    let this_note = play(&[note(57, 7), cut(7)]);
    assert_eq!(plain, other_note, "modulating another note changes nothing");
    assert!(
        this_note < plain * 0.7,
        "a darker note: {this_note} vs {plain}"
    );
}

/// Brightness (RMS of the first difference) of each 100 ms window (11
/// cycles of the note, so each window holds the same part of the wave) of
/// a held A2 through a low filter, with `routes` in the matrix.
fn brightness(routes: &str, settings: &str) -> Vec<f32> {
    let mut synth = PolySynth::default();
    let params = synth.params();
    load_state(
        &*params,
        &format!("ichos-state 1\ncutoff = 300\nresonance = 0.7\nsustain = 1\n{settings}"),
    )
    .unwrap();
    let cutoff = format!("{:08x}", params.cutoff.hash());
    let state = synth.state().unwrap();
    assert!(state.load(format!("ichos-mod 1\n{}", routes.replace("CUTOFF", &cutoff)).as_bytes()));
    let on = [Event::new(
        0,
        EventKind::NoteOn {
            channel: 0,
            key: 45,
            velocity: 1.0,
            note_id: -1,
        },
    )];
    let out = render(&mut synth, 48_000.0, 256, 3 * 48_000 + 1, &on).remove(0);
    out.windows(2)
        .map(|w| w[1] - w[0])
        .collect::<Vec<_>>()
        .chunks_exact(4800)
        .map(|c| (c.iter().map(|d| d * d).sum::<f32>() / c.len() as f32).sqrt())
        .collect()
}

#[test]
fn lfo_and_mod_envelope_drive_the_filter_through_the_matrix() {
    // a 1 Hz square LFO (source 32) opening the filter by 60 %: half a
    // second bright, half a second dark
    let lfo = brightness("0 32 0 CUTOFF 0.6\n", "lfo_rate = 1\nlfo_shape = 4\n");
    let (bright, dark) = (
        lfo[1..5].iter().cloned().fold(f32::MAX, f32::min),
        lfo[5..10].iter().cloned().fold(0.0, f32::max),
    );
    assert!(bright > 3.0 * dark, "{bright} vs {dark}");
    // and the same again each second, on time (skipping the windows the
    // edges fall in, which can move by one 32-sample control chunk)
    for w in (1..20).filter(|w| w % 5 != 0) {
        let (a, b) = (lfo[w], lfo[w + 10]);
        assert!((a - b).abs() <= 1e-3 * a.max(b), "window {w}: {a} vs {b}");
    }
    // without the route it stays put
    let plain = brightness("", "lfo_rate = 1\nlfo_shape = 4\n");
    assert!(
        plain[1..]
            .iter()
            .all(|v| (v - plain[29]).abs() < 0.01 * plain[29]),
        "{plain:?}"
    );
    // the mod envelope (source 33): bright at the attack, decaying in 0.3 s
    // to dark and staying there
    let env = brightness(
        "0 33 0 CUTOFF 0.6\n",
        "mod_attack = 0.001\nmod_decay = 0.3\nmod_sustain = 0\n",
    );
    assert!(env[0] > 3.0 * env[10], "{} vs {}", env[0], env[10]);
    assert!(
        env[5..]
            .iter()
            .all(|v| (v - plain[29]).abs() < 0.01 * plain[29]),
        "{env:?}"
    );
}

#[test]
fn sixteen_voices_cpu_load() {
    // 16 notes held for 10 s, in 256-frame blocks: the render's load, and
    // the synth's own profile of where it goes
    let mut synth = PolySynth::default();
    let notes: Vec<Event> = (0..16).map(|i| note_on(0, 40 + 2 * i as u8)).collect();
    let rendered = ichos::render_offline(
        &mut synth,
        &ichos::OfflineRender {
            block_frames: 256,
            frames: 480_000,
            events: &notes,
            ..Default::default()
        },
    );
    let load = rendered.load;
    assert_eq!(load.blocks, 1875);
    assert!(load.average > 0.0 && load.max >= load.average);
    let parts = synth.profile().stats();
    assert_eq!(
        parts.iter().map(|p| p.calls).collect::<Vec<_>>(),
        [1875, 1875]
    );
    assert!(
        parts[0].share > parts[1].share,
        "the voices are most of the work"
    );
    println!("16 voices, 256-frame blocks: {load}");
    for p in parts {
        println!(
            "  {}: {:.1} µs per block, {:.0} %",
            p.name,
            p.mean.as_secs_f64() * 1e6,
            p.share * 100.0
        );
    }
}
