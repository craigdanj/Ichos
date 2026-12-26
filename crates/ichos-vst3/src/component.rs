use crate::ids::IdMap;
use crate::main_thread::MainThread;
use crate::util::{SendPtr, copy_wstr, read_wstr};
use crate::view::View;
use ichos_core::preset::PresetEntry;
use ichos_core::wrapper::{
    ParamTable, Shell, Timing, WrapperParams, host_presets, load_state, report_crashes, save_state,
};
use ichos_core::{
    ChannelLayout, Editor, Event, EventKind, ParamEdit, Plugin, PluginState, QueuedHost, Tail,
    Transport,
};
use std::ffi::{CStr, c_char, c_void};
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use vst3::Steinberg::Vst::*;
use vst3::Steinberg::*;
use vst3::{Class, ComPtr, ComRef, ComWrapper};

const MAX_STATE: usize = 16 * 1024 * 1024;

/// Everything an instance shares between its COM faces, its view and threads.
pub(crate) struct Shared<P: Plugin> {
    pub table: Arc<ParamTable>,
    pub ids: IdMap,
    pub shell: Mutex<Shell<P>>,
    /// The shell's latency and tail, readable while it's busy.
    timing: Arc<Timing>,
    /// The latency changed and the host hasn't been told.
    latency_news: AtomicBool,
    main_thread: MainThread,
    pub editor: Mutex<Option<Box<dyn Editor>>>,
    /// The plugin's own saved state ([`Plugin::state`]).
    pub state: Option<Arc<dyn PluginState>>,
    pub gui_host: Arc<QueuedHost>,
    pub handler: Mutex<Option<SendPtr<ComPtr<IComponentHandler>>>>,
    /// Set while the host is drawing the editor via a run-loop timer (Linux).
    pub has_timer: AtomicBool,
    /// Factory then user presets, as the program list. Read again when the
    /// editor saves or deletes a user preset.
    pub presets: Mutex<Vec<PresetEntry>>,
    /// The current program: selected through the program-change parameter,
    /// or the preset the editor loaded.
    pub program: Mutex<usize>,
    /// The [`ichos_core::PresetSync`] change last seen.
    pub program_seen: Mutex<u64>,
    setup: Mutex<(f64, usize, bool)>,
    _params: Arc<WrapperParams<P::Params>>,
}

impl<P: Plugin> Shared<P> {
    /// Factory then user presets, as the program list.
    pub fn presets(&self) -> std::sync::MutexGuard<'_, Vec<PresetEntry>> {
        self.presets.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Has the host read the latency again, if it changed. Main thread only.
    fn tell_latency(&self) {
        if !self.latency_news.swap(false, Ordering::Relaxed) {
            return;
        }
        // not held while calling the host, which may call straight back
        let handler = self
            .handler
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .as_ref()
            .map(|h| h.0.clone());
        if let Some(handler) = handler {
            unsafe { handler.restartComponent(RestartFlags_::kLatencyChanged as int32) };
        }
    }

    /// Sends queued GUI edits to the host, and follows the editor's preset
    /// changes in the program list. Main thread only.
    pub fn flush_gui_edits(&self) {
        // not held while calling the host, which may call straight back
        let handler = self
            .handler
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .as_ref()
            .map(|h| h.0.clone());
        self.sync_programs(handler.as_ref());
        self.tell_latency();
        let Some(handler) = handler.as_ref() else {
            self.gui_host.drain(|_| {});
            return;
        };
        self.gui_host.drain(|edit| {
            let id_of = |hash| self.table.index_of(hash).and_then(|i| self.ids.id_of(i));
            unsafe {
                match edit {
                    ParamEdit::Begin(h) => {
                        if let Some(id) = id_of(h) {
                            handler.beginEdit(id);
                        }
                    }
                    ParamEdit::Set(h, v) => {
                        if let (Some(id), Some(p)) = (id_of(h), self.table.by_hash(h)) {
                            handler.performEdit(id, p.host_of(v) as f64);
                        }
                    }
                    ParamEdit::End(h) => {
                        if let Some(id) = id_of(h) {
                            handler.endEdit(id);
                        }
                    }
                }
            }
        });
    }
}

pub(crate) struct Component<P: Plugin> {
    pub shared: Arc<Shared<P>>,
}

impl<P: Plugin> Class for Component<P> {
    type Interfaces = (
        IComponent,
        IAudioProcessor,
        IProcessContextRequirements,
        IEditController,
        IMidiMapping,
        INoteExpressionController,
        INoteExpressionPhysicalUIMapping,
        IUnitInfo,
    );
}

impl<P: Plugin> Component<P> {
    pub fn new() -> Self {
        report_crashes(P::INFO, "VST3");
        let mut plugin = P::default();
        let (table, params) = ParamTable::for_plugin(plugin.params());
        let table = Arc::new(table);
        let presets = host_presets::<P>();
        let ids = IdMap::new(&table, P::INFO.wants_midi, !presets.is_empty());
        let editor = plugin.editor();
        let state = plugin.state();
        let shared = Arc::new_cyclic(|weak: &std::sync::Weak<Shared<P>>| {
            let main_thread = MainThread::new({
                let weak = weak.clone();
                move || {
                    if let Some(shared) = weak.upgrade() {
                        shared.tell_latency();
                    }
                }
            });
            let weak = weak.clone();
            let mut gui_host = QueuedHost::new(move || {
                // On macOS and Windows the editor runs on the main thread, so
                // edits can go to the host straight away. On Linux the window
                // has its own thread; a run-loop timer flushes instead.
                if cfg!(not(target_os = "linux")) {
                    if let Some(shared) = weak.upgrade() {
                        shared.flush_gui_edits();
                    }
                }
            });
            if P::INFO.wants_midi {
                gui_host = gui_host.with_midi_map(table.midi_map().clone());
            }
            gui_host = gui_host
                .with_presets(table.preset_sync().clone())
                .with_process_load(table.process_load().clone());
            let gui_host = Arc::new(gui_host);
            let shell = Shell::new(plugin, table.clone());
            Shared {
                table: table.clone(),
                ids,
                timing: shell.timing().clone(),
                shell: Mutex::new(shell),
                latency_news: AtomicBool::new(false),
                main_thread,
                editor: Mutex::new(editor),
                state,
                gui_host,
                handler: Mutex::new(None),
                has_timer: AtomicBool::new(false),
                presets: Mutex::new(presets),
                program: Mutex::new(0),
                program_seen: Mutex::new(0),
                setup: Mutex::new((44_100.0, 1024, true)),
                _params: params,
            }
        });
        Self { shared }
    }

    fn bus_count(media: MediaType, dir: BusDirection) -> i32 {
        let i = P::INFO;
        let input = dir == BusDirections_::kInput as BusDirection;
        if media == MediaTypes_::kAudio as MediaType {
            if input {
                (i.input_channels > 0) as i32 + (i.sidechain_channels > 0) as i32
            } else {
                (i.output_channels > 0) as i32
            }
        } else if media == MediaTypes_::kEvent as MediaType {
            if input {
                i.wants_midi as i32
            } else {
                i.produces_midi as i32
            }
        } else {
            0
        }
    }

    /// `(channels, is_aux)` of an audio bus.
    fn audio_bus(input: bool, index: i32) -> Option<(u32, bool)> {
        let i = P::INFO;
        if input {
            match index {
                0 if i.input_channels > 0 => Some((i.input_channels, false)),
                0 | 1
                    if i.sidechain_channels > 0
                        && index
                            == Self::bus_count(
                                MediaTypes_::kAudio as MediaType,
                                BusDirections_::kInput as BusDirection,
                            ) - 1 =>
                {
                    Some((i.sidechain_channels, true))
                }
                _ => None,
            }
        } else {
            (index == 0 && i.output_channels > 0).then_some((i.output_channels, false))
        }
    }

    /// The plugin's layout for an audio bus: the main buses use
    /// `PluginInfo`'s layouts, the sidechain goes by its channel count.
    fn layout(input: bool, index: i32) -> Option<ChannelLayout> {
        let (channels, aux) = Self::audio_bus(input, index)?;
        let i = P::INFO;
        Some(match (input, aux) {
            (_, true) => ChannelLayout::Auto.resolve(channels),
            (true, false) => i.input_layout(),
            (false, false) => i.output_layout(),
        })
    }

    fn arrangement(input: bool, index: i32) -> Option<SpeakerArrangement> {
        let (channels, _) = Self::audio_bus(input, index)?;
        Some(Self::layout(input, index)?.vst3_arrangement(channels))
    }

    /// Whether the host's arrangement for a bus is one the plugin takes.
    /// A bus whose layout the plugin named needs those exact speakers, so
    /// channels aren't misrouted; other buses only need the channel count,
    /// as before layouts existed.
    fn accepts(input: bool, index: i32, arr: SpeakerArrangement) -> bool {
        let Some((channels, aux)) = Self::audio_bus(input, index) else {
            return false;
        };
        let i = P::INFO;
        let named = match (input, aux) {
            (true, false) if i.input_layout != ChannelLayout::Auto => i.input_layout(),
            (false, false) if i.output_layout != ChannelLayout::Auto => i.output_layout(),
            _ => return arr.count_ones() == channels,
        };
        match named {
            ChannelLayout::Discrete(_) => arr.count_ones() == channels,
            // hosts send kMono or a lone centre speaker for mono
            ChannelLayout::Mono => arr == SpeakerArr::kMono || arr == 1 << 2,
            named => arr == named.vst3_arrangement(channels),
        }
    }

    fn param_value(&self, id: ParamID) -> Option<f64> {
        let index = self.shared.ids.index_of(id)?;
        self.shared
            .table
            .get(index)
            .map(|p| p.host_of(p.normalized()) as f64)
    }
}

fn guard<R>(default: R, f: impl FnOnce() -> R) -> R {
    catch_unwind(AssertUnwindSafe(f)).unwrap_or(default)
}

unsafe fn read_stream(stream: *mut IBStream) -> Option<Vec<u8>> {
    let stream = unsafe { ComRef::from_raw(stream) }?;
    let mut data = Vec::new();
    let mut chunk = [0u8; 4096];
    loop {
        let mut read = 0;
        let result =
            unsafe { stream.read(chunk.as_mut_ptr().cast(), chunk.len() as i32, &mut read) };
        if result != kResultOk || read <= 0 {
            break;
        }
        data.extend_from_slice(&chunk[..read as usize]);
        if data.len() > MAX_STATE {
            return None;
        }
    }
    Some(data)
}

impl<P: Plugin> IPluginBaseTrait for Component<P> {
    unsafe fn initialize(&self, _context: *mut FUnknown) -> tresult {
        kResultOk
    }

    unsafe fn terminate(&self) -> tresult {
        kResultOk
    }
}

impl<P: Plugin> IComponentTrait for Component<P> {
    unsafe fn getControllerClassId(&self, _class_id: *mut TUID) -> tresult {
        kNotImplemented // single component: this object is also the controller
    }

    unsafe fn setIoMode(&self, _mode: IoMode) -> tresult {
        kResultOk
    }

    unsafe fn getBusCount(&self, media: MediaType, dir: BusDirection) -> int32 {
        Self::bus_count(media, dir)
    }

    unsafe fn getBusInfo(
        &self,
        media: MediaType,
        dir: BusDirection,
        index: int32,
        bus: *mut BusInfo,
    ) -> tresult {
        if bus.is_null() || index < 0 || index >= Self::bus_count(media, dir) {
            return kInvalidArgument;
        }
        let bus = unsafe { &mut *bus };
        let input = dir == BusDirections_::kInput as BusDirection;
        bus.mediaType = media;
        bus.direction = dir;
        if media == MediaTypes_::kAudio as MediaType {
            let Some((channels, aux)) = Self::audio_bus(input, index) else {
                return kInvalidArgument;
            };
            bus.channelCount = channels as i32;
            copy_wstr(
                match (input, aux) {
                    (true, false) => "Input",
                    (true, true) => "Sidechain",
                    _ => "Output",
                },
                &mut bus.name,
            );
            bus.busType = if aux {
                BusTypes_::kAux
            } else {
                BusTypes_::kMain
            } as BusType;
            bus.flags = if aux {
                0
            } else {
                BusInfo_::BusFlags_::kDefaultActive as uint32
            };
        } else {
            bus.channelCount = 16;
            copy_wstr(if input { "MIDI In" } else { "MIDI Out" }, &mut bus.name);
            bus.busType = BusTypes_::kMain as BusType;
            bus.flags = BusInfo_::BusFlags_::kDefaultActive as uint32;
        }
        kResultOk
    }

    unsafe fn getRoutingInfo(&self, _in: *mut RoutingInfo, _out: *mut RoutingInfo) -> tresult {
        kNotImplemented
    }

    unsafe fn activateBus(
        &self,
        media: MediaType,
        dir: BusDirection,
        index: int32,
        _state: TBool,
    ) -> tresult {
        if index >= 0 && index < Self::bus_count(media, dir) {
            kResultOk
        } else {
            kInvalidArgument
        }
    }

    unsafe fn setActive(&self, state: TBool) -> tresult {
        guard(kResultFalse, || {
            if state == 0 {
                return kResultOk;
            }
            let (rate, max, realtime) =
                *self.shared.setup.lock().unwrap_or_else(|e| e.into_inner());
            let mut shell = self.shared.shell.lock().unwrap_or_else(|e| e.into_inner());
            if shell.prepare(rate, max, realtime) {
                kResultOk
            } else {
                kResultFalse
            }
        })
    }

    unsafe fn setState(&self, state: *mut IBStream) -> tresult {
        let Some(data) = (unsafe { read_stream(state) }) else {
            return kResultFalse;
        };
        guard(kResultFalse, || {
            if load_state(&self.shared.table, self.shared.state.as_deref(), &data) {
                kResultOk
            } else {
                kResultFalse
            }
        })
    }

    unsafe fn getState(&self, state: *mut IBStream) -> tresult {
        let Some(stream) = (unsafe { ComRef::from_raw(state) }) else {
            return kInvalidArgument;
        };
        let data = guard(Vec::new(), || {
            save_state(&self.shared.table, self.shared.state.as_deref())
        });
        let mut bytes = &data[..];
        while !bytes.is_empty() {
            let mut written = 0;
            let result = unsafe {
                stream.write(
                    bytes.as_ptr() as *mut c_void,
                    bytes.len() as i32,
                    &mut written,
                )
            };
            if result != kResultOk || written <= 0 {
                return kResultFalse;
            }
            bytes = &bytes[(written as usize).min(bytes.len())..];
        }
        kResultOk
    }
}

impl<P: Plugin> IAudioProcessorTrait for Component<P> {
    unsafe fn setBusArrangements(
        &self,
        inputs: *mut SpeakerArrangement,
        num_ins: int32,
        outputs: *mut SpeakerArrangement,
        num_outs: int32,
    ) -> tresult {
        let wanted_ins = Self::bus_count(
            MediaTypes_::kAudio as MediaType,
            BusDirections_::kInput as BusDirection,
        );
        let wanted_outs = Self::bus_count(
            MediaTypes_::kAudio as MediaType,
            BusDirections_::kOutput as BusDirection,
        );
        if num_ins != wanted_ins || num_outs != wanted_outs {
            return kResultFalse;
        }
        let ok = |ptr: *mut SpeakerArrangement, n: i32, input: bool| {
            (0..n).all(|i| {
                let arr = unsafe { *ptr.add(i as usize) };
                Self::accepts(input, i, arr)
            })
        };
        if (num_ins == 0 || ok(inputs, num_ins, true))
            && (num_outs == 0 || ok(outputs, num_outs, false))
        {
            kResultTrue
        } else {
            kResultFalse
        }
    }

    unsafe fn getBusArrangement(
        &self,
        dir: BusDirection,
        index: int32,
        arr: *mut SpeakerArrangement,
    ) -> tresult {
        let input = dir == BusDirections_::kInput as BusDirection;
        match (Self::arrangement(input, index), arr.is_null()) {
            (Some(a), false) => {
                unsafe { *arr = a };
                kResultOk
            }
            _ => kInvalidArgument,
        }
    }

    unsafe fn canProcessSampleSize(&self, size: int32) -> tresult {
        // 64-bit: as is for plugins with `DOUBLE_PRECISION`, others through f32
        if size == SymbolicSampleSizes_::kSample32 as int32
            || size == SymbolicSampleSizes_::kSample64 as int32
        {
            kResultOk
        } else {
            kResultFalse
        }
    }

    unsafe fn getLatencySamples(&self) -> uint32 {
        self.shared.timing.latency()
    }

    unsafe fn setupProcessing(&self, setup: *mut ProcessSetup) -> tresult {
        if setup.is_null() {
            return kInvalidArgument;
        }
        let setup = unsafe { &*setup };
        if unsafe { self.canProcessSampleSize(setup.symbolicSampleSize) } != kResultOk {
            return kResultFalse;
        }
        *self.shared.setup.lock().unwrap_or_else(|e| e.into_inner()) = (
            setup.sampleRate,
            setup.maxSamplesPerBlock.max(1) as usize,
            setup.processMode != ProcessModes_::kOffline as int32,
        );
        kResultOk
    }

    unsafe fn setProcessing(&self, state: TBool) -> tresult {
        if state != 0 {
            if let Ok(mut shell) = self.shared.shell.try_lock() {
                shell.reset();
            }
        }
        kResultOk
    }

    unsafe fn process(&self, data: *mut ProcessData) -> tresult {
        if data.is_null() {
            return kInvalidArgument;
        }
        let data = unsafe { &mut *data };
        guard(kResultFalse, || unsafe { self.process_block(data) })
    }

    unsafe fn getTailSamples(&self) -> uint32 {
        match self.shared.timing.tail() {
            Tail::None => 0,
            Tail::Samples(n) => n,
            Tail::Infinite => u32::MAX, // kInfiniteTail
        }
    }
}

impl<P: Plugin> Component<P> {
    unsafe fn process_block(&self, data: &mut ProcessData) -> tresult {
        let Ok(mut shell) = self.shared.shell.try_lock() else {
            unsafe { silence(data) };
            return kResultOk;
        };
        let double = data.symbolicSampleSize == SymbolicSampleSizes_::kSample64 as int32;
        if !double && data.symbolicSampleSize != SymbolicSampleSizes_::kSample32 as int32 {
            return kResultFalse;
        }
        let host_frames = data.numSamples.max(0) as usize;
        let frames = if double {
            shell.begin_f64(host_frames)
        } else {
            shell.begin(host_frames)
        };
        let ids = &self.shared.ids;

        // Parameter changes, including the hidden MIDI controller ones.
        if let Some(changes) = unsafe { ComRef::from_raw(data.inputParameterChanges) } {
            for q in 0..unsafe { changes.getParameterCount() } {
                let Some(queue) = (unsafe { ComRef::from_raw(changes.getParameterData(q)) }) else {
                    continue;
                };
                let id = unsafe { queue.getParameterId() };
                for p in 0..unsafe { queue.getPointCount() } {
                    let (mut offset, mut value) = (0, 0.0);
                    if unsafe { queue.getPoint(p, &mut offset, &mut value) } != kResultOk {
                        continue;
                    }
                    let time = offset.max(0) as u32;
                    if let Some((channel, controller)) = ids.midi_of(id) {
                        let value = value.clamp(0.0, 1.0) as f32;
                        let kind = match controller {
                            128 => EventKind::ChannelPressure {
                                channel,
                                pressure: value,
                            },
                            129 => EventKind::PitchBend {
                                channel,
                                value: value * 2.0 - 1.0,
                            },
                            cc => EventKind::ControlChange { channel, cc, value },
                        };
                        shell.push_event(Event::new(time, kind));
                    } else if let Some(param) =
                        ids.index_of(id).and_then(|i| self.shared.table.get(i))
                    {
                        shell.push_param(
                            time,
                            param.hash(),
                            param.normalized_of_host(value as f32),
                        );
                    }
                }
            }
        }

        // Note events. MIDI controller events were queued above; the shell
        // sorts them all by time.
        if let Some(events) = unsafe { ComRef::from_raw(data.inputEvents) } {
            for i in 0..unsafe { events.getEventCount() } {
                let mut e: vst3::Steinberg::Vst::Event = unsafe { std::mem::zeroed() };
                if unsafe { events.getEvent(i, &mut e) } != kResultOk {
                    continue;
                }
                let time = e.sampleOffset.max(0) as u32;
                let kind = unsafe {
                    match e.r#type as u32 {
                        t if t == Event_::EventTypes_::kNoteOnEvent as u32 => {
                            let n = e.__field0.noteOn;
                            let (channel, key) =
                                (n.channel.clamp(0, 15) as u8, n.pitch.clamp(0, 127) as u8);
                            if n.velocity <= 0.0 {
                                Some(EventKind::NoteOff {
                                    channel,
                                    key,
                                    velocity: 0.5,
                                    note_id: n.noteId,
                                })
                            } else {
                                Some(EventKind::NoteOn {
                                    channel,
                                    key,
                                    velocity: n.velocity.min(1.0),
                                    note_id: n.noteId,
                                })
                            }
                        }
                        t if t == Event_::EventTypes_::kNoteOffEvent as u32 => {
                            let n = e.__field0.noteOff;
                            Some(EventKind::NoteOff {
                                channel: n.channel.clamp(0, 15) as u8,
                                key: n.pitch.clamp(0, 127) as u8,
                                velocity: n.velocity.clamp(0.0, 1.0),
                                note_id: n.noteId,
                            })
                        }
                        t if t == Event_::EventTypes_::kNoteExpressionValueEvent as u32
                            && P::INFO.note_expressions =>
                        {
                            let n = e.__field0.noteExpressionValue;
                            crate::expression::from_type_id(n.typeId).map(|expression| {
                                EventKind::NoteExpression {
                                    note_id: n.noteId,
                                    channel: -1,
                                    key: -1,
                                    expression,
                                    value: crate::expression::to_plain(expression, n.value),
                                }
                            })
                        }
                        t if t == Event_::EventTypes_::kPolyPressureEvent as u32 => {
                            let n = e.__field0.polyPressure;
                            Some(EventKind::PolyPressure {
                                channel: n.channel.clamp(0, 15) as u8,
                                key: n.pitch.clamp(0, 127) as u8,
                                pressure: n.pressure.clamp(0.0, 1.0),
                            })
                        }
                        _ => None,
                    }
                };
                if let Some(kind) = kind {
                    shell.push_event(Event::new(time, kind));
                }
            }
        }

        // Audio in.
        let ins = unsafe { buses(data.inputs, data.numInputs) };
        let mut bus = 0;
        if P::INFO.input_channels > 0 {
            if let Some(b) = ins.get(bus) {
                for c in 0..b.numChannels.max(0) as usize {
                    match unsafe { channel(b, c, frames, double) } {
                        Some(Channel::F32(src)) => shell.write_input(c, src),
                        Some(Channel::F64(src)) => shell.write_input(c, src),
                        None => {}
                    }
                }
            }
            bus += 1;
        }
        if P::INFO.sidechain_channels > 0 {
            if let Some(b) = ins.get(bus) {
                for c in 0..b.numChannels.max(0) as usize {
                    match unsafe { channel(b, c, frames, double) } {
                        Some(Channel::F32(src)) => shell.write_sidechain(c, src),
                        Some(Channel::F64(src)) => shell.write_sidechain(c, src),
                        None => {}
                    }
                }
            }
        }

        let transport = unsafe { transport(data.processContext) };
        shell.set_realtime(data.processMode != ProcessModes_::kOffline as int32);
        shell.run(transport);
        if shell.latency_moved() {
            self.shared.latency_news.store(true, Ordering::Relaxed);
            self.shared.main_thread.wake();
        }

        // Audio out.
        let outs = unsafe { buses_mut(data.outputs, data.numOutputs) };
        for (index, b) in outs.iter_mut().enumerate() {
            b.silenceFlags = 0;
            let channels = b.numChannels.max(0) as usize;
            for c in 0..channels {
                // only the main bus carries output; `read_output` silences the rest
                let c_out = if index == 0 { c } else { usize::MAX };
                let silent = if double {
                    let table = unsafe { b.__field0.channelBuffers64 };
                    let ptr = if table.is_null() {
                        std::ptr::null_mut()
                    } else {
                        unsafe { *table.add(c) }
                    };
                    (!ptr.is_null()).then(|| {
                        let dst = unsafe { std::slice::from_raw_parts_mut(ptr, host_frames) };
                        shell.read_output(c_out, dst);
                        dst.iter().all(|&x| x == 0.0)
                    })
                } else {
                    let table = unsafe { b.__field0.channelBuffers32 };
                    let ptr = if table.is_null() {
                        std::ptr::null_mut()
                    } else {
                        unsafe { *table.add(c) }
                    };
                    (!ptr.is_null()).then(|| {
                        let dst = unsafe { std::slice::from_raw_parts_mut(ptr, host_frames) };
                        shell.read_output(c_out, dst);
                        dst.iter().all(|&x| x == 0.0)
                    })
                };
                // tell the host which channels are silent, so it can skip work downstream
                if c < 64 && silent == Some(true) {
                    b.silenceFlags |= 1 << c;
                }
            }
        }

        // Parameters moved by mapped MIDI controllers, so the host records them.
        if let Some(changes) = unsafe { ComRef::from_raw(data.outputParameterChanges) } {
            for &(time, hash, normalized) in shell.midi_param_changes() {
                let table = &self.shared.table;
                let id = table.index_of(hash).and_then(|i| ids.id_of(i));
                let (Some(id), Some(param)) = (id, table.by_hash(hash)) else {
                    continue;
                };
                let value = param.host_of(normalized) as f64;
                let mut index = 0;
                let queue = unsafe { changes.addParameterData(&id, &mut index) };
                if let Some(queue) = unsafe { ComRef::from_raw(queue) } {
                    let mut point = 0;
                    unsafe { queue.addPoint(time as int32, value, &mut point) };
                }
            }
        }

        // MIDI out.
        if P::INFO.produces_midi {
            if let Some(list) = unsafe { ComRef::from_raw(data.outputEvents) } {
                for e in shell.output_events() {
                    if let Some(mut out) = to_vst_event(e) {
                        unsafe { list.addEvent(&mut out) };
                    }
                }
            }
        }
        kResultOk
    }
}

fn to_vst_event(e: &Event) -> Option<vst3::Steinberg::Vst::Event> {
    let mut out: vst3::Steinberg::Vst::Event = unsafe { std::mem::zeroed() };
    out.sampleOffset = e.time as i32;
    match e.kind {
        EventKind::NoteOn {
            channel,
            key,
            velocity,
            note_id,
        } => {
            out.r#type = Event_::EventTypes_::kNoteOnEvent as u16;
            out.__field0.noteOn = NoteOnEvent {
                channel: channel as i16,
                pitch: key as i16,
                tuning: 0.0,
                velocity,
                length: 0,
                noteId: note_id,
            };
        }
        EventKind::NoteOff {
            channel,
            key,
            velocity,
            note_id,
        } => {
            out.r#type = Event_::EventTypes_::kNoteOffEvent as u16;
            out.__field0.noteOff = NoteOffEvent {
                channel: channel as i16,
                pitch: key as i16,
                velocity,
                noteId: note_id,
                tuning: 0.0,
            };
        }
        EventKind::PolyPressure {
            channel,
            key,
            pressure,
        } => {
            out.r#type = Event_::EventTypes_::kPolyPressureEvent as u16;
            out.__field0.polyPressure = PolyPressureEvent {
                channel: channel as i16,
                pitch: key as i16,
                pressure,
                noteId: -1,
            };
        }
        EventKind::NoteExpression {
            note_id,
            expression,
            value,
            ..
        } => {
            let type_id = crate::expression::to_type_id(expression)?;
            out.r#type = Event_::EventTypes_::kNoteExpressionValueEvent as u16;
            out.__field0.noteExpressionValue = NoteExpressionValueEvent {
                typeId: type_id,
                noteId: note_id,
                value: crate::expression::to_normalized(expression, value),
            };
        }
        other => {
            let (bytes, _) = other.to_midi();
            let (number, v1, v2) = match other {
                EventKind::ControlChange { .. } => (bytes[1], bytes[2], 0),
                EventKind::ChannelPressure { .. } => {
                    (ControllerNumbers_::kAfterTouch as u8, bytes[1], 0)
                }
                EventKind::PitchBend { .. } => {
                    (ControllerNumbers_::kPitchBend as u8, bytes[1], bytes[2])
                }
                EventKind::ProgramChange { .. } => (130, bytes[1], 0), // kCtrlProgramChange
                _ => return None,
            };
            out.r#type = Event_::EventTypes_::kLegacyMIDICCOutEvent as u16;
            out.__field0.midiCCOut = LegacyMIDICCOutEvent {
                controlNumber: number,
                channel: (bytes[0] & 0x0F) as i8,
                value: v1 as i8,
                value2: v2 as i8,
            };
        }
    }
    Some(out)
}

unsafe fn buses<'a>(ptr: *mut AudioBusBuffers, n: i32) -> &'a [AudioBusBuffers] {
    if ptr.is_null() || n <= 0 {
        &[]
    } else {
        unsafe { std::slice::from_raw_parts(ptr, n as usize) }
    }
}

unsafe fn buses_mut<'a>(ptr: *mut AudioBusBuffers, n: i32) -> &'a mut [AudioBusBuffers] {
    if ptr.is_null() || n <= 0 {
        &mut []
    } else {
        unsafe { std::slice::from_raw_parts_mut(ptr, n as usize) }
    }
}

/// One host channel in whichever precision the host runs.
enum Channel<'a> {
    F32(&'a [f32]),
    F64(&'a [f64]),
}

/// A read-only view of one host channel, dropped before outputs are written.
unsafe fn channel(
    bus: &AudioBusBuffers,
    index: usize,
    frames: usize,
    double: bool,
) -> Option<Channel<'_>> {
    if index >= bus.numChannels.max(0) as usize {
        return None;
    }
    if double {
        let table = unsafe { bus.__field0.channelBuffers64 };
        let ptr = if table.is_null() {
            std::ptr::null_mut()
        } else {
            unsafe { *table.add(index) }
        };
        (!ptr.is_null()).then(|| Channel::F64(unsafe { std::slice::from_raw_parts(ptr, frames) }))
    } else {
        let table = unsafe { bus.__field0.channelBuffers32 };
        let ptr = if table.is_null() {
            std::ptr::null_mut()
        } else {
            unsafe { *table.add(index) }
        };
        (!ptr.is_null()).then(|| Channel::F32(unsafe { std::slice::from_raw_parts(ptr, frames) }))
    }
}

unsafe fn silence(data: &mut ProcessData) {
    let frames = data.numSamples.max(0) as usize;
    let double = data.symbolicSampleSize == SymbolicSampleSizes_::kSample64 as int32;
    for b in unsafe { buses_mut(data.outputs, data.numOutputs) } {
        for c in 0..b.numChannels.max(0) as usize {
            if double {
                let table = unsafe { b.__field0.channelBuffers64 };
                if !table.is_null() && !unsafe { *table.add(c) }.is_null() {
                    unsafe { std::slice::from_raw_parts_mut(*table.add(c), frames) }.fill(0.0);
                }
            } else {
                let table = unsafe { b.__field0.channelBuffers32 };
                if !table.is_null() && !unsafe { *table.add(c) }.is_null() {
                    unsafe { std::slice::from_raw_parts_mut(*table.add(c), frames) }.fill(0.0);
                }
            }
        }
        b.silenceFlags = u64::MAX;
    }
}

unsafe fn transport(ctx: *mut ProcessContext) -> Transport {
    if ctx.is_null() {
        return Transport::default();
    }
    let c = unsafe { &*ctx };
    // the SDK's enums are signed on Windows and unsigned elsewhere
    let has = |flag: ProcessContext_::StatesAndFlags| c.state & flag as uint32 != 0;
    use ProcessContext_::StatesAndFlags_::*;
    Transport {
        playing: has(kPlaying),
        recording: has(kRecording),
        tempo: has(kTempoValid).then_some(c.tempo),
        time_signature: has(kTimeSigValid)
            .then_some((c.timeSigNumerator as u16, c.timeSigDenominator as u16)),
        position_samples: Some(c.projectTimeSamples),
        position_beats: has(kProjectTimeMusicValid).then_some(c.projectTimeMusic),
        bar_start_beats: has(kBarPositionValid).then_some(c.barPositionMusic),
    }
}

impl<P: Plugin> IProcessContextRequirementsTrait for Component<P> {
    unsafe fn getProcessContextRequirements(&self) -> uint32 {
        use IProcessContextRequirements_::Flags_::*;
        (kNeedTempo
            | kNeedTimeSignature
            | kNeedTransportState
            | kNeedProjectTimeMusic
            | kNeedBarPositionMusic) as uint32
    }
}

impl<P: Plugin> IEditControllerTrait for Component<P> {
    unsafe fn setComponentState(&self, _state: *mut IBStream) -> tresult {
        kResultOk // same object: the component state is already applied
    }

    unsafe fn setState(&self, _state: *mut IBStream) -> tresult {
        kResultOk
    }

    unsafe fn getState(&self, _state: *mut IBStream) -> tresult {
        kResultOk
    }

    unsafe fn getParameterCount(&self) -> int32 {
        self.shared.ids.count() as int32
    }

    unsafe fn getParameterInfo(&self, index: int32, info: *mut ParameterInfo) -> tresult {
        if info.is_null() || index < 0 {
            return kInvalidArgument;
        }
        let info = unsafe { &mut *info };
        let ids = &self.shared.ids;
        let index = index as usize;
        use ParameterInfo_::ParameterFlags_::*;
        if let Some(param) = self.shared.table.get(index) {
            info.id = ids.id_of(index).unwrap_or(0);
            copy_wstr(param.name(), &mut info.title);
            copy_wstr(param.name(), &mut info.shortTitle);
            copy_wstr(param.unit().trim(), &mut info.units);
            info.stepCount = param.step_count().unwrap_or(0) as i32;
            info.defaultNormalizedValue = param.host_of(param.default_normalized()) as f64;
            info.unitId = 0;
            info.flags = kCanAutomate as i32;
            if self.shared.table.is_bypass(param.hash()) {
                info.flags |= kIsBypass as i32;
            }
            kResultOk
        } else if let (Some(id), true) = (ids.program_id(), index == ids.visible()) {
            info.id = id;
            copy_wstr("Program", &mut info.title);
            copy_wstr("Program", &mut info.shortTitle);
            copy_wstr("", &mut info.units);
            info.stepCount = self.shared.presets().len().saturating_sub(1) as i32;
            info.defaultNormalizedValue = 0.0;
            info.unitId = kRootUnitId;
            info.flags = (kIsProgramChange | kIsList) as i32;
            kResultOk
        } else if index < ids.count() {
            let n = index - ids.hidden_start();
            let id = ids.hidden_id(n);
            info.id = id;
            let (channel, controller) = ids.midi_of(id).unwrap_or((0, 0));
            let name = match controller {
                128 => format!("Channel Pressure {}", channel + 1),
                129 => format!("Pitch Bend {}", channel + 1),
                cc => format!("CC {cc} {}", channel + 1),
            };
            copy_wstr(&name, &mut info.title);
            copy_wstr(&name, &mut info.shortTitle);
            copy_wstr("", &mut info.units);
            info.stepCount = 0;
            info.defaultNormalizedValue = if controller == 129 { 0.5 } else { 0.0 };
            info.unitId = 0;
            info.flags = (kIsHidden | kIsReadOnly) as i32;
            kResultOk
        } else {
            kInvalidArgument
        }
    }

    unsafe fn getParamStringByValue(
        &self,
        id: ParamID,
        value: ParamValue,
        string: *mut String128,
    ) -> tresult {
        if string.is_null() {
            return kInvalidArgument;
        }
        let text = match self
            .shared
            .ids
            .index_of(id)
            .and_then(|i| self.shared.table.get(i))
        {
            Some(p) => format!(
                "{}{}",
                p.format_normalized(p.normalized_of_host(value as f32)),
                p.unit()
            ),
            None if self.shared.ids.program_id() == Some(id) => {
                let index = self.program_of(value);
                match self.shared.presets().get(index) {
                    Some(entry) => entry.preset.name.clone(),
                    None => return kInvalidArgument,
                }
            }
            None if self.shared.ids.midi_of(id).is_some() => format!("{:.0}", value * 127.0),
            None => return kInvalidArgument,
        };
        copy_wstr(&text, unsafe { &mut *string });
        kResultOk
    }

    unsafe fn getParamValueByString(
        &self,
        id: ParamID,
        string: *mut TChar,
        value: *mut ParamValue,
    ) -> tresult {
        let (Some(text), false) = (unsafe { read_wstr(string) }, value.is_null()) else {
            return kInvalidArgument;
        };
        let parsed = match self
            .shared
            .ids
            .index_of(id)
            .and_then(|i| self.shared.table.get(i))
        {
            Some(p) => p.parse(&text).map(|n| p.host_of(n) as f64),
            None if self.shared.ids.program_id() == Some(id) => {
                let index = self
                    .shared
                    .presets()
                    .iter()
                    .position(|e| e.preset.name == text.trim());
                index.map(|i| self.program_value(i))
            }
            // the hidden MIDI controllers read as 0..127, like `getParamStringByValue` writes them
            None if self.shared.ids.midi_of(id).is_some() => text
                .trim()
                .parse::<f64>()
                .ok()
                .map(|v| (v / 127.0).clamp(0.0, 1.0)),
            None => None,
        };
        match parsed {
            Some(n) => {
                unsafe { *value = n };
                kResultOk
            }
            None => kResultFalse,
        }
    }

    unsafe fn normalizedParamToPlain(&self, id: ParamID, value: ParamValue) -> ParamValue {
        match self
            .shared
            .ids
            .index_of(id)
            .and_then(|i| self.shared.table.get(i))
        {
            Some(p) => match p.step_count() {
                Some(steps) => (value * steps as f64).round(),
                None => value,
            },
            None if self.shared.ids.program_id() == Some(id) => self.program_of(value) as f64,
            None => value,
        }
    }

    unsafe fn plainParamToNormalized(&self, id: ParamID, plain: ParamValue) -> ParamValue {
        match self
            .shared
            .ids
            .index_of(id)
            .and_then(|i| self.shared.table.get(i))
        {
            Some(p) => match p.step_count() {
                Some(steps) if steps > 0 => (plain / steps as f64).clamp(0.0, 1.0),
                _ => plain.clamp(0.0, 1.0),
            },
            None if self.shared.ids.program_id() == Some(id) => {
                let last = self.shared.presets().len().saturating_sub(1);
                self.program_value((plain.max(0.0).round() as usize).min(last))
            }
            None => plain,
        }
    }

    unsafe fn getParamNormalized(&self, id: ParamID) -> ParamValue {
        if self.shared.ids.program_id() == Some(id) {
            let current = *self
                .shared
                .program
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            return self.program_value(current);
        }
        self.param_value(id).unwrap_or(0.0)
    }

    unsafe fn setParamNormalized(&self, id: ParamID, value: ParamValue) -> tresult {
        match self
            .shared
            .ids
            .index_of(id)
            .and_then(|i| self.shared.table.get(i))
        {
            Some(p) => {
                p.set_normalized(p.normalized_of_host(value as f32));
                if !MainThread::WAKES {
                    guard((), || self.shared.tell_latency());
                }
                kResultOk
            }
            None if self.shared.ids.program_id() == Some(id) => {
                guard(kResultFalse, || self.select_program(value))
            }
            None if self.shared.ids.midi_of(id).is_some() => kResultOk,
            None => kInvalidArgument,
        }
    }

    unsafe fn setComponentHandler(&self, handler: *mut IComponentHandler) -> tresult {
        let handler = unsafe { ComRef::from_raw(handler) }.map(|h| SendPtr(h.to_com_ptr()));
        *self
            .shared
            .handler
            .lock()
            .unwrap_or_else(|e| e.into_inner()) = handler;
        kResultOk
    }

    unsafe fn createView(&self, name: FIDString) -> *mut IPlugView {
        if name.is_null() || unsafe { CStr::from_ptr(name as *const c_char) } != c"editor" {
            return std::ptr::null_mut();
        }
        if !self.shared.editor.lock().is_ok_and(|e| e.is_some()) {
            return std::ptr::null_mut();
        }
        ComWrapper::new(View::new(self.shared.clone()))
            .to_com_ptr::<IPlugView>()
            .map_or(std::ptr::null_mut(), |v| v.into_raw())
    }
}

impl<P: Plugin> IMidiMappingTrait for Component<P> {
    unsafe fn getMidiControllerAssignment(
        &self,
        bus: int32,
        channel: int16,
        controller: CtrlNumber,
        id: *mut ParamID,
    ) -> tresult {
        if bus != 0
            || id.is_null()
            || !(0..16).contains(&channel)
            || !(0..130).contains(&controller)
        {
            return kResultFalse;
        }
        match self.shared.ids.midi_id(channel as u8, controller as u8) {
            Some(param) => {
                unsafe { *id = param };
                kResultTrue
            }
            None => kResultFalse,
        }
    }
}

#[cfg(test)]
mod layout_tests {
    use super::*;
    use ichos_core::{Buffer, PluginInfo, ProcessContext, ProcessStatus, Speaker};
    use ichos_params::NoParams;

    #[derive(Default)]
    struct Bed;
    impl Plugin for Bed {
        const INFO: PluginInfo = PluginInfo {
            name: "Bed",
            id: "dev.ichos.test.bed",
            sidechain_channels: 2,
            ..PluginInfo::effect()
        }
        .with_layouts(ChannelLayout::Surround51, ChannelLayout::Atmos714);
        type Params = NoParams;
        fn params(&self) -> Arc<NoParams> {
            Arc::new(NoParams)
        }
        fn process(&mut self, _: &mut Buffer<'_, '_>, _: &mut ProcessContext<'_>) -> ProcessStatus {
            ProcessStatus::Normal
        }
    }

    #[test]
    fn surround_buses_report_their_speakers() {
        type C = Component<Bed>;
        assert_eq!(C::arrangement(true, 0), Some(SpeakerArr::k51));
        assert_eq!(C::arrangement(false, 0), Some(SpeakerArr::k71_4));
        // the sidechain is plain stereo
        assert_eq!(C::arrangement(true, 1), Some(SpeakerArr::kStereo));
        assert!(C::accepts(false, 0, SpeakerArr::k71_4));
        // twelve channels, but not 7.1.4: refused, so the host asks again
        assert!(!C::accepts(false, 0, (1 << 12) - 1));
        assert!(!C::accepts(true, 0, SpeakerArr::k51 & !(1 << 3) | 1 << 8));
        assert!(C::accepts(true, 1, SpeakerArr::kStereo));
        assert_eq!(
            Bed::INFO.output_layout().index_of(Speaker::TopRearRight),
            Some(11)
        );
    }
}
