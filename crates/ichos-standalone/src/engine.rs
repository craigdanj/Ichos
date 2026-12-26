//! The part of the standalone app that runs on the audio thread.

use crate::MAX_BLOCK_FRAMES;
use crate::devices::InputAudio;
use cpal::{FromSample, SizedSample};
use ichos_core::wrapper::{OversampledRunner, ParamTable};
use ichos_core::{
    Event, EventKind, EventOutput, EventReceiver, EventSender, MidiMap, MpeReader, OwnedBuffer,
    Plugin, ProcessConfig, ProcessContext, ProcessStatus, Transport,
};
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

/// Most events delivered per device callback. Extra events wait in their
/// queues for the next callback rather than being dropped.
const MAX_EVENTS: usize = 1024;

/// A shared beat to play to.
struct Follow {
    link: Arc<ichos_link::Link>,
    clock: ichos_link::BlockClock,
    /// In microseconds.
    latency: i64,
}

impl Follow {
    /// The transport for a callback's first sample.
    fn transport(&mut self, frames: usize) -> Transport {
        let heard = self.clock.start(self.link.now(), frames) + self.latency;
        let state = self.link.state();
        let beat = state.beat_at(heard);
        Transport {
            playing: true,
            tempo: Some(state.tempo),
            time_signature: Some((4, 4)),
            position_beats: Some(beat),
            bar_start_beats: Some((beat / 4.0).floor() * 4.0),
            ..Transport::default()
        }
    }
}

/// The transport `frames` later, in the bar it's then in.
fn later(transport: &Transport, frames: usize, sample_rate: f64) -> Transport {
    let mut t = transport.advanced(frames, sample_rate);
    t.bar_start_beats = t.position_beats.map(|b| (b / 4.0).floor() * 4.0);
    t
}

pub(crate) struct Engine<P: Plugin> {
    plugin: P,
    scratch: OwnedBuffer,
    events: Vec<Event>,
    /// For a plugin that takes note expressions.
    mpe: Option<MpeReader>,
    mpe_events: Vec<Event>,
    output_events: EventOutput,
    midi: Vec<EventReceiver>,
    /// Where the plugin's output events go (to a MIDI output port).
    midi_out: Option<EventSender>,
    input: Option<InputAudio>,
    plugin_inputs: usize,
    sidechain: OwnedBuffer,
    /// Every device input channel, before routing.
    raw_input: OwnedBuffer,
    taps: Taps,
    sample_rate: f64,
    position: i64,
    link: Option<Follow>,
    failed: Arc<AtomicBool>,
    /// Finds parameters by hash for MIDI-mapped controllers.
    table: Arc<ParamTable>,
    /// Runs `process` at the plugin's oversampling rate.
    runner: OversampledRunner,
}

impl<P: Plugin> Engine<P> {
    #[cfg(test)]
    pub fn new(
        plugin: P,
        config: ProcessConfig,
        midi: Vec<EventReceiver>,
        input: Option<InputAudio>,
        taps: Taps,
    ) -> Self {
        let table = Arc::new(ParamTable::new(plugin.params()));
        let mut runner = OversampledRunner::new();
        runner.prepare::<P>(&config);
        Self::with_table(plugin, table, config, midi, input, taps, runner)
    }

    /// As [`Engine::new`], with the plugin's parameters already in `table`
    /// (shared with saved state, say), and `runner` prepared for `config`.
    pub fn with_table(
        plugin: P,
        table: Arc<ParamTable>,
        config: ProcessConfig,
        midi: Vec<EventReceiver>,
        input: Option<InputAudio>,
        taps: Taps,
        runner: OversampledRunner,
    ) -> Self {
        let input_channels = input
            .as_ref()
            .map_or(0, |i| i.channels.min(ichos_core::MAX_CHANNELS));
        Self {
            table,
            plugin,
            scratch: OwnedBuffer::new(config.output_channels, MAX_BLOCK_FRAMES),
            events: Vec::with_capacity(MAX_EVENTS),
            mpe: P::INFO.note_expressions.then(MpeReader::new),
            mpe_events: Vec::with_capacity(MAX_EVENTS),
            output_events: EventOutput::with_capacity(MAX_EVENTS),
            midi,
            midi_out: None,
            input,
            plugin_inputs: config.input_channels.min(config.output_channels),
            sidechain: OwnedBuffer::new(P::INFO.sidechain_channels as usize, MAX_BLOCK_FRAMES),
            raw_input: OwnedBuffer::new(input_channels, MAX_BLOCK_FRAMES),
            taps,
            sample_rate: config.sample_rate,
            position: 0,
            link: None,
            failed: Arc::new(AtomicBool::new(false)),
            runner,
        }
    }

    /// Prepares the plugin for a new sample rate and resets it. Off the audio thread.
    pub fn prepare(&mut self, sample_rate: f64) -> bool {
        let config = ProcessConfig {
            sample_rate,
            max_block_frames: MAX_BLOCK_FRAMES,
            input_channels: P::INFO.input_channels as usize,
            output_channels: P::INFO.output_channels as usize,
            realtime: true,
        };
        let plugin_config = self.runner.prepare::<P>(&config);
        let ok = catch_unwind(AssertUnwindSafe(|| {
            let ok = self.plugin.prepare(&plugin_config);
            self.plugin.reset();
            ok
        }))
        .unwrap_or(false);
        self.sample_rate = sample_rate;
        ok
    }

    /// Sends the plugin's output events here. Off the audio thread.
    pub fn set_midi_output(&mut self, sender: EventSender) {
        self.midi_out = Some(sender);
    }

    /// Takes tempo and beat from here. Off the audio thread.
    pub fn set_link(&mut self, link: Arc<ichos_link::Link>) {
        self.link = Some(Follow {
            link,
            clock: ichos_link::BlockClock::new(self.sample_rate),
            latency: 0,
        });
    }

    /// How long until the next [`render`](Self::render)'s sound is heard.
    pub fn set_latency(&mut self, latency: std::time::Duration) {
        if let Some(follow) = &mut self.link {
            follow.latency = latency.as_micros() as i64;
        }
    }

    /// Replaces the device input. Off the audio thread.
    pub fn set_input(&mut self, input: Option<InputAudio>) {
        let channels = input
            .as_ref()
            .map_or(0, |i| i.channels.min(ichos_core::MAX_CHANNELS));
        self.raw_input = OwnedBuffer::new(channels, MAX_BLOCK_FRAMES);
        self.input = input;
    }

    pub fn plugin_mut(&mut self) -> &mut P {
        &mut self.plugin
    }

    /// The audio callback's load, for the editor's CPU meter.
    pub fn process_load(&self) -> Arc<ichos_core::ProcessLoad> {
        self.table.process_load().clone()
    }

    /// The MIDI controller links applied to incoming control changes.
    pub fn midi_map(&self) -> Arc<MidiMap> {
        self.table.midi_map().clone()
    }

    /// Set once the plugin panics. After that the engine outputs silence.
    pub fn failed_flag(&self) -> Arc<AtomicBool> {
        self.failed.clone()
    }

    /// Fills one interleaved device buffer. Never allocates or locks.
    pub fn render<T: SizedSample + FromSample<f32>>(
        &mut self,
        out: &mut [T],
        device_channels: usize,
    ) {
        let _denormals = ichos_core::wrapper::DenormalGuard::new();
        let started = std::time::Instant::now();
        let total_frames = out.len() / device_channels.max(1);
        self.collect_events();
        self.trim_input_backlog(total_frames);

        let transport = self
            .link
            .as_mut()
            .map_or(Transport::default(), |l| l.transport(total_frames));
        let Self {
            plugin,
            scratch,
            events,
            output_events,
            midi_out,
            input,
            plugin_inputs,
            sidechain,
            raw_input,
            taps,
            sample_rate,
            position,
            failed,
            runner,
            ..
        } = self;
        let mut done = 0;
        while done < total_frames {
            let frames = (total_frames - done).min(MAX_BLOCK_FRAMES);
            let block_events = if done == 0 { &events[..] } else { &[] };
            let side_count = sidechain.channel_count();
            if let Some(input) = input.as_mut() {
                // Main input goes straight into the in-place buffer; the
                // device channels after it feed the sidechain.
                read_input(input, raw_input, frames);
            } else {
                for c in 0..raw_input.channel_count() {
                    raw_input.channel_mut(c)[..frames].fill(0.0);
                }
            }
            route_input(raw_input, scratch, *plugin_inputs, sidechain, frames);
            if let Some(tap) = taps.input.as_mut() {
                let n = raw_input.channel_count();
                let mut table: [&[f32]; ichos_core::MAX_CHANNELS] = [&[]; ichos_core::MAX_CHANNELS];
                for (c, slot) in table.iter_mut().enumerate().take(n) {
                    *slot = &raw_input.channel(c)[..frames];
                }
                tap.push(&table[..n]);
            }
            let mut side: [&[f32]; ichos_core::MAX_CHANNELS] = [&[]; ichos_core::MAX_CHANNELS];
            for (c, slot) in side.iter_mut().enumerate().take(side_count) {
                *slot = &sidechain.channel(c)[..frames];
            }
            scratch.with_buffer(frames, |buffer| {
                if !failed.load(Ordering::Relaxed) {
                    output_events.clear();
                    let transport = later(&transport, done, *sample_rate);
                    let mut context =
                        ProcessContext::new(block_events, &mut *output_events, *sample_rate)
                            .with_transport(Transport {
                                position_samples: Some(*position),
                                ..transport
                            })
                            .with_sidechain(&side[..side_count]);
                    match catch_unwind(AssertUnwindSafe(|| {
                        let _audio_thread = ichos_core::audio_thread::enter();
                        runner.process(plugin, buffer, &mut context)
                    })) {
                        Ok(ProcessStatus::Error(_)) => buffer.clear(),
                        Ok(_) => {
                            if let Some(tx) = midi_out.as_mut() {
                                for e in output_events.events() {
                                    tx.send(e.kind);
                                }
                            }
                        }
                        Err(_) => {
                            failed.store(true, Ordering::Relaxed);
                            buffer.clear();
                        }
                    }
                } else {
                    buffer.clear();
                }
                sanitize(buffer);
                if let Some(tap) = taps.output.as_mut() {
                    let mut table: [&[f32]; ichos_core::MAX_CHANNELS] =
                        [&[]; ichos_core::MAX_CHANNELS];
                    let n = buffer.channel_count();
                    for (c, slot) in table.iter_mut().enumerate().take(n) {
                        *slot = buffer.channel(c);
                    }
                    tap.push(&table[..n]);
                }
                write_interleaved(buffer, &mut out[done * device_channels..], device_channels);
            });
            *position += frames as i64;
            done += frames;
        }
        // Leftover samples if the device buffer isn't a whole number of frames.
        out[total_frames * device_channels..]
            .iter_mut()
            .for_each(|s| *s = T::from_sample(0.0));
        // the whole device callback against the time it lasts
        let sample_rate = self.sample_rate;
        self.table
            .process_load()
            .record(started.elapsed(), total_frames, sample_rate);
    }

    fn collect_events(&mut self) {
        self.events.clear();
        for rx in &mut self.midi {
            while self.events.len() < MAX_EVENTS {
                match rx.try_recv() {
                    Some(kind) => self.events.push(Event::new(0, kind)),
                    None => break,
                }
            }
        }
        // Mapped controllers set their parameter instead of reaching the plugin.
        let table = &self.table;
        self.events.retain(|e| {
            let EventKind::ControlChange { channel, cc, value } = e.kind else {
                return true;
            };
            match table.midi_map().handle_cc(channel, cc, value) {
                Some((hash, normalized)) => {
                    if let Some(p) = table.by_hash(hash) {
                        p.set_normalized(normalized);
                    }
                    false
                }
                None => true,
            }
        });
        // An MPE controller's channels become note expressions.
        if let Some(mpe) = &mut self.mpe {
            let map = table.midi_map();
            map.follow_mpe(mpe);
            self.mpe_events.clear();
            let out = &mut self.mpe_events;
            for &event in &self.events {
                mpe.read(event, &mut |e| {
                    if out.len() < out.capacity() {
                        out.push(e);
                    }
                });
            }
            std::mem::swap(&mut self.events, &mut self.mpe_events);
            map.follow_mpe(mpe);
        }
    }

    /// Input and output devices run on separate clocks. If input piles up
    /// (output started late or drifts slow), drop the oldest audio so latency
    /// stays at about two device buffers.
    fn trim_input_backlog(&mut self, frames: usize) {
        if let Some(input) = self.input.as_mut() {
            let keep = frames * 2 * input.channels;
            let excess = input.samples.slots().saturating_sub(keep);
            let excess = excess - excess % input.channels.max(1);
            if excess > 0 {
                if let Ok(chunk) = input.samples.read_chunk(excess) {
                    chunk.commit_all();
                }
            }
        }
    }
}

fn read_input(input: &mut InputAudio, raw: &mut OwnedBuffer, frames: usize) {
    for c in 0..raw.channel_count() {
        raw.channel_mut(c)[..frames].fill(0.0);
    }
    let channels = input.channels.max(1);
    for frame in 0..frames {
        if input.samples.slots() < channels {
            break; // underrun: the rest of the block stays silent
        }
        for c in 0..channels {
            let sample = input.samples.pop().unwrap_or(0.0);
            if c < raw.channel_count() {
                raw.channel_mut(c)[frame] = sample;
            }
        }
    }
}

/// Device input channels 0.. feed the plugin's main input; the ones after
/// that feed its sidechain. Everything else in `main` is cleared.
fn route_input(
    raw: &OwnedBuffer,
    main: &mut OwnedBuffer,
    main_channels: usize,
    side: &mut OwnedBuffer,
    frames: usize,
) {
    for c in 0..main.channel_count() {
        let dst = &mut main.channel_mut(c)[..frames];
        match (c < main_channels)
            .then_some(c)
            .filter(|c| *c < raw.channel_count())
        {
            Some(src) => dst.copy_from_slice(&raw.channel(src)[..frames]),
            None => dst.fill(0.0),
        }
    }
    for c in 0..side.channel_count() {
        let dst = &mut side.channel_mut(c)[..frames];
        match raw
            .channel_count()
            .checked_sub(main_channels)
            .filter(|n| c < *n)
        {
            Some(_) => dst.copy_from_slice(&raw.channel(main_channels + c)[..frames]),
            None => dst.fill(0.0),
        }
    }
}

/// Clamps output before it's recorded or sent to the device.
fn sanitize(buffer: &mut ichos_core::Buffer<'_, '_>) {
    for c in buffer.channels_mut() {
        for s in c {
            *s = if s.is_finite() {
                s.clamp(-2.0, 2.0)
            } else {
                0.0
            };
        }
    }
}

/// Where the engine copies audio for recording. Each tap is real-time safe.
#[derive(Default)]
pub(crate) struct Taps {
    /// The plugin's output.
    pub output: Option<ichos_io::RecordInput>,
    /// The device input, before the plugin.
    pub input: Option<ichos_io::RecordInput>,
}

/// Copies planar plugin output into an interleaved device buffer. A mono plugin
/// is sent to every device channel; extra device channels get silence.
fn write_interleaved<T: SizedSample + FromSample<f32>>(
    buffer: &ichos_core::Buffer<'_, '_>,
    out: &mut [T],
    device_channels: usize,
) {
    let plugin_channels = buffer.channel_count();
    for frame in 0..buffer.frames() {
        for c in 0..device_channels {
            let source = match plugin_channels {
                0 => None,
                1 => Some(0),
                n if c < n => Some(c),
                _ => None,
            };
            let sample = source.map_or(0.0, |s| buffer.channel(s)[frame]);
            // Never send NaN, infinity or wild values to the speakers.
            let sample = if sample.is_finite() {
                sample.clamp(-2.0, 2.0)
            } else {
                0.0
            };
            out[frame * device_channels + c] = T::from_sample(sample);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ichos_core::{Buffer, EventKind, PluginInfo, PluginKind, event_queue};
    use ichos_params::NoParams;

    /// Outputs 0.5 on the left, NaN on the right, and counts note-ons.
    #[derive(Default)]
    struct Probe {
        notes: usize,
        panic_on_note: bool,
    }

    impl Plugin for Probe {
        const INFO: PluginInfo = PluginInfo {
            name: "Probe",
            vendor: "Ichos",
            id: "dev.ichos.probe",
            version: "0.0.0",
            url: "",
            kind: PluginKind::Instrument,
            input_channels: 0,
            output_channels: 2,
            sidechain_channels: 0,
            input_layout: ichos_core::ChannelLayout::Auto,
            output_layout: ichos_core::ChannelLayout::Auto,
            wants_midi: true,
            produces_midi: false,
            note_expressions: false,
        };
        type Params = NoParams;
        fn params(&self) -> Arc<NoParams> {
            Arc::new(NoParams)
        }
        fn process(
            &mut self,
            buffer: &mut Buffer<'_, '_>,
            ctx: &mut ProcessContext<'_>,
        ) -> ProcessStatus {
            self.notes += ctx.events.len();
            if self.panic_on_note && !ctx.events.is_empty() {
                panic!("test panic");
            }
            buffer.channel_mut(0).fill(0.5);
            buffer.channel_mut(1).fill(f32::NAN);
            ProcessStatus::Normal
        }
    }

    fn config() -> ProcessConfig {
        ProcessConfig {
            sample_rate: 48_000.0,
            max_block_frames: MAX_BLOCK_FRAMES,
            input_channels: 0,
            output_channels: 2,
            realtime: true,
        }
    }

    /// Output = main input + 10 × sidechain.
    #[derive(Default)]
    struct Router;

    impl Plugin for Router {
        const INFO: PluginInfo = PluginInfo {
            name: "Router",
            vendor: "t",
            id: "t.router",
            input_channels: 1,
            output_channels: 1,
            sidechain_channels: 1,
            ..PluginInfo::effect()
        };
        type Params = NoParams;
        fn params(&self) -> Arc<NoParams> {
            Arc::new(NoParams)
        }
        fn process(
            &mut self,
            buffer: &mut Buffer<'_, '_>,
            ctx: &mut ProcessContext<'_>,
        ) -> ProcessStatus {
            for (s, side) in buffer.channel_mut(0).iter_mut().zip(ctx.sidechain[0]) {
                *s += 10.0 * side;
            }
            ProcessStatus::Normal
        }
    }

    #[test]
    fn routes_device_input_and_records_both_taps() {
        let dir = std::env::temp_dir().join(format!("ichos-engine-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let (mut tx, rx) = rtrb::RingBuffer::new(64);
        // Three device input channels: main, sidechain, and one the plugin ignores.
        for frame in 0..8 {
            for value in [frame as f32 * 0.01, 0.001, 0.5] {
                tx.push(value).unwrap();
            }
        }
        let input = crate::devices::InputAudio {
            samples: rx,
            channels: 3,
        };
        let (out_tap, out_rec) = ichos_io::start_recording(ichos_io::RecorderConfig::new(
            dir.join("out.wav"),
            48_000,
            1,
        ))
        .unwrap();
        let (in_tap, in_rec) =
            ichos_io::start_recording(ichos_io::RecorderConfig::new(dir.join("in.wav"), 48_000, 3))
                .unwrap();
        let config = ProcessConfig {
            input_channels: 1,
            output_channels: 1,
            ..config()
        };
        let taps = Taps {
            output: Some(out_tap),
            input: Some(in_tap),
        };
        let mut engine = Engine::new(Router, config, Vec::new(), Some(input), taps);
        let mut out = vec![0.0f32; 8];
        engine.render(&mut out, 1);
        assert!((out[3] - (0.03 + 0.01)).abs() < 1e-6, "{out:?}");
        drop(engine); // closes the taps

        assert_eq!(out_rec.stop().unwrap().frames, 8);
        assert_eq!(in_rec.stop().unwrap().frames, 8);
        let recorded = ichos_io::read_file(dir.join("out.wav")).unwrap();
        assert_eq!(recorded.channels[0], out);
        let raw = ichos_io::read_file(dir.join("in.wav")).unwrap();
        assert_eq!(raw.channels.len(), 3);
        assert_eq!(raw.channels[2], vec![0.5; 8]);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn interleaves_sanitizes_and_splits_large_callbacks() {
        let mut engine = Engine::new(
            Probe::default(),
            config(),
            Vec::new(),
            None,
            Taps::default(),
        );
        let mut out = vec![1.0f32; (MAX_BLOCK_FRAMES * 2 + 10) * 3]; // 3-channel device
        engine.render(&mut out, 3);
        // the whole device callback is one block for the CPU meter
        let load = engine.process_load().stats();
        assert_eq!(load.blocks, 1);
        let lasts = (MAX_BLOCK_FRAMES * 2 + 10) as f64 / 48_000.0;
        assert!((load.audio.as_secs_f64() - lasts).abs() < 1e-8);
        for frame in out.chunks(3) {
            assert_eq!(frame, &[0.5, 0.0, 0.0]);
        }
        assert_eq!(engine.position, (MAX_BLOCK_FRAMES * 2 + 10) as i64);
    }

    #[test]
    fn delivers_midi_and_survives_a_panicking_plugin() {
        let (mut tx, rx) = event_queue(8);
        let plugin = Probe {
            panic_on_note: true,
            ..Probe::default()
        };
        let mut engine = Engine::new(plugin, config(), vec![rx], None, Taps::default());
        let mut out = vec![0.0f32; 64 * 2];
        engine.render(&mut out, 2);
        assert!(out.iter().step_by(2).all(|s| *s == 0.5));

        tx.send(EventKind::NoteOn {
            channel: 0,
            key: 60,
            velocity: 1.0,
            note_id: -1,
        });
        let hook = std::panic::take_hook();
        std::panic::set_hook(Box::new(|_| {}));
        engine.render(&mut out, 2);
        std::panic::set_hook(hook);

        assert!(engine.failed.load(Ordering::Relaxed));
        assert!(
            out.iter().all(|s| *s == 0.0),
            "a panicking plugin must be silenced"
        );
        engine.render(&mut out, 2);
        assert!(out.iter().all(|s| *s == 0.0));
    }

    #[test]
    fn the_transport_follows_link_through_a_callback() {
        // nothing leaves this computer
        let link = Arc::new(ichos_link::Link::on(125.0, [127, 0, 0, 1].into()));
        let mut follow = Follow {
            link: link.clone(),
            clock: ichos_link::BlockClock::new(48_000.0),
            latency: 20_000,
        };
        let before = link.state().beat_at(link.now());
        let t = follow.transport(4800);
        let (beat, tempo) = (t.position_beats.unwrap(), t.tempo.unwrap());
        assert!(t.playing);
        // the beat that's heard, 20 ms from now
        let ahead = (beat - before) * 60.0 / tempo;
        assert!((0.019..0.5).contains(&ahead), "{ahead} s");
        // the callback's later blocks go on from there
        let end = later(&t, 4800, 48_000.0).position_beats.unwrap();
        assert!((end - beat - 0.1 * tempo / 60.0).abs() < 1e-9);
        let far = later(&t, 480_000, 48_000.0);
        let into_bar = far.position_beats.unwrap() - far.bar_start_beats.unwrap();
        assert!((0.0..4.0).contains(&into_bar), "{into_bar}");
        // and the next callback from the end of this one, near enough
        let next = follow.transport(4800).position_beats.unwrap();
        assert!((next - end).abs() * 60.0 / tempo < 0.11);
    }
}
