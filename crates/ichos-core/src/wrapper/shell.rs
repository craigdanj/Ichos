use super::ParamTable;
use crate::{
    Buffer, Event, EventKind, EventOutput, MAX_CHANNELS, OwnedBuffer, Plugin, PluginKind,
    ProcessConfig, ProcessContext, ProcessStatus, Sample, Speaker, Tail, Transport, convert,
};
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::Arc;

const MAX_EVENTS: usize = 4096;
const MAX_PARAM_CHANGES: usize = 4096;

#[derive(Debug, Clone, Copy)]
struct ParamChange {
    time: u32,
    index: usize,
    normalized: f32,
}

/// The host-independent half of every plugin wrapper.
///
/// Per block, a wrapper:
/// 1. calls [`Shell::begin`],
/// 2. copies host input into [`Shell::input_mut`] / [`Shell::sidechain_mut`],
///    and queues events with [`Shell::push_event`] / [`Shell::push_param`],
/// 3. calls [`Shell::run`],
/// 4. copies [`Shell::output`] back to the host, sends [`Shell::output_events`],
///    and reports [`Shell::midi_param_changes`] as parameter changes.
///
/// Hosts running in double precision: start the block with
/// [`Shell::begin_f64`] and copy with [`Shell::write_input`],
/// [`Shell::write_sidechain`] and [`Shell::read_output`], which take either
/// sample type. A plugin with [`Plugin::DOUBLE_PRECISION`] then processes
/// `f64` throughout; others get `f32`, converted on the way in and out.
///
/// Control changes linked in the table's [`MidiMap`](crate::MidiMap) become
/// parameter changes (and are learned, during MIDI learn) instead of events.
///
/// Copying through scratch buffers means in-place host buffers (input and
/// output sharing memory) are never borrowed twice. The block is split at each
/// parameter change so automation is sample-accurate. A panicking plugin is
/// silenced for good; output is sanitized (no NaN or infinity).
pub struct Shell<P: Plugin> {
    plugin: P,
    table: Arc<ParamTable>,
    main: OwnedBuffer,
    /// The main buffer for double-precision blocks (empty unless the plugin
    /// has [`Plugin::DOUBLE_PRECISION`]).
    main64: OwnedBuffer<f64>,
    /// This block runs through `main64` and [`Plugin::process_f64`].
    double: bool,
    side: OwnedBuffer,
    frames: usize,
    events: Vec<Event>,
    segment_events: Vec<Event>,
    /// `(time, position)` of each event, for sorting them without allocating.
    event_order: Vec<(u32, u32)>,
    params: Vec<ParamChange>,
    /// `(time, hash, normalized)` set by mapped MIDI controllers this block.
    midi_changes: Vec<(u32, u32, f32)>,
    output: EventOutput,
    segment_output: EventOutput,
    config: Option<ProcessConfig>,
    timing: Arc<super::Timing>,
    realtime: bool,
    /// The last block changed the latency.
    latency_moved: bool,
    voices_changed: bool,
    failed: bool,
    /// Runs `process` at [`Plugin::OVERSAMPLING`].
    runner: super::OversampledRunner,
    /// An effect's input, for when it's bypassed.
    dry: DryDelay,
    mpe: crate::MpeReader,
}

impl<P: Plugin> std::fmt::Debug for Shell<P> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Shell")
            .field("config", &self.config)
            .field("failed", &self.failed)
            .finish_non_exhaustive()
    }
}

impl<P: Plugin> Shell<P> {
    pub fn new(plugin: P, table: Arc<ParamTable>) -> Self {
        let timing = Arc::<super::Timing>::default();
        timing.follow_voices(plugin.voice_info());
        Self {
            plugin,
            table,
            main: OwnedBuffer::new(0, 0),
            main64: OwnedBuffer::zeroed(0, 0),
            double: false,
            side: OwnedBuffer::new(0, 0),
            frames: 0,
            events: Vec::with_capacity(MAX_EVENTS),
            segment_events: Vec::with_capacity(MAX_EVENTS),
            event_order: Vec::with_capacity(MAX_EVENTS),
            params: Vec::with_capacity(MAX_PARAM_CHANGES),
            midi_changes: Vec::with_capacity(MAX_PARAM_CHANGES),
            output: EventOutput::with_capacity(MAX_EVENTS),
            segment_output: EventOutput::with_capacity(MAX_EVENTS),
            config: None,
            timing,
            realtime: true,
            latency_moved: false,
            voices_changed: false,
            failed: false,
            runner: super::OversampledRunner::new(),
            dry: DryDelay::default(),
            mpe: crate::MpeReader::new(),
        }
    }

    pub fn plugin(&mut self) -> &mut P {
        &mut self.plugin
    }

    pub fn table(&self) -> &Arc<ParamTable> {
        &self.table
    }

    /// Allocates for a session and prepares the plugin. Main thread, audio stopped.
    pub fn prepare(&mut self, sample_rate: f64, max_block_frames: usize, realtime: bool) -> bool {
        let max = max_block_frames.max(1);
        let config = ProcessConfig {
            sample_rate,
            max_block_frames: max,
            input_channels: P::INFO.input_channels as usize,
            output_channels: P::INFO.output_channels as usize,
            realtime,
        };
        let plugin_config = self.runner.prepare::<P>(&config);
        let ok = catch_unwind(AssertUnwindSafe(|| {
            let ok = self.plugin.prepare(&plugin_config);
            if ok {
                self.plugin.reset();
            }
            ok
        }))
        .unwrap_or(false);
        if !ok {
            return false;
        }
        let channels = (P::INFO.output_channels as usize)
            .max(P::INFO.input_channels as usize)
            .min(MAX_CHANNELS);
        self.main = OwnedBuffer::new(channels, max);
        // oversampled plugins run in f32 (the filters are f32)
        let double = P::DOUBLE_PRECISION && self.runner.factor() == 1;
        self.main64 = OwnedBuffer::zeroed(if double { channels } else { 0 }, max);
        self.side = OwnedBuffer::new((P::INFO.sidechain_channels as usize).min(MAX_CHANNELS), max);
        let latency = self.runner.latency(self.plugin.latency_samples());
        self.dry = if P::INFO.kind == PluginKind::Effect {
            let inputs = (P::INFO.input_channels as usize).min(channels);
            DryDelay::new(inputs, latency as usize)
        } else {
            DryDelay::default()
        };
        self.timing
            .prepare(latency, self.runner.tail(self.plugin.tail()));
        self.latency_moved = false;
        self.realtime = realtime;
        self.config = Some(config);
        true
    }

    /// Whether the blocks to come play live or are part of an offline render,
    /// where the host says so between calls to [`prepare`](Self::prepare).
    pub fn set_realtime(&mut self, realtime: bool) {
        self.realtime = realtime;
    }

    pub fn config(&self) -> Option<ProcessConfig> {
        self.config
    }

    /// The latency as of the last block, in host samples.
    pub fn latency(&self) -> u32 {
        self.timing.latency()
    }

    pub fn tail(&self) -> Tail {
        self.timing.tail()
    }

    /// The latency and tail, readable while the shell is busy.
    pub fn timing(&self) -> &Arc<super::Timing> {
        &self.timing
    }

    /// Whether the plugin's latency changed during the last block, so the
    /// wrapper should get the host to read it again.
    pub fn latency_moved(&self) -> bool {
        self.latency_moved
    }

    /// Whether [`Plugin::voice_info`] changed during the last block.
    pub fn voices_changed(&self) -> bool {
        self.voices_changed
    }

    /// Reads the latency and voices again, on the audio thread.
    fn follow_plugin(&mut self) {
        self.latency_moved = false;
        self.voices_changed = false;
        if self.failed {
            return;
        }
        let plugin = &self.plugin;
        let read = catch_unwind(AssertUnwindSafe(|| {
            let _audio_thread = crate::audio_thread::enter();
            (plugin.latency_samples(), plugin.voice_info())
        }));
        if let Ok((latency, voices)) = read {
            self.latency_moved = self.timing.follow(self.runner.latency(latency));
            self.voices_changed = self.timing.follow_voices(voices);
        }
    }

    pub fn reset(&mut self) {
        self.dry.reset();
        self.mpe.reset();
        if !self.failed {
            self.runner.reset();
            let plugin = &mut self.plugin;
            if catch_unwind(AssertUnwindSafe(|| plugin.reset())).is_err() {
                self.failed = true;
            }
        }
    }

    /// Starts a block of `frames` samples. Returns the frames the shell can
    /// take, which may be fewer if the host broke its maximum block size.
    pub fn begin(&mut self, frames: usize) -> usize {
        self.double = false;
        self.frames = frames.min(self.main.max_frames());
        for c in 0..self.main.channel_count() {
            self.main.channel_mut(c)[..self.frames].fill(0.0);
        }
        for c in 0..self.side.channel_count() {
            self.side.channel_mut(c)[..self.frames].fill(0.0);
        }
        self.events.clear();
        self.params.clear();
        self.midi_changes.clear();
        self.output.clear();
        self.frames
    }

    /// Starts a block whose host audio is `f64`. The plugin processes it in
    /// double precision if it has [`Plugin::DOUBLE_PRECISION`].
    pub fn begin_f64(&mut self, frames: usize) -> usize {
        let frames = self.begin(frames);
        self.double = P::DOUBLE_PRECISION && self.main64.channel_count() > 0;
        if self.double {
            for c in 0..self.main64.channel_count() {
                self.main64.channel_mut(c)[..frames].fill(0.0);
            }
        }
        frames
    }

    /// Whether this block runs in double precision.
    pub fn is_double(&self) -> bool {
        self.double
    }

    /// Copies main input channel `channel` from the host, in either sample
    /// type (converted as needed).
    pub fn write_input<T: Sample>(&mut self, channel: usize, src: &[T]) {
        if channel >= P::INFO.input_channels as usize {
            return;
        }
        let n = src.len().min(self.frames);
        if self.double {
            if channel < self.main64.channel_count() {
                convert(&src[..n], &mut self.main64.channel_mut(channel)[..n]);
            }
        } else if channel < self.main.channel_count() {
            convert(&src[..n], &mut self.main.channel_mut(channel)[..n]);
        }
    }

    /// Copies sidechain channel `channel` from the host (sidechains are
    /// processed as `f32`).
    pub fn write_sidechain<T: Sample>(&mut self, channel: usize, src: &[T]) {
        let frames = self.frames;
        if let Some(dst) = self.sidechain_mut(channel) {
            let n = src.len().min(frames);
            convert(&src[..n], &mut dst[..n]);
        }
    }

    /// Copies output channel `channel` of the last block to the host, in
    /// either sample type; anything past the block (or a channel the plugin
    /// doesn't have) is silenced.
    pub fn read_output<T: Sample>(&self, channel: usize, dst: &mut [T]) {
        let n = self.frames.min(dst.len());
        let has = channel < P::INFO.output_channels as usize;
        let written = if self.double && has && channel < self.main64.channel_count() {
            convert(&self.main64.channel(channel)[..n], &mut dst[..n]);
            n
        } else if !self.double && has && channel < self.main.channel_count() {
            convert(&self.main.channel(channel)[..n], &mut dst[..n]);
            n
        } else {
            0
        };
        dst[written..].fill(T::ZERO);
    }

    /// Where to copy main input channel `channel` (first `frames` samples).
    pub fn input_mut(&mut self, channel: usize) -> Option<&mut [f32]> {
        let frames = self.frames;
        (channel < P::INFO.input_channels as usize && channel < self.main.channel_count())
            .then(|| &mut self.main.channel_mut(channel)[..frames])
    }

    /// Where to copy sidechain channel `channel`.
    pub fn sidechain_mut(&mut self, channel: usize) -> Option<&mut [f32]> {
        let frames = self.frames;
        (channel < self.side.channel_count()).then(|| &mut self.side.channel_mut(channel)[..frames])
    }

    /// Queues an event, in any order: [`run`](Self::run) sorts them by time.
    /// Events at the same time keep the order they were queued in.
    ///
    /// A control change linked in the MIDI map becomes a parameter change
    /// instead (see [`Shell::midi_param_changes`]).
    pub fn push_event(&mut self, event: Event) -> bool {
        if let EventKind::ControlChange { channel, cc, value } = event.kind {
            if let Some((hash, normalized)) = self.table.midi_map().handle_cc(channel, cc, value) {
                if self.midi_changes.len() < self.midi_changes.capacity() {
                    self.midi_changes.push((event.time, hash, normalized));
                }
                return self.push_param(event.time, hash, normalized);
            }
        }
        if self.events.len() < self.events.capacity() {
            self.events.push(event);
            true
        } else {
            false
        }
    }

    /// Queues a parameter change at `time`, applied sample-accurately.
    pub fn push_param(&mut self, time: u32, hash: u32, normalized: f32) -> bool {
        match self.table.index_of(hash) {
            Some(index) if self.params.len() < self.params.capacity() => {
                self.params.push(ParamChange {
                    time,
                    index,
                    normalized,
                });
                true
            }
            Some(index) => {
                // Out of room: apply now rather than lose it.
                if let Some(p) = self.table.get(index) {
                    p.set_normalized(normalized);
                }
                false
            }
            None => false,
        }
    }

    /// Processes the block, timing it in the table's
    /// [`process_load`](ParamTable::process_load). Real-time safe.
    pub fn run(&mut self, transport: Transport) -> ProcessStatus {
        let start = std::time::Instant::now();
        let status = self.run_block(transport);
        self.follow_plugin();
        if let Some(config) = self.config {
            self.table
                .process_load()
                .record(start.elapsed(), self.frames, config.sample_rate);
        }
        status
    }

    /// Puts the queued events in time order. VST3 sends controllers and notes
    /// separately, so they're queued one list after the other. Real-time safe.
    fn sort_events(&mut self) {
        if self.events.is_sorted_by_key(|e| e.time) {
            return;
        }
        // The standard stable sort allocates, so sort by time and position
        // and copy the events over in that order.
        self.event_order.clear();
        self.event_order
            .extend((0u32..).zip(&self.events).map(|(i, e)| (e.time, i)));
        self.event_order.sort_unstable();
        self.segment_events.clear();
        self.segment_events.extend(
            self.event_order
                .iter()
                .map(|&(_, i)| self.events[i as usize]),
        );
        std::mem::swap(&mut self.events, &mut self.segment_events);
    }

    /// Turns an MPE controller's channels into note expressions, for a plugin
    /// that takes those. Real-time safe.
    fn read_mpe(&mut self) {
        if !P::INFO.note_expressions {
            return;
        }
        let map = self.table.midi_map();
        map.follow_mpe(&mut self.mpe);
        self.segment_events.clear();
        let out = &mut self.segment_events;
        for &event in &self.events {
            self.mpe.read(event, &mut |e| {
                if out.len() < out.capacity() {
                    out.push(e);
                }
            });
        }
        std::mem::swap(&mut self.events, &mut self.segment_events);
        map.follow_mpe(&mut self.mpe);
    }

    fn run_block(&mut self, transport: Transport) -> ProcessStatus {
        let Some(config) = self.config else {
            return ProcessStatus::Error("not prepared");
        };
        let _denormals = super::DenormalGuard::new();
        let frames = self.frames;
        // Host lists are sorted by time; sort_unstable doesn't allocate and
        // only matters if a host breaks that rule.
        if !self.params.is_sorted_by_key(|c| c.time) {
            self.params.sort_unstable_by_key(|c| c.time);
        }
        self.sort_events();
        self.read_mpe();

        let mut status = ProcessStatus::Sleep;
        let mut start = 0usize;
        let (mut next_param, mut next_event) = (0usize, 0usize);
        while start < frames || (frames == 0 && start == 0) {
            while let Some(c) = self
                .params
                .get(next_param)
                .filter(|c| c.time as usize <= start)
            {
                if let Some(p) = self.table.get(c.index) {
                    p.set_normalized(c.normalized);
                }
                next_param += 1;
            }
            let end = self
                .params
                .get(next_param)
                .map_or(frames, |c| (c.time as usize).clamp(start + 1, frames));
            self.segment_events.clear();
            while let Some(e) = self
                .events
                .get(next_event)
                .filter(|e| (e.time as usize) < end || end == frames)
            {
                self.segment_events.push(Event {
                    time: (e.time as usize).saturating_sub(start) as u32,
                    kind: e.kind,
                });
                next_event += 1;
            }
            let segment_status = self.run_segment(start..end, config.sample_rate, transport, start);
            if segment_status != ProcessStatus::Sleep {
                status = ProcessStatus::Normal;
            }
            if frames == 0 {
                break;
            }
            start = end;
        }
        // Parameter changes timed past the block still count.
        for c in &self.params[next_param..] {
            if let Some(p) = self.table.get(c.index) {
                p.set_normalized(c.normalized);
            }
        }
        self.sanitize();
        status
    }

    fn run_segment(
        &mut self,
        range: std::ops::Range<usize>,
        sample_rate: f64,
        transport: Transport,
        offset: usize,
    ) -> ProcessStatus {
        let mut side: [&[f32]; MAX_CHANNELS] = [&[]; MAX_CHANNELS];
        let side_count = self.side.channel_count();
        for (c, slot) in side.iter_mut().enumerate().take(side_count) {
            *slot = &self.side.channel(c)[range.clone()];
        }
        let bypassed = self.table.bypassed();
        let realtime = self.realtime;
        let Self {
            plugin,
            main,
            main64,
            double,
            segment_events,
            segment_output,
            failed,
            output,
            runner,
            dry,
            ..
        } = self;
        if *double {
            dry.run(main64, range.clone(), bypassed);
        } else {
            dry.run(main, range.clone(), bypassed);
        }
        let segment = Segment {
            events: segment_events,
            segment_output,
            output,
            sidechain: &side[..side_count],
            transport: transport.advanced(offset, sample_rate),
            sample_rate,
            realtime,
            offset,
            failed,
            bypassed,
        };
        let status = if *double {
            segment.run(plugin, main64, range.clone(), P::process_f64)
        } else {
            segment.run(plugin, main, range.clone(), |plugin, buffer, context| {
                runner.process(plugin, buffer, context)
            })
        };
        if bypassed && !*failed && spreads_mono::<P>() {
            if *double {
                spread_mono(main64, range);
            } else {
                spread_mono(main, range);
            }
        }
        // a bypassed effect may still have sound to come
        if bypassed && !dry.is_empty() && !*failed {
            ProcessStatus::Normal
        } else {
            status
        }
    }

    fn sanitize(&mut self) {
        let frames = self.frames;
        for c in 0..self.main.channel_count() {
            for s in &mut self.main.channel_mut(c)[..frames] {
                if !s.is_finite() {
                    *s = 0.0;
                }
            }
        }
        if self.double {
            for c in 0..self.main64.channel_count() {
                for s in &mut self.main64.channel_mut(c)[..frames] {
                    if !s.is_finite() {
                        *s = 0.0;
                    }
                }
            }
        }
    }

    /// Output channel `channel` of the last block.
    pub fn output(&self, channel: usize) -> &[f32] {
        if channel < P::INFO.output_channels as usize && channel < self.main.channel_count() {
            &self.main.channel(channel)[..self.frames]
        } else {
            &[]
        }
    }

    /// Events the plugin sent during the last block, in time order.
    pub fn output_events(&self) -> &[Event] {
        self.output.events()
    }

    /// Parameter changes made by mapped MIDI controllers this block, as
    /// `(time, hash, normalized)`, for the wrapper to report to the host so
    /// it records them and its controls follow.
    pub fn midi_param_changes(&self) -> &[(u32, u32, f32)] {
        &self.midi_changes
    }

    /// Whether the plugin has panicked and been silenced.
    pub fn failed(&self) -> bool {
        self.failed
    }
}

/// Whether a bypassed `P` plays its mono input on both the left and right.
/// Otherwise it would come out of the left side only.
fn spreads_mono<P: Plugin>() -> bool {
    P::INFO.kind == PluginKind::Effect
        && P::INFO.input_channels == 1
        && P::INFO
            .output_layout()
            .speakers()
            .starts_with(&[Speaker::Left, Speaker::Right])
}

fn spread_mono<T: Sample>(main: &mut OwnedBuffer<T>, range: std::ops::Range<usize>) {
    main.with_range(range, |buffer| {
        for i in 0..buffer.frames() {
            let x = buffer.channel(0)[i];
            buffer.channel_mut(1)[i] = x;
        }
    });
}

/// Holds an effect's input back by its latency. Hosts line tracks up by the
/// latency a plugin reports and don't know when it's bypassed, so the input
/// must come out as late as the processed sound would. Always fed, so that
/// switching bypass on carries straight on.
#[derive(Default)]
struct DryDelay {
    /// The last `latency` samples of each channel. `f64` holds either
    /// precision exactly.
    channels: Vec<Vec<f64>>,
    next: usize,
}

impl DryDelay {
    fn new(channels: usize, latency: usize) -> Self {
        Self {
            channels: if latency == 0 {
                Vec::new()
            } else {
                vec![vec![0.0; latency]; channels]
            },
            next: 0,
        }
    }

    /// Whether there's nothing to delay.
    fn is_empty(&self) -> bool {
        self.channels.is_empty()
    }

    fn reset(&mut self) {
        for c in &mut self.channels {
            c.fill(0.0);
        }
        self.next = 0;
    }

    /// Takes in samples `range` of `main`, and with `replace` puts the
    /// delayed input in their place.
    fn run<T: Sample>(
        &mut self,
        main: &mut OwnedBuffer<T>,
        range: std::ops::Range<usize>,
        replace: bool,
    ) {
        let start = self.next;
        for (c, held) in self.channels.iter_mut().enumerate() {
            let mut next = start;
            for x in &mut main.channel_mut(c)[range.clone()] {
                let late = std::mem::replace(&mut held[next], x.to_f64());
                if replace {
                    *x = T::from_f64(late);
                }
                next = if next + 1 == held.len() { 0 } else { next + 1 };
            }
            self.next = next;
        }
    }
}

/// One stretch of a block between parameter changes, for either sample type.
struct Segment<'a> {
    events: &'a [Event],
    segment_output: &'a mut EventOutput,
    output: &'a mut EventOutput,
    sidechain: &'a [&'a [f32]],
    transport: Transport,
    sample_rate: f64,
    realtime: bool,
    offset: usize,
    failed: &'a mut bool,
    bypassed: bool,
}

impl Segment<'_> {
    fn run<P: Plugin, T: Sample>(
        self,
        plugin: &mut P,
        main: &mut OwnedBuffer<T>,
        range: std::ops::Range<usize>,
        mut process: impl FnMut(
            &mut P,
            &mut Buffer<'_, '_, T>,
            &mut ProcessContext<'_>,
        ) -> ProcessStatus,
    ) -> ProcessStatus {
        let Self {
            events,
            segment_output,
            output,
            sidechain,
            transport,
            sample_rate,
            realtime,
            offset,
            failed,
            bypassed,
        } = self;
        main.with_range(range, |buffer| {
            if *failed || bypassed {
                // Effects pass their input through; instruments go silent.
                if *failed || P::INFO.kind == PluginKind::Instrument {
                    buffer.clear();
                }
                // A bypassed MIDI effect passes its events through.
                if !*failed && P::INFO.kind == PluginKind::MidiEffect {
                    for e in events.iter() {
                        output.push(Event {
                            time: e.time + offset as u32,
                            kind: e.kind,
                        });
                    }
                }
                return ProcessStatus::Sleep;
            }
            segment_output.clear();
            let mut context = ProcessContext {
                events,
                output_events: segment_output,
                sidechain,
                transport,
                sample_rate,
                realtime,
            };
            match catch_unwind(AssertUnwindSafe(|| {
                let _audio_thread = crate::audio_thread::enter();
                process(plugin, buffer, &mut context)
            })) {
                Ok(ProcessStatus::Error(_)) => {
                    buffer.clear();
                    ProcessStatus::Normal
                }
                Ok(status) => {
                    for e in context.output_events.events() {
                        output.push(Event {
                            time: e.time + offset as u32,
                            kind: e.kind,
                        });
                    }
                    status
                }
                Err(_) => {
                    *failed = true;
                    buffer.clear();
                    ProcessStatus::Sleep
                }
            }
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Buffer, EventKind, PluginInfo};
    use ichos_params::{FloatParam, FloatRange, Params, stable_hash};

    #[derive(ichos_params::Params)]
    #[params(crate = "ichos_params")]
    struct LevelParams {
        level: FloatParam,
    }

    /// Writes the level parameter as a constant signal, adds input, counts events.
    struct Level {
        params: Arc<LevelParams>,
        notes: usize,
        panic_now: bool,
    }

    impl Default for Level {
        fn default() -> Self {
            let level = FloatParam::new(
                "level",
                "Level",
                0.0,
                FloatRange::Linear { min: 0.0, max: 1.0 },
            );
            Self {
                params: Arc::new(LevelParams { level }),
                notes: 0,
                panic_now: false,
            }
        }
    }

    impl Plugin for Level {
        const INFO: PluginInfo = PluginInfo {
            name: "Level",
            vendor: "t",
            id: "t.level",
            input_channels: 1,
            output_channels: 1,
            note_expressions: true,
            ..PluginInfo::effect()
        };
        type Params = LevelParams;
        fn params(&self) -> Arc<LevelParams> {
            self.params.clone()
        }
        fn process(
            &mut self,
            buffer: &mut Buffer<'_, '_>,
            ctx: &mut ProcessContext<'_>,
        ) -> ProcessStatus {
            assert!(!self.panic_now, "boom");
            let level = self.params.level.value();
            for s in buffer.channel_mut(0) {
                *s += level;
            }
            for e in ctx.events {
                self.notes += 1;
                ctx.output_events.push(*e);
            }
            if self.notes == 99 {
                buffer.channel_mut(0)[0] = f32::NAN;
            }
            ProcessStatus::Normal
        }
    }

    /// Adds an offset too small for `f32` to hold next to 1.0.
    #[derive(Default)]
    struct Fine;
    const TINY: f64 = 1e-12;

    impl Plugin for Fine {
        const INFO: PluginInfo = PluginInfo {
            name: "Fine",
            vendor: "t",
            id: "t.fine",
            input_channels: 1,
            output_channels: 1,
            ..PluginInfo::effect()
        };
        const DOUBLE_PRECISION: bool = true;
        type Params = ichos_params::NoParams;
        fn params(&self) -> Arc<ichos_params::NoParams> {
            Arc::default()
        }
        fn process(
            &mut self,
            buffer: &mut Buffer<'_, '_>,
            _: &mut ProcessContext<'_>,
        ) -> ProcessStatus {
            buffer
                .channel_mut(0)
                .iter_mut()
                .for_each(|s| *s += TINY as f32);
            ProcessStatus::Normal
        }
        fn process_f64(
            &mut self,
            buffer: &mut Buffer<'_, '_, f64>,
            _: &mut ProcessContext<'_>,
        ) -> ProcessStatus {
            buffer.channel_mut(0).iter_mut().for_each(|s| *s += TINY);
            ProcessStatus::Normal
        }
    }

    #[test]
    fn an_mpe_controllers_channels_become_note_expressions() {
        let plugin = Level::default();
        let (table, _) = ParamTable::for_plugin(plugin.params());
        let mut shell = Shell::new(plugin, Arc::new(table));
        assert!(shell.prepare(48_000.0, 64, true));
        let map = shell.table().midi_map().clone();
        let mut play = |events: &[(u32, [u8; 3])]| -> Vec<EventKind> {
            shell.begin(64);
            for (time, bytes) in events {
                let kind = EventKind::from_midi(bytes).unwrap();
                shell.push_event(Event::new(*time, kind));
            }
            shell.run(Transport::default());
            shell.output_events().iter().map(|e| e.kind).collect()
        };
        let bend = EventKind::PitchBend {
            channel: 1,
            value: 0.5,
        };
        // the note first, though the host queued it last
        let block = [(8, [0xE1, 0, 96]), (0, [0x91, 60, 100])];
        assert_eq!(play(&block)[1], bend, "nothing says it's MPE");
        assert!(!map.mpe_active());
        map.set_mpe(crate::MpeMode::On);
        play(&[(0, [0xE1, 0, 64])]);
        let tuned = EventKind::NoteExpression {
            note_id: -1,
            channel: 1,
            key: 60,
            expression: crate::NoteExpression::Tuning,
            value: 24.0,
        };
        assert_eq!(play(&[(8, [0xE1, 0, 96])]), [tuned]);
        assert!(map.mpe_active());
    }

    #[test]
    fn double_precision_hosts() {
        // a plugin that processes f64 keeps the precision end to end
        let plugin = Fine;
        let (table, _) = ParamTable::for_plugin(plugin.params());
        let mut shell = Shell::new(plugin, Arc::new(table));
        assert!(shell.prepare(48_000.0, 64, true));
        assert_eq!(shell.begin_f64(4), 4);
        assert!(shell.is_double());
        shell.write_input(0, &[1.0f64; 4]);
        shell.run(Transport::default());
        let mut out = [0.0f64; 6];
        shell.read_output(0, &mut out);
        assert_eq!(out[..4], [1.0 + TINY; 4]);
        assert_eq!(out[4..], [0.0; 2], "past the block: silence");
        // the same host in f32: the offset is lost, as it must be
        shell.begin(4);
        shell.write_input(0, &[1.0f32; 4]);
        shell.run(Transport::default());
        let mut out = [0.0f32; 4];
        shell.read_output(0, &mut out);
        assert_eq!(out, [1.0; 4]);

        // a single-precision plugin in a double-precision host: converted
        let mut shell = shell_with_level(0.25);
        shell.begin_f64(3);
        assert!(!shell.is_double());
        shell.write_input(0, &[0.5f64; 3]);
        shell.run(Transport::default());
        let mut out = [0.0f64; 3];
        shell.read_output(0, &mut out);
        assert_eq!(out, [0.75; 3]);
    }

    fn shell_with_level(level: f32) -> Shell<Level> {
        let s = shell();
        s.table()
            .params()
            .find("level")
            .unwrap()
            .set_normalized(level);
        s
    }

    fn shell() -> Shell<Level> {
        let plugin = Level::default();
        let (table, _) = ParamTable::for_plugin(plugin.params());
        let mut shell = Shell::new(plugin, Arc::new(table));
        assert!(shell.prepare(48_000.0, 16, true));
        shell
    }

    #[test]
    fn parameter_changes_are_sample_accurate() {
        let mut s = shell();
        let n = s.begin(8);
        assert_eq!(n, 8);
        s.input_mut(0).unwrap().fill(1.0);
        s.push_param(3, stable_hash("level"), 0.5);
        s.push_param(6, stable_hash("level"), 0.25);
        s.run(Transport::default());
        assert_eq!(s.output(0), &[1.0, 1.0, 1.0, 1.5, 1.5, 1.5, 1.25, 1.25]);
        // the block was timed once, as a whole, for the editor's CPU meter
        let load = s.table().process_load().stats();
        assert_eq!(load.blocks, 1);
        assert_eq!(load.audio.as_nanos(), 166_666, "8 frames at 48 kHz");
        assert!(load.longest_block > std::time::Duration::ZERO);
    }

    #[test]
    fn events_keep_their_times_across_segments() {
        let mut s = shell();
        s.begin(8);
        let note = EventKind::NoteOn {
            channel: 0,
            key: 1,
            velocity: 1.0,
            note_id: -1,
        };
        s.push_event(Event::new(1, note));
        s.push_event(Event::new(5, note));
        s.push_param(4, stable_hash("level"), 1.0);
        s.run(Transport::default());
        assert_eq!(
            s.output_events(),
            &[Event::new(1, note), Event::new(5, note)]
        );
    }

    #[test]
    fn events_queued_out_of_order_are_sorted_by_time() {
        let note = |key| EventKind::NoteOn {
            channel: 0,
            key,
            velocity: 1.0,
            note_id: -1,
        };
        let bend = |value| EventKind::PitchBend { channel: 0, value };
        // controllers first, then notes, as the VST3 wrapper queues them
        let mut s = shell();
        s.begin(16);
        s.push_event(Event::new(0, bend(0.1)));
        s.push_event(Event::new(12, bend(0.2)));
        s.push_event(Event::new(0, note(1)));
        s.push_event(Event::new(0, note(2)));
        s.push_event(Event::new(5, note(3)));
        s.push_param(8, stable_hash("level"), 1.0);
        s.run(Transport::default());
        assert_eq!(
            s.output_events(),
            &[
                Event::new(0, bend(0.1)),
                Event::new(0, note(1)),
                Event::new(0, note(2)),
                Event::new(5, note(3)),
                Event::new(12, bend(0.2)),
            ],
            "on time, and in the order queued when at the same time"
        );

        // a full queue, too many to sort without some care: nothing is lost
        s.begin(16);
        for i in 0..MAX_EVENTS as u32 {
            s.push_event(Event::new(15 - i % 16, note((i % 128) as u8)));
        }
        let (events, order) = (s.events.capacity(), s.event_order.capacity());
        s.run(Transport::default());
        assert_eq!(s.output_events().len(), MAX_EVENTS);
        assert!(s.output_events().is_sorted_by_key(|e| e.time));
        assert_eq!(s.events.capacity(), events, "no reallocation");
        assert_eq!(s.event_order.capacity(), order, "no reallocation");
    }

    /// A MIDI effect: transposes notes up an octave.
    #[derive(Default)]
    struct Octave;

    impl Plugin for Octave {
        const INFO: PluginInfo = PluginInfo {
            name: "Octave",
            vendor: "t",
            id: "t.octave",
            ..PluginInfo::midi_effect()
        };
        type Params = ichos_params::NoParams;
        fn params(&self) -> Arc<ichos_params::NoParams> {
            Arc::default()
        }
        fn process(
            &mut self,
            buffer: &mut Buffer<'_, '_>,
            ctx: &mut ProcessContext<'_>,
        ) -> ProcessStatus {
            assert_eq!(buffer.channel_count(), 0, "no audio");
            for e in ctx.events {
                let kind = match e.kind {
                    EventKind::NoteOn {
                        channel,
                        key,
                        velocity,
                        note_id,
                    } => EventKind::NoteOn {
                        channel,
                        key: key + 12,
                        velocity,
                        note_id,
                    },
                    other => other,
                };
                ctx.output_events.push(Event::new(e.time, kind));
            }
            ProcessStatus::Normal
        }
    }

    #[test]
    fn midi_effects_have_no_audio_and_pass_events_through_when_bypassed() {
        let plugin = Octave;
        let (table, _) = ParamTable::for_plugin(plugin.params());
        let mut s = Shell::new(plugin, Arc::new(table));
        assert!(s.prepare(48_000.0, 64, true));
        let note = |key| EventKind::NoteOn {
            channel: 0,
            key,
            velocity: 1.0,
            note_id: -1,
        };
        let bend = EventKind::PitchBend {
            channel: 0,
            value: 0.5,
        };
        let run = |s: &mut Shell<Octave>| {
            s.begin(32);
            s.push_event(Event::new(3, note(60)));
            s.push_event(Event::new(9, bend));
            s.run(Transport::default());
            s.output_events().to_vec()
        };
        assert_eq!(run(&mut s), [Event::new(3, note(72)), Event::new(9, bend)]);
        assert!(s.output(0).is_empty());
        s.table()
            .params()
            .find(crate::BYPASS_ID)
            .unwrap()
            .set_normalized(1.0);
        assert_eq!(
            run(&mut s),
            [Event::new(3, note(60)), Event::new(9, bend)],
            "untouched"
        );
    }

    #[test]
    fn mapped_controllers_become_sample_accurate_parameter_changes() {
        let mut s = shell();
        let level = stable_hash("level");
        s.table().midi_map().map(crate::CcMapping::new(0, 7, level));
        s.begin(6);
        let cc = |cc, value| EventKind::ControlChange {
            channel: 0,
            cc,
            value,
        };
        s.push_event(Event::new(2, cc(7, 0.5)));
        s.push_event(Event::new(3, cc(8, 0.5)));
        s.run(Transport::default());
        assert_eq!(s.output(0), &[0.0, 0.0, 0.5, 0.5, 0.5, 0.5]);
        assert_eq!(
            s.output_events(),
            &[Event::new(3, cc(8, 0.5))],
            "mapped CCs are consumed"
        );
        assert_eq!(s.midi_param_changes(), &[(2, level, 0.5)]);

        // learning: the next controller is linked and applied at once
        s.table().midi_map().learn(level);
        s.begin(2);
        assert!(s.midi_param_changes().is_empty());
        s.push_event(Event::new(0, cc(21, 1.0)));
        s.run(Transport::default());
        assert_eq!(s.output(0), &[1.0, 1.0]);
        assert_eq!(
            s.table().midi_map().mappings_for(level),
            [crate::CcMapping::new(0, 21, level)]
        );
    }

    #[test]
    fn bypass_passes_input_and_panics_are_contained() {
        let mut s = shell();
        s.table()
            .by_hash(stable_hash(crate::BYPASS_ID))
            .unwrap()
            .set_normalized(1.0);
        s.begin(4);
        s.input_mut(0).unwrap().fill(0.3);
        s.push_param(0, stable_hash("level"), 1.0);
        s.run(Transport::default());
        assert_eq!(s.output(0), &[0.3; 4]);

        s.table()
            .by_hash(stable_hash(crate::BYPASS_ID))
            .unwrap()
            .set_normalized(0.0);
        s.plugin().panic_now = true;
        let hook = std::panic::take_hook();
        std::panic::set_hook(Box::new(|_| {}));
        s.begin(4);
        s.input_mut(0).unwrap().fill(0.3);
        s.run(Transport::default());
        std::panic::set_hook(hook);
        assert!(s.failed());
        assert_eq!(s.output(0), &[0.0; 4]);
    }

    /// An effect that delays by five samples, says so, and halves the level.
    #[derive(Default)]
    struct Late {
        held: [f32; 5],
    }

    impl Plugin for Late {
        const INFO: PluginInfo = PluginInfo {
            name: "Late",
            vendor: "t",
            id: "t.late",
            input_channels: 1,
            output_channels: 1,
            ..PluginInfo::effect()
        };
        type Params = ichos_params::NoParams;
        fn params(&self) -> Arc<ichos_params::NoParams> {
            Arc::default()
        }
        fn latency_samples(&self) -> u32 {
            5
        }
        fn process(
            &mut self,
            buffer: &mut Buffer<'_, '_>,
            _: &mut ProcessContext<'_>,
        ) -> ProcessStatus {
            for x in buffer.channel_mut(0) {
                self.held.rotate_left(1);
                let out = std::mem::replace(&mut self.held[4], *x);
                *x = out * 0.5;
            }
            ProcessStatus::Sleep
        }
    }

    #[test]
    fn bypass_is_as_late_as_the_plugin() {
        let plugin = Late::default();
        let (table, _) = ParamTable::for_plugin(plugin.params());
        let mut s = Shell::new(plugin, Arc::new(table));
        assert!(s.prepare(48_000.0, 8, true));
        // 1, 2, 3... in blocks of 4 and 8, switching bypass on at the start
        // of the third block and off partway through the fourth
        let bypass = stable_hash(crate::BYPASS_ID);
        let (mut next, mut out) = (0.0, Vec::new());
        for (block, frames) in [4, 8, 4, 8].into_iter().enumerate() {
            s.begin(frames);
            for x in s.input_mut(0).unwrap() {
                next += 1.0;
                *x = next;
            }
            match block {
                2 => _ = s.push_param(0, bypass, 1.0),
                3 => _ = s.push_param(3, bypass, 0.0),
                _ => {}
            }
            let status = s.run(Transport::default());
            if block == 2 {
                assert_eq!(status, ProcessStatus::Normal, "sound still to come");
            }
            out.extend_from_slice(s.output(0));
        }
        let halves: Vec<f32> = (0..12).map(|i| (i as f32 - 4.0).max(0.0) * 0.5).collect();
        assert_eq!(out[..12], halves);
        // sample n comes out at n + 5 with no jump in time, at full level
        assert_eq!(out[12..19], [8.0, 9.0, 10.0, 11.0, 12.0, 13.0, 14.0]);

        // a reset forgets what was held
        s.reset();
        s.table().by_hash(bypass).unwrap().set_normalized(1.0);
        s.begin(8);
        s.input_mut(0).unwrap().fill(1.0);
        s.run(Transport::default());
        assert_eq!(s.output(0), &[0.0, 0.0, 0.0, 0.0, 0.0, 1.0, 1.0, 1.0]);

        // and hosts in double precision get the same
        s.reset();
        s.begin_f64(8);
        s.write_input(0, &[1.0f64; 8]);
        s.run(Transport::default());
        let mut wide = [9.0f64; 8];
        s.read_output(0, &mut wide);
        assert_eq!(wide, [0.0, 0.0, 0.0, 0.0, 0.0, 1.0, 1.0, 1.0]);
    }

    /// Mono in, stereo out, with a little latency.
    #[derive(Default)]
    struct Widen;

    impl Plugin for Widen {
        const INFO: PluginInfo = PluginInfo {
            name: "Widen",
            vendor: "t",
            id: "t.widen",
            input_channels: 1,
            output_channels: 2,
            ..PluginInfo::effect()
        };
        const DOUBLE_PRECISION: bool = true;
        type Params = ichos_params::NoParams;
        fn params(&self) -> Arc<ichos_params::NoParams> {
            Arc::default()
        }
        fn latency_samples(&self) -> u32 {
            2
        }
        fn process(&mut self, _: &mut Buffer<'_, '_>, _: &mut ProcessContext<'_>) -> ProcessStatus {
            ProcessStatus::Normal
        }
    }

    #[test]
    fn bypass_plays_a_mono_input_on_both_sides() {
        let plugin = Widen;
        let (table, _) = ParamTable::for_plugin(plugin.params());
        let mut s = Shell::new(plugin, Arc::new(table));
        assert!(s.prepare(48_000.0, 4, true));
        let bypass = s.table().by_hash(stable_hash(crate::BYPASS_ID)).unwrap();
        bypass.set_normalized(1.0);
        s.begin(4);
        s.input_mut(0)
            .unwrap()
            .copy_from_slice(&[1.0, 2.0, 3.0, 4.0]);
        s.run(Transport::default());
        assert_eq!(s.output(0), &[0.0, 0.0, 1.0, 2.0]);
        assert_eq!(s.output(1), s.output(0));

        s.reset();
        s.begin_f64(4);
        s.write_input(0, &[1.0f64, 2.0, 3.0, 4.0]);
        s.run(Transport::default());
        for side in 0..2 {
            let mut out = [9.0f64; 4];
            s.read_output(side, &mut out);
            assert_eq!(out, [0.0, 0.0, 1.0, 2.0], "side {side}");
        }

        // not bypassed, the right side is the plugin's to fill
        s.table()
            .by_hash(stable_hash(crate::BYPASS_ID))
            .unwrap()
            .set_normalized(0.0);
        s.begin(4);
        s.input_mut(0).unwrap().fill(1.0);
        s.run(Transport::default());
        assert_eq!(s.output(1), &[0.0; 4]);
    }

    /// Its latency is its parameter's.
    struct Adjustable(Arc<LevelParams>);

    impl Default for Adjustable {
        fn default() -> Self {
            Self(Level::default().params)
        }
    }

    impl Plugin for Adjustable {
        const INFO: PluginInfo = Level::INFO;
        type Params = LevelParams;
        fn params(&self) -> Arc<LevelParams> {
            self.0.clone()
        }
        fn latency_samples(&self) -> u32 {
            (self.0.level.value() * 100.0) as u32
        }
        fn process(&mut self, _: &mut Buffer<'_, '_>, _: &mut ProcessContext<'_>) -> ProcessStatus {
            ProcessStatus::Normal
        }
    }

    #[test]
    fn a_new_latency_is_noticed_once() {
        let plugin = Adjustable::default();
        let (table, _) = ParamTable::for_plugin(plugin.params());
        let mut s = Shell::new(plugin, Arc::new(table));
        assert!(s.prepare(48_000.0, 4, true));
        let timing = s.timing().clone();
        let mut block = |level: Option<f32>| {
            s.begin(4);
            if let Some(level) = level {
                s.push_param(2, stable_hash("level"), level);
            }
            s.run(Transport::default());
            s.latency_moved()
        };
        assert!(!block(None));
        assert!(block(Some(0.5)));
        assert_eq!((timing.latency(), timing.prepared_latency()), (50, 0));
        assert!(!block(None), "said once");
        assert!(block(Some(0.0)), "going back is a change too");
        assert!(block(Some(0.25)));
        assert!(s.prepare(48_000.0, 4, true));
        assert!(!s.latency_moved());
        assert_eq!((timing.latency(), timing.prepared_latency()), (25, 25));
    }

    #[test]
    fn oversized_blocks_are_clamped_and_nan_is_removed() {
        let mut s = shell();
        assert_eq!(s.begin(1000), 16);
        s.plugin().notes = 98;
        s.push_event(Event::new(
            0,
            EventKind::ProgramChange {
                channel: 0,
                program: 0,
            },
        ));
        s.run(Transport::default());
        assert!(s.output(0).iter().all(|x| x.is_finite()));
        let _ = <LevelParams as Params>::list;
    }
}
