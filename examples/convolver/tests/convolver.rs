// a counting allocator needs `unsafe impl GlobalAlloc`
#![allow(unsafe_code)]

use convolver::Convolver;
use ichos::io::{AudioData, FileFormat, SampleFormat, write_file};
use ichos::params::validate;
use ichos::prelude::*;
use ichos::{EventOutput, LoadStatus, OwnedBuffer, Transport};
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

/// A convolver at `sample_rate` with the mix all the way wet.
fn prepared(sample_rate: f64) -> Convolver {
    let mut c = Convolver::default();
    c.params().mix.set_plain(1.0);
    assert!(c.prepare(&ProcessConfig {
        sample_rate,
        max_block_frames: BLOCK,
        input_channels: 2,
        output_channels: 2,
        realtime: true,
    }));
    c.reset();
    c
}

/// Processes `input` (the same on both channels) block by block; returns the left output.
fn run(c: &mut Convolver, input: &[f32]) -> Vec<f32> {
    let mut buffer = OwnedBuffer::new(2, BLOCK);
    let mut events = EventOutput::with_capacity(4);
    let mut out = Vec::with_capacity(input.len());
    for chunk in input.chunks(BLOCK) {
        for ch in 0..2 {
            buffer.channel_mut(ch)[..chunk.len()].copy_from_slice(chunk);
        }
        let mut context = ProcessContext {
            events: &[],
            output_events: &mut events,
            sidechain: &[],
            transport: Transport::default(),
            sample_rate: 48_000.0,
        };
        buffer.with_buffer(chunk.len(), |b| {
            TRACKING.with(|t| t.set(true));
            let status = c.process(b, &mut context);
            TRACKING.with(|t| t.set(false));
            assert_eq!(status, ProcessStatus::Normal);
        });
        out.extend_from_slice(&buffer.channel(0)[..chunk.len()]);
    }
    out
}

/// A stereo IR file: one click `delay` samples in, at 48 kHz.
fn click_ir(name: &str, delay: usize) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("ichos-convolver-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join(name);
    let mut ir = vec![0.0f32; delay + 50];
    ir[delay] = 0.5;
    let audio = AudioData { sample_rate: 48_000, channels: vec![ir.clone(), ir] };
    write_file(&path, &audio, FileFormat::Wav(SampleFormat::Float32)).unwrap();
    path
}

fn wait_for(c: &mut Convolver, done: impl Fn(&LoadStatus) -> bool) {
    let start = Instant::now();
    while !done(&c.shared().status()) {
        assert!(start.elapsed() < Duration::from_secs(10), "status stuck at {:?}", c.shared().status());
        std::thread::sleep(Duration::from_millis(2));
    }
}

fn peak_at(out: &[f32]) -> usize {
    out.iter().enumerate().fold((0, 0.0f32), |(bi, bv), (i, v)| if v.abs() > bv { (i, v.abs()) } else { (bi, bv) }).0
}

#[test]
fn parameters_are_valid() {
    validate(&*Convolver::default().params()).unwrap();
}

#[test]
fn plays_the_built_in_room_before_any_file_loads() {
    let mut c = prepared(48_000.0);
    let mut input = vec![0.0; 48_000];
    input[0] = 1.0;
    let out = run(&mut c, &input);
    let energy: f32 = out.iter().map(|v| v * v).sum();
    assert!(energy > 0.1, "a reverb tail: {energy}");
    assert!(out[..500].iter().all(|v| v.abs() < 1e-6), "the room's predelay");
}

#[test]
fn a_saved_ir_loads_off_the_audio_thread_and_follows_the_sample_rate() {
    let path = click_ir("click.wav", 100);
    let mut c = prepared(48_000.0);
    // restoring a project: the path comes back through PluginState
    assert!(c.saved_path().load(path.to_string_lossy().as_bytes()));
    wait_for(&mut c, |s| matches!(s, LoadStatus::Ready(_)));
    // silence through the 60 ms crossfade, then a click
    run(&mut c, &vec![0.0; 8 * BLOCK + 3000]);
    assert_eq!(c.shared().status(), LoadStatus::Loaded("click.wav".into()));
    let mut input = vec![0.0; 2048];
    input[0] = 1.0;
    let out = run(&mut c, &input);
    assert_eq!(peak_at(&out), 100);
    assert!((out[100] - 1.0).abs() < 1e-3, "energy-normalized click: {}", out[100]);
    assert_eq!(c.saved_path().save(), path.to_string_lossy().as_bytes());

    // a new sample rate reloads (and resamples) the same file
    assert!(c.prepare(&ProcessConfig {
        sample_rate: 24_000.0,
        max_block_frames: BLOCK,
        input_channels: 2,
        output_channels: 2,
        realtime: true,
    }));
    wait_for(&mut c, |s| matches!(s, LoadStatus::Ready(_)));
    run(&mut c, &vec![0.0; 8 * BLOCK + 3000]);
    let out = run(&mut c, &input);
    assert_eq!(peak_at(&out), 50, "100 samples at 48 kHz is 50 at 24 kHz");

    assert_eq!(CALLS.with(Cell::get), 0, "process() allocated or freed memory");
}

#[test]
fn a_bad_file_reports_an_error_and_keeps_playing() {
    let mut c = prepared(48_000.0);
    let missing = std::env::temp_dir().join("ichos-convolver-no-such-file.wav");
    c.shared().request(Some(missing));
    wait_for(&mut c, |s| matches!(s, LoadStatus::Failed { .. }));
    let mut input = vec![0.0; 4096];
    input[0] = 1.0;
    assert!(run(&mut c, &input).iter().any(|v| v.abs() > 1e-4), "still the built-in room");
}
