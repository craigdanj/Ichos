// a counting allocator needs `unsafe impl GlobalAlloc`
#![allow(unsafe_code)]

use ichos::io::{AudioData, FileFormat, SampleFormat, write_file};
use ichos::params::validate;
use ichos::prelude::*;
use ichos::{EventOutput, LoadStatus, OwnedBuffer, Transport};
use sampler::Sampler;
use std::alloc::{GlobalAlloc, Layout, System};
use std::cell::Cell;
use std::path::PathBuf;
use std::time::{Duration, Instant};

/// Counts allocations and frees on the current thread while `TRACKING` is on.
struct Counting;

thread_local! {
    static TRACKING: Cell<bool> = const { Cell::new(false) };
    static CALLS: Cell<usize> = const { Cell::new(0) };
}

fn count() {
    if TRACKING.with(Cell::get) {
        CALLS.with(|c| c.set(c.get() + 1));
    }
}

unsafe impl GlobalAlloc for Counting {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        count();
        unsafe { System.alloc(layout) }
    }
    unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
        count();
        unsafe { System.dealloc(ptr, layout) }
    }
}

#[global_allocator]
static GLOBAL: Counting = Counting;

const BLOCK: usize = 256;
const SR: f64 = 48_000.0;

fn prepared(sample_rate: f64) -> Sampler {
    let mut s = Sampler::default();
    assert!(s.prepare(&ProcessConfig {
        sample_rate,
        max_block_frames: BLOCK,
        input_channels: 0,
        output_channels: 2,
        realtime: true,
    }));
    s.reset();
    s
}

fn note(time: u32, key: u8, on: bool) -> Event {
    let (channel, velocity, note_id) = (0, 1.0, -1);
    Event::new(
        time,
        if on {
            EventKind::NoteOn { channel, key, velocity, note_id }
        } else {
            EventKind::NoteOff { channel, key, velocity, note_id }
        },
    )
}

/// Runs `frames` frames, with `events` (times from the start) in the first
/// block; returns the left output and whether the note ends were reported.
fn run(s: &mut Sampler, frames: usize, events: &[Event]) -> (Vec<f32>, usize) {
    let mut buffer = OwnedBuffer::new(2, BLOCK);
    let mut output = EventOutput::with_capacity(64);
    let mut out = Vec::with_capacity(frames);
    let mut ends = 0;
    let mut done = 0;
    while done < frames {
        let n = BLOCK.min(frames - done);
        let first = if done == 0 { events } else { &[] };
        let mut context = ProcessContext {
            events: first,
            output_events: &mut output,
            sidechain: &[],
            transport: Transport::default(),
            sample_rate: SR,
        };
        buffer.with_buffer(n, |b| {
            TRACKING.with(|t| t.set(true));
            let _ = s.process(b, &mut context);
            TRACKING.with(|t| t.set(false));
        });
        ends += output.events().iter().filter(|e| matches!(e.kind, EventKind::NoteEnd { .. })).count();
        output.clear();
        out.extend_from_slice(&buffer.channel(0)[..n]);
        done += n;
    }
    (out, ends)
}

/// The frequency of a steady tone, from its upward zero crossings.
fn frequency(samples: &[f32], sample_rate: f64) -> f64 {
    let crossings: Vec<f64> = samples
        .windows(2)
        .enumerate()
        .filter(|(_, w)| w[0] <= 0.0 && w[1] > 0.0)
        .map(|(i, w)| i as f64 + f64::from(-w[0] / (w[1] - w[0])))
        .collect();
    let (first, last) = (crossings[0], crossings[crossings.len() - 1]);
    (crossings.len() - 1) as f64 / (last - first) * sample_rate
}

/// A mono 440 Hz sine file, one second long, at `rate`.
fn sine_file(name: &str, rate: u32) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("ichos-sampler-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join(name);
    let sine = (0..rate).map(|i| 0.5 * (std::f32::consts::TAU * 440.0 * i as f32 / rate as f32).sin()).collect();
    let audio = AudioData { sample_rate: rate, channels: vec![sine] };
    write_file(&path, &audio, FileFormat::Wav(SampleFormat::Float32)).unwrap();
    path
}

fn wait_for(s: &Sampler, done: impl Fn(&LoadStatus) -> bool) {
    let start = Instant::now();
    while !done(&s.shared().status()) {
        assert!(start.elapsed() < Duration::from_secs(10), "status stuck at {:?}", s.shared().status());
        std::thread::sleep(Duration::from_millis(2));
    }
}

#[test]
fn parameters_are_valid() {
    validate(&*Sampler::default().params()).unwrap();
}

#[test]
fn the_built_in_bell_plays_and_is_silent_without_notes() {
    let mut s = prepared(SR);
    let (out, _) = run(&mut s, 4096, &[]);
    assert!(out.iter().all(|v| *v == 0.0));
    let (out, _) = run(&mut s, 4096, &[note(0, 60, true)]);
    assert!(out.iter().any(|v| v.abs() > 0.05), "the bell sounds");
    assert!(!s.shared().overview().is_empty(), "the editor has a waveform");
}

#[test]
fn a_loaded_file_plays_at_its_pitch_on_the_root_key_and_follows_the_keys() {
    // recorded at 44.1 kHz, played at 48 kHz: the loader resamples it
    let path = sine_file("sine.wav", 44_100);
    let mut s = prepared(SR);
    assert!(s.saved_path().load(path.to_string_lossy().as_bytes()));
    wait_for(&s, |st| matches!(st, LoadStatus::Ready(_)));
    run(&mut s, BLOCK, &[]); // picks it up
    assert_eq!(s.shared().status(), LoadStatus::Loaded("sine.wav".into()));
    assert_eq!(s.shared().overview().len(), 1, "a mono file's waveform");

    let (out, _) = run(&mut s, 12_000, &[note(0, 60, true)]);
    let hz = frequency(&out[2_000..], SR);
    assert!((hz - 440.0).abs() < 0.5, "root key: {hz} Hz");
    run(&mut s, 24_000, &[note(0, 60, false)]);

    let (out, _) = run(&mut s, 12_000, &[note(0, 72, true)]);
    let hz = frequency(&out[2_000..], SR);
    assert!((hz - 880.0).abs() < 1.0, "an octave up: {hz} Hz");
    run(&mut s, 24_000, &[note(0, 72, false)]);

    // the root key parameter moves the sample's pitch
    s.params().root.set_plain(48.0);
    let (out, _) = run(&mut s, 12_000, &[note(0, 48, true)]);
    let hz = frequency(&out[2_000..], SR);
    assert!((hz - 440.0).abs() < 0.5, "new root: {hz} Hz");

    assert_eq!(s.saved_path().save(), path.to_string_lossy().as_bytes());
    assert_eq!(CALLS.with(Cell::get), 0, "process() allocated or freed memory");
}

#[test]
fn notes_end_with_the_sample_and_are_reported() {
    let mut s = prepared(SR);
    // the 2 s bell, held: it ends when the sample does
    let (_, ends) = run(&mut s, 48_000, &[note(0, 60, true)]);
    assert_eq!(ends, 0);
    let (out, ends) = run(&mut s, 60_000, &[]);
    assert_eq!(ends, 1, "the note's end goes to the host");
    assert!(out[out.len() - 1000..].iter().all(|v| *v == 0.0));
}

#[test]
fn a_new_sample_fades_out_playing_notes_then_replaces_them() {
    let path = sine_file("swap.wav", 48_000);
    let mut s = prepared(SR);
    run(&mut s, 2048, &[note(0, 60, true)]);
    s.shared().request(Some(path));
    wait_for(&s, |st| matches!(st, LoadStatus::Ready(_)));
    let (out, ends) = run(&mut s, BLOCK, &[]);
    assert!(out[BLOCK - 1].abs() < 0.01, "faded out over one block: {}", out[BLOCK - 1]);
    assert_eq!(ends, 1, "the cut note is reported as ended");
    assert_eq!(s.shared().status(), LoadStatus::Loaded("swap.wav".into()));
}

#[test]
fn a_bad_file_reports_an_error_and_keeps_the_bell() {
    let mut s = prepared(SR);
    s.shared().request(Some(std::env::temp_dir().join("ichos-sampler-no-such-file.wav")));
    wait_for(&s, |st| matches!(st, LoadStatus::Failed { .. }));
    let (out, _) = run(&mut s, 4096, &[note(0, 60, true)]);
    assert!(out.iter().any(|v| v.abs() > 0.05));
}
