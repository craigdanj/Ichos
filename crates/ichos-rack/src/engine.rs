//! The audio side: a graph of plugins behind a lock, played through an
//! output device (and fed from an input device and MIDI inputs).
//!
//! The audio callback only ever *tries* the lock, for up to a quarter of a
//! buffer, and plays silence if the window is holding it longer. The
//! window holds it briefly to change the graph or talk to a plugin, since
//! plugins may only be used from one thread at a time.

use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use cpal::{BufferSize, Device, FromSample, SampleFormat, SizedSample, Stream, StreamConfig};
use ichos_core::{Event, EventKind, EventReceiver, EventSender, Transport, event_queue};
use ichos_host::graph::Graph;
use midir::{MidiInput, MidiInputConnection};
use std::sync::atomic::{AtomicU32, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant};

/// The largest block the graph processes; device buffers are split into
/// blocks of at most this.
pub const MAX_BLOCK: usize = 512;
/// The rack's channels in and out.
pub const CHANNELS: usize = 2;

/// Figures the window shows, written by the audio thread.
#[derive(Debug, Default)]
pub struct Stats {
    /// Time spent rendering over the buffer's duration, as f32 bits.
    cpu: AtomicU32,
    /// Output peaks since the window last looked, as f32 bits.
    peak: [AtomicU32; CHANNELS],
    /// Buffers played silent because the lock was busy.
    pub missed: AtomicU64,
}

impl Stats {
    /// The share of each buffer's time spent rendering (0 to 1 and over).
    pub fn cpu(&self) -> f32 {
        f32::from_bits(self.cpu.load(Ordering::Relaxed))
    }

    /// Output peaks since the last call.
    pub fn take_peaks(&self) -> [f32; CHANNELS] {
        std::array::from_fn(|c| f32::from_bits(self.peak[c].swap(0, Ordering::Relaxed)))
    }

    fn note_peak(&self, c: usize, v: f32) {
        let old = f32::from_bits(self.peak[c].load(Ordering::Relaxed));
        if v > old {
            self.peak[c].store(v.to_bits(), Ordering::Relaxed);
        }
    }
}

/// What the audio thread runs: the graph and its scratch space.
#[derive(Debug)]
pub struct Core {
    pub graph: Graph,
    pub sample_rate: f64,
    /// Tempo and play state for the plugins.
    pub transport: Transport,
    inputs: Vec<Vec<f32>>,
    outputs: Vec<Vec<f32>>,
    events: Vec<Event>,
    midi: Vec<EventReceiver>,
    input: Option<(rtrb::Consumer<f32>, usize)>,
}

impl Core {
    fn new(sample_rate: f64, keys: EventReceiver) -> Self {
        let mut graph = Graph::new(CHANNELS, CHANNELS);
        if let Err(e) = graph.activate(sample_rate, MAX_BLOCK) {
            log::warn!("couldn't activate the graph: {e}");
        }
        Self {
            graph,
            sample_rate,
            transport: Transport {
                tempo: Some(120.0),
                time_signature: Some((4, 4)),
                position_samples: Some(0),
                position_beats: Some(0.0),
                bar_start_beats: Some(0.0),
                ..Transport::default()
            },
            inputs: vec![vec![0.0; MAX_BLOCK]; CHANNELS],
            outputs: vec![vec![0.0; MAX_BLOCK]; CHANNELS],
            events: Vec::with_capacity(1024),
            midi: vec![keys],
            input: None,
        }
    }

    /// Renders one block of up to [`MAX_BLOCK`] frames from the queued
    /// input and MIDI into `self.outputs`.
    fn block(&mut self, frames: usize) {
        self.events.clear();
        for rx in &mut self.midi {
            while self.events.len() < self.events.capacity() {
                match rx.try_recv() {
                    Some(kind) => self.events.push(Event::new(0, kind)),
                    None => break,
                }
            }
        }
        match &mut self.input {
            Some((rx, channels)) => {
                let ch = (*channels).max(1);
                // keep the backlog to a block or two, so input stays live
                let backlog = rx.slots() / ch;
                if backlog > frames * 3 {
                    let skip = (backlog - frames) * ch;
                    if let Ok(chunk) = rx.read_chunk(skip) {
                        chunk.commit_all();
                    }
                }
                for i in 0..frames {
                    for c in 0..ch {
                        let s = rx.pop().unwrap_or(0.0);
                        if let Some(input) = self.inputs.get_mut(c) {
                            input[i] = s;
                        }
                    }
                    if ch == 1 {
                        self.inputs[1][i] = self.inputs[0][i];
                    }
                }
            }
            None => {
                for ch in &mut self.inputs {
                    ch[..frames].fill(0.0);
                }
            }
        }
        let ins: [&[f32]; CHANNELS] = std::array::from_fn(|c| &self.inputs[c][..frames]);
        let (l, r) = self.outputs.split_at_mut(1);
        let mut outs: [&mut [f32]; CHANNELS] = [&mut l[0][..frames], &mut r[0][..frames]];
        // a failing plugin goes silent by itself; the rest still plays
        let _ = self
            .graph
            .process(&ins, &mut outs, &self.events, self.transport);
        self.transport = self.transport.advanced(frames, self.sample_rate);
    }

    /// Fills an interleaved device buffer.
    fn render<T: SizedSample + FromSample<f32>>(
        &mut self,
        out: &mut [T],
        channels: usize,
        stats: &Stats,
    ) {
        let channels = channels.max(1);
        let total = out.len() / channels;
        let mut done = 0;
        while done < total {
            let frames = (total - done).min(MAX_BLOCK);
            self.block(frames);
            for i in 0..frames {
                for c in 0..channels {
                    let s = self.outputs[c.min(CHANNELS - 1)][i];
                    out[(done + i) * channels + c] = T::from_sample(s);
                }
            }
            for (c, output) in self.outputs.iter().enumerate() {
                let peak = output[..frames].iter().fold(0.0f32, |m, s| m.max(s.abs()));
                stats.note_peak(c, peak);
            }
            done += frames;
        }
    }

    /// Renders `frames` without a device: `input` on both channels, and the
    /// given MIDI at the start. For tests and offline use.
    pub fn render_offline(
        &mut self,
        input: f32,
        frames: usize,
        events: &[EventKind],
    ) -> [Vec<f32>; CHANNELS] {
        let mut out: [Vec<f32>; CHANNELS] = Default::default();
        let mut first = true;
        let mut left = frames;
        while left > 0 {
            let n = left.min(MAX_BLOCK);
            for ch in &mut self.inputs {
                ch[..n].fill(input);
            }
            let saved = self.input.take();
            self.events.clear();
            if first {
                self.events.extend(events.iter().map(|&k| Event::new(0, k)));
                first = false;
            }
            let ins: [&[f32]; CHANNELS] = std::array::from_fn(|c| &self.inputs[c][..n]);
            let (l, r) = self.outputs.split_at_mut(1);
            let mut outs: [&mut [f32]; CHANNELS] = [&mut l[0][..n], &mut r[0][..n]];
            let _ = self
                .graph
                .process(&ins, &mut outs, &self.events, self.transport);
            self.transport = self.transport.advanced(n, self.sample_rate);
            self.input = saved;
            for c in 0..CHANNELS {
                out[c].extend_from_slice(&self.outputs[c][..n]);
            }
            left -= n;
        }
        out
    }
}

/// The audio engine: the [`Core`] and the devices playing it.
pub struct Engine {
    core: Arc<Mutex<Core>>,
    pub stats: Arc<Stats>,
    keys: EventSender,
    output: Option<(Stream, String)>,
    input: Option<(Stream, String)>,
    midi: Vec<(MidiInputConnection<()>, String)>,
}

impl std::fmt::Debug for Engine {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Engine")
            .field("output", &self.output.as_ref().map(|o| &o.1))
            .field("input", &self.input.as_ref().map(|i| &i.1))
            .field("midi", &self.midi.iter().map(|m| &m.1).collect::<Vec<_>>())
            .finish_non_exhaustive()
    }
}

/// Every output and input device's name, defaults first.
pub fn device_names() -> (Vec<String>, Vec<String>) {
    let host = cpal::default_host();
    let list = |devices: Option<Vec<Device>>, default: Option<Device>| {
        let default = default.map(|d| d.to_string());
        let mut names: Vec<String> = devices
            .unwrap_or_default()
            .iter()
            .map(|d| d.to_string())
            .collect();
        if let Some(i) = default.and_then(|d| names.iter().position(|n| *n == d)) {
            let d = names.remove(i);
            names.insert(0, d);
        }
        names
    };
    (
        list(
            host.output_devices().ok().map(Iterator::collect),
            host.default_output_device(),
        ),
        list(
            host.input_devices().ok().map(Iterator::collect),
            host.default_input_device(),
        ),
    )
}

impl Engine {
    /// An engine with no devices yet, at `sample_rate`.
    pub fn new(sample_rate: f64) -> Self {
        let (keys, rx) = event_queue(1024);
        Self {
            core: Arc::new(Mutex::new(Core::new(sample_rate, rx))),
            stats: Arc::new(Stats::default()),
            keys,
            output: None,
            input: None,
            midi: Vec::new(),
        }
    }

    /// The core, locked. Hold it briefly: the audio thread plays silence
    /// while it waits.
    pub fn lock(&self) -> MutexGuard<'_, Core> {
        self.core.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Sends a note or controller from the window (the on-screen keys).
    pub fn send(&mut self, event: EventKind) {
        self.keys.send(event);
    }

    pub fn output_name(&self) -> Option<&str> {
        self.output.as_ref().map(|o| o.1.as_str())
    }

    pub fn input_name(&self) -> Option<&str> {
        self.input.as_ref().map(|i| i.1.as_str())
    }

    pub fn midi_names(&self) -> impl Iterator<Item = &str> {
        self.midi.iter().map(|m| m.1.as_str())
    }

    /// Plays through the output device whose name contains `name` (the
    /// default with `None`), with buffers of `buffer` frames if given. The
    /// graph is re-activated if the device's rate differs.
    pub fn open_output(&mut self, name: Option<&str>, buffer: Option<u32>) -> Result<(), String> {
        self.output = None;
        let host = cpal::default_host();
        let device = match name {
            Some(n) => host
                .output_devices()
                .map_err(|e| e.to_string())?
                .find(|d| d.to_string().to_lowercase().contains(&n.to_lowercase()))
                .ok_or_else(|| format!("no output device matching {n:?}"))?,
            None => host
                .default_output_device()
                .ok_or("no audio output device")?,
        };
        let supported = device
            .default_output_config()
            .map_err(|e| format!("{device}: {e}"))?;
        let mut config: StreamConfig = supported.config();
        if let Some(b) = buffer {
            config.buffer_size = BufferSize::Fixed(b);
        }
        let rate = config.sample_rate as f64;
        {
            let mut core = self.lock();
            if core.sample_rate != rate {
                core.sample_rate = rate;
                if let Err(e) = core.graph.activate(rate, MAX_BLOCK) {
                    log::warn!("couldn't re-activate at {rate} Hz: {e}");
                }
            }
        }
        let stream = match supported.sample_format() {
            SampleFormat::F32 => self.output_stream::<f32>(&device, &config),
            SampleFormat::I16 => self.output_stream::<i16>(&device, &config),
            SampleFormat::I32 => self.output_stream::<i32>(&device, &config),
            SampleFormat::U16 => self.output_stream::<u16>(&device, &config),
            other => Err(format!("unsupported output format {other:?}")),
        }?;
        stream
            .play()
            .map_err(|e| format!("couldn't start {device}: {e}"))?;
        self.output = Some((stream, device.to_string()));
        Ok(())
    }

    fn output_stream<T: SizedSample + FromSample<f32>>(
        &self,
        device: &Device,
        config: &StreamConfig,
    ) -> Result<Stream, String> {
        let (core, stats) = (self.core.clone(), self.stats.clone());
        let channels = config.channels as usize;
        let rate = config.sample_rate as f64;
        device
            .build_output_stream::<T, _, _>(
                *config,
                move |out: &mut [T], _| {
                    let start = Instant::now();
                    let duration =
                        Duration::from_secs_f64((out.len() / channels.max(1)) as f64 / rate);
                    // wait for the window for at most a quarter of the buffer
                    let mut guard = None;
                    while guard.is_none() {
                        guard = core.try_lock().ok();
                        if guard.is_none() {
                            if start.elapsed() > duration / 4 {
                                break;
                            }
                            std::hint::spin_loop();
                        }
                    }
                    match guard {
                        Some(mut c) => c.render(out, channels, &stats),
                        None => {
                            out.fill(T::EQUILIBRIUM);
                            stats.missed.fetch_add(1, Ordering::Relaxed);
                        }
                    }
                    let load = start.elapsed().as_secs_f32() / duration.as_secs_f32().max(1e-6);
                    stats.cpu.store(load.to_bits(), Ordering::Relaxed);
                },
                |e| log::warn!("audio output: {e}"),
                None,
            )
            .map_err(|e| format!("couldn't open {device}: {e}"))
    }

    /// Takes audio from the input device whose name contains `name`, or
    /// stops taking any with `None`. It must run at the output's rate.
    pub fn open_input(&mut self, name: Option<&str>) -> Result<(), String> {
        self.input = None;
        self.lock().input = None;
        let Some(name) = name else { return Ok(()) };
        let host = cpal::default_host();
        let device = host
            .input_devices()
            .map_err(|e| e.to_string())?
            .find(|d| d.to_string().to_lowercase().contains(&name.to_lowercase()))
            .ok_or_else(|| format!("no input device matching {name:?}"))?;
        let supported = device
            .default_input_config()
            .map_err(|e| format!("{device}: {e}"))?;
        let mut config = supported.config();
        let rate = self.lock().sample_rate;
        config.sample_rate = rate as u32;
        let channels = config.channels as usize;
        let (tx, rx) = rtrb::RingBuffer::new(rate as usize / 4 * channels.max(1));
        let stream = match supported.sample_format() {
            SampleFormat::F32 => input_stream::<f32>(&device, &config, tx),
            SampleFormat::I16 => input_stream::<i16>(&device, &config, tx),
            SampleFormat::I32 => input_stream::<i32>(&device, &config, tx),
            SampleFormat::U16 => input_stream::<u16>(&device, &config, tx),
            other => Err(format!("unsupported input format {other:?}")),
        }?;
        stream
            .play()
            .map_err(|e| format!("couldn't start {device}: {e}"))?;
        self.lock().input = Some((rx, channels));
        self.input = Some((stream, device.to_string()));
        Ok(())
    }

    /// Connects every MIDI input there is now, replacing earlier ones.
    /// Returns how many.
    pub fn connect_midi(&mut self) -> usize {
        self.midi.clear();
        let mut receivers = Vec::new();
        let ports = MidiInput::new("ichos-rack")
            .map(|probe| {
                probe
                    .ports()
                    .into_iter()
                    .map(|p| (probe.port_name(&p).unwrap_or_default(), p))
                    .collect::<Vec<_>>()
            })
            .unwrap_or_default();
        for (name, port) in ports {
            let Ok(input) = MidiInput::new("ichos-rack") else {
                continue;
            };
            let (mut tx, rx) = event_queue(1024);
            let callback = move |_: u64, bytes: &[u8], _: &mut ()| {
                if let Some(e) = EventKind::from_midi(bytes) {
                    tx.send(e);
                }
            };
            match input.connect(&port, "ichos-rack in", callback, ()) {
                Ok(c) => {
                    self.midi.push((c, name));
                    receivers.push(rx);
                }
                Err(e) => log::warn!("MIDI input {name:?}: {e}"),
            }
        }
        let mut core = self.lock();
        core.midi.truncate(1); // the on-screen keys stay
        core.midi.extend(receivers);
        self.midi.len()
    }
}

fn input_stream<T>(
    device: &Device,
    config: &StreamConfig,
    mut tx: rtrb::Producer<f32>,
) -> Result<Stream, String>
where
    T: SizedSample,
    f32: FromSample<T>,
{
    device
        .build_input_stream::<T, _, _>(
            *config,
            move |data: &[T], _| {
                for &s in data {
                    if tx.push(s.to_sample::<f32>()).is_err() {
                        break;
                    }
                }
            },
            |e| log::warn!("audio input: {e}"),
            None,
        )
        .map_err(|e| {
            format!(
                "couldn't open input {device} at {} Hz: {e}",
                config.sample_rate
            )
        })
}
