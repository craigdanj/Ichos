//! End-to-end checks for the example synth, including the real-time rule that
//! `process` never allocates.

#![allow(unsafe_code)] // the counting allocator below

use ichos::params::{load_state, save_state, validate};
use ichos::prelude::*;
use ichos::{EventOutput, OwnedBuffer, Transport, render};
use poly_synth::PolySynth;
use std::alloc::{GlobalAlloc, Layout, System};
use std::cell::Cell;

/// Counts allocations made on the current thread while `TRACKING` is on.
struct CountingAllocator;

thread_local! {
    static TRACKING: Cell<bool> = const { Cell::new(false) };
    // per thread, so tests running in parallel don't reset each other's count
    static ALLOCATIONS: Cell<usize> = const { Cell::new(0) };
}

unsafe impl GlobalAlloc for CountingAllocator {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        if TRACKING.with(Cell::get) {
            ALLOCATIONS.with(|a| a.set(a.get() + 1));
        }
        unsafe { System.alloc(layout) }
    }
    unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
        unsafe { System.dealloc(ptr, layout) }
    }
}

#[global_allocator]
static GLOBAL: CountingAllocator = CountingAllocator;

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
            let p = params.find(id).unwrap_or_else(|| panic!("{}: unknown parameter {id}", preset.name));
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
fn allocation_counter_detects_allocations() {
    let before = ALLOCATIONS.with(Cell::get);
    TRACKING.with(|t| t.set(true));
    let v = std::hint::black_box(vec![1u8; 64]);
    TRACKING.with(|t| t.set(false));
    drop(v);
    assert!(ALLOCATIONS.with(Cell::get) > before);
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

    ALLOCATIONS.with(|a| a.set(0));
    for block in 0..50 {
        let block_events = if block == 0 { &events[..] } else { &[][..] };
        let mut context = ProcessContext {
            events: block_events,
            output_events: &mut output_events,
            sidechain: &[],
            transport,
            sample_rate: 48_000.0,
        };
        buffer.with_buffer(512, |b| {
            TRACKING.with(|t| t.set(true));
            synth.process(b, &mut context);
            TRACKING.with(|t| t.set(false));
        });
    }
    assert_eq!(
        ALLOCATIONS.with(Cell::get),
        0,
        "process() allocated on the audio thread"
    );
}

#[test]
fn polyphonic_modulation_moves_only_its_note() {
    let cutoff = PolySynth::default().params().cutoff.hash();
    let note = |key, note_id| Event::new(0, EventKind::NoteOn { channel: 0, key, velocity: 1.0, note_id });
    let cut = |note_id| Event::new(0, EventKind::ParamMod { param: cutoff, note_id, channel: -1, key: -1, amount: -0.6 });
    let play = |events: &[Event]| {
        let mut synth = PolySynth::default();
        synth.params().wave.set_normalized(2.0 / 3.0); // saw: plenty of harmonics
        rms(&render(&mut synth, 48_000.0, 256, 24_000, events)[0][4_800..])
    };
    let plain = play(&[note(57, 7)]);
    let other_note = play(&[note(57, 7), cut(8)]);
    let this_note = play(&[note(57, 7), cut(7)]);
    assert_eq!(plain, other_note, "modulating another note changes nothing");
    assert!(this_note < plain * 0.7, "a darker note: {this_note} vs {plain}");
}
