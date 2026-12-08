use super::ParamTable;
use crate::{
    Event, EventKind, EventOutput, MAX_CHANNELS, OwnedBuffer, Plugin, PluginKind, ProcessConfig,
    ProcessContext, ProcessStatus, Tail, Transport,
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
    side: OwnedBuffer,
    frames: usize,
    events: Vec<Event>,
    segment_events: Vec<Event>,
    params: Vec<ParamChange>,
    /// `(time, hash, normalized)` set by mapped MIDI controllers this block.
    midi_changes: Vec<(u32, u32, f32)>,
    output: EventOutput,
    segment_output: EventOutput,
    config: Option<ProcessConfig>,
    latency: u32,
    tail: Tail,
    failed: bool,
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
        Self {
            plugin,
            table,
            main: OwnedBuffer::new(0, 0),
            side: OwnedBuffer::new(0, 0),
            frames: 0,
            events: Vec::with_capacity(MAX_EVENTS),
            segment_events: Vec::with_capacity(MAX_EVENTS),
            params: Vec::with_capacity(MAX_PARAM_CHANGES),
            midi_changes: Vec::with_capacity(MAX_PARAM_CHANGES),
            output: EventOutput::with_capacity(MAX_EVENTS),
            segment_output: EventOutput::with_capacity(MAX_EVENTS),
            config: None,
            latency: 0,
            tail: Tail::None,
            failed: false,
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
        let ok = catch_unwind(AssertUnwindSafe(|| {
            let ok = self.plugin.prepare(&config);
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
        self.side = OwnedBuffer::new((P::INFO.sidechain_channels as usize).min(MAX_CHANNELS), max);
        self.latency = self.plugin.latency_samples();
        self.tail = self.plugin.tail();
        self.config = Some(config);
        true
    }

    pub fn config(&self) -> Option<ProcessConfig> {
        self.config
    }

    pub fn latency(&self) -> u32 {
        self.latency
    }

    pub fn tail(&self) -> Tail {
        self.tail
    }

    pub fn reset(&mut self) {
        if !self.failed {
            let plugin = &mut self.plugin;
            if catch_unwind(AssertUnwindSafe(|| plugin.reset())).is_err() {
                self.failed = true;
            }
        }
    }

    /// Starts a block of `frames` samples. Returns the frames the shell can
    /// take, which may be fewer if the host broke its maximum block size.
    pub fn begin(&mut self, frames: usize) -> usize {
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

    /// Queues an event. Host events arrive in time order; keep it.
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

    /// Processes the block. Real-time safe.
    pub fn run(&mut self, transport: Transport) -> ProcessStatus {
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
        let Self {
            plugin,
            main,
            segment_events,
            segment_output,
            failed,
            output,
            ..
        } = self;

        main.with_range(range, |buffer| {
            if *failed || bypassed {
                // Effects pass their input through; instruments go silent.
                if *failed || P::INFO.kind == PluginKind::Instrument {
                    buffer.clear();
                }
                return ProcessStatus::Sleep;
            }
            segment_output.clear();
            let mut context = ProcessContext {
                events: segment_events,
                output_events: segment_output,
                sidechain: &side[..side_count],
                transport: Transport {
                    position_samples: transport.position_samples.map(|p| p + offset as i64),
                    ..transport
                },
                sample_rate,
            };
            match catch_unwind(AssertUnwindSafe(|| plugin.process(buffer, &mut context))) {
                Ok(ProcessStatus::Error(_)) => {
                    buffer.clear();
                    ProcessStatus::Normal
                }
                Ok(status) => {
                    for e in segment_output.events() {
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

    fn sanitize(&mut self) {
        let frames = self.frames;
        for c in 0..self.main.channel_count() {
            for s in &mut self.main.channel_mut(c)[..frames] {
                if !s.is_finite() {
                    *s = 0.0;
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
    fn mapped_controllers_become_sample_accurate_parameter_changes() {
        let mut s = shell();
        let level = stable_hash("level");
        s.table().midi_map().map(crate::CcMapping::new(0, 7, level));
        s.begin(6);
        let cc = |cc, value| EventKind::ControlChange { channel: 0, cc, value };
        s.push_event(Event::new(2, cc(7, 0.5)));
        s.push_event(Event::new(3, cc(8, 0.5)));
        s.run(Transport::default());
        assert_eq!(s.output(0), &[0.0, 0.0, 0.5, 0.5, 0.5, 0.5]);
        assert_eq!(s.output_events(), &[Event::new(3, cc(8, 0.5))], "mapped CCs are consumed");
        assert_eq!(s.midi_param_changes(), &[(2, level, 0.5)]);

        // learning: the next controller is linked and applied at once
        s.table().midi_map().learn(level);
        s.begin(2);
        assert!(s.midi_param_changes().is_empty());
        s.push_event(Event::new(0, cc(21, 1.0)));
        s.run(Transport::default());
        assert_eq!(s.output(0), &[1.0, 1.0]);
        assert_eq!(s.table().midi_map().mappings_for(level), [crate::CcMapping::new(0, 21, level)]);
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
