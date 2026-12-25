//! Drives the VST3 wrapper through its COM interfaces the way a host does.

#![allow(
    unsafe_code,
    non_snake_case,
    clippy::missing_safety_doc,
    clippy::unnecessary_cast
)]

use ichos_core::{
    Buffer, Event, EventKind, Plugin, PluginInfo, PluginState, ProcessContext, ProcessStatus,
};
use ichos_params::{FloatParam, FloatRange, IntParam, Param, Params};
use std::cell::RefCell;
use std::ffi::{CStr, c_void};
use std::sync::Arc;
use vst3::Steinberg::Vst::*;
use vst3::Steinberg::*;
use vst3::{Class, ComPtr, ComWrapper};

// ---------- the plugin under test ----------

#[derive(ichos_derive::Params)]
#[params(crate = "ichos_params")]
struct TestParams {
    level: FloatParam,
    mode: IntParam,
}

/// The right channel's last sample in an offline render.
const OFFLINE: f32 = 0.125;

/// Writes `level` to the output, adds 1.0 on samples with a note-on, and
/// echoes CC events out as MIDI.
struct Probe {
    params: Arc<TestParams>,
}

impl Default for Probe {
    fn default() -> Self {
        Self {
            params: Arc::new(TestParams {
                level: FloatParam::new(
                    "level",
                    "Level",
                    0.0,
                    FloatRange::Linear { min: 0.0, max: 1.0 },
                )
                .with_unit(" x"),
                mode: IntParam::new("mode", "Mode", 1, 0..=4),
            }),
        }
    }
}

impl Plugin for Probe {
    const INFO: PluginInfo = PluginInfo {
        name: "Probe",
        vendor: "Ichos",
        id: "dev.ichos.test.probe",
        output_channels: 2,
        produces_midi: true,
        note_expressions: true,
        ..PluginInfo::instrument()
    };
    type Params = TestParams;
    fn params(&self) -> Arc<TestParams> {
        self.params.clone()
    }
    fn state(&mut self) -> Option<Arc<dyn PluginState>> {
        Some(Arc::new(Label(std::sync::Mutex::new(b"init".to_vec()))))
    }
    fn process(
        &mut self,
        buffer: &mut Buffer<'_, '_>,
        ctx: &mut ProcessContext<'_>,
    ) -> ProcessStatus {
        let level = self.params.level.value();
        for c in buffer.channels_mut() {
            c.fill(level);
        }
        if !ctx.realtime {
            *buffer.channel_mut(1).last_mut().unwrap() = OFFLINE;
        }
        for e in ctx.events {
            match e.kind {
                EventKind::NoteOn { .. } => buffer.channel_mut(0)[e.time as usize] += 1.0,
                EventKind::ControlChange { .. }
                | EventKind::PitchBend { .. }
                | EventKind::NoteExpression { .. } => {
                    ctx.output_events.push(*e);
                }
                _ => {}
            }
        }
        ProcessStatus::Normal
    }
}

/// Custom state: a label saved alongside the parameters.
struct Label(std::sync::Mutex<Vec<u8>>);
impl PluginState for Label {
    fn save(&self) -> Vec<u8> {
        self.0.lock().unwrap().clone()
    }
    fn load(&self, data: &[u8]) -> bool {
        *self.0.lock().unwrap() = data.to_vec();
        data == b"init"
    }
}

ichos_vst3::export_vst3!(Probe);

// ---------- host-side helpers ----------

struct Stream(RefCell<(Vec<u8>, usize)>);
impl Class for Stream {
    type Interfaces = (IBStream,);
}
impl IBStreamTrait for Stream {
    unsafe fn read(&self, buffer: *mut c_void, n: int32, read: *mut int32) -> tresult {
        let mut s = self.0.borrow_mut();
        let (data, pos) = &mut *s;
        let count = (n.max(0) as usize).min(data.len() - *pos).min(7); // small reads, like a picky host
        unsafe { std::ptr::copy_nonoverlapping(data[*pos..].as_ptr(), buffer as *mut u8, count) };
        *pos += count;
        if !read.is_null() {
            unsafe { *read = count as i32 };
        }
        kResultOk
    }
    unsafe fn write(&self, buffer: *mut c_void, n: int32, written: *mut int32) -> tresult {
        let bytes = unsafe { std::slice::from_raw_parts(buffer as *const u8, n.max(0) as usize) };
        self.0.borrow_mut().0.extend_from_slice(bytes);
        if !written.is_null() {
            unsafe { *written = n };
        }
        kResultOk
    }
    unsafe fn seek(&self, _: int64, _: int32, _: *mut int64) -> tresult {
        kNotImplemented
    }
    unsafe fn tell(&self, _: *mut int64) -> tresult {
        kNotImplemented
    }
}

struct Events(RefCell<Vec<vst3::Steinberg::Vst::Event>>);
impl Class for Events {
    type Interfaces = (IEventList,);
}
impl IEventListTrait for Events {
    unsafe fn getEventCount(&self) -> int32 {
        self.0.borrow().len() as i32
    }
    unsafe fn getEvent(&self, index: int32, e: *mut vst3::Steinberg::Vst::Event) -> tresult {
        match self.0.borrow().get(index as usize) {
            Some(ev) => {
                unsafe { *e = *ev };
                kResultOk
            }
            None => kInvalidArgument,
        }
    }
    unsafe fn addEvent(&self, e: *mut vst3::Steinberg::Vst::Event) -> tresult {
        self.0.borrow_mut().push(unsafe { *e });
        kResultOk
    }
}

struct Queue(ParamID, Vec<(i32, f64)>);
impl Class for Queue {
    type Interfaces = (IParamValueQueue,);
}
impl IParamValueQueueTrait for Queue {
    unsafe fn getParameterId(&self) -> ParamID {
        self.0
    }
    unsafe fn getPointCount(&self) -> int32 {
        self.1.len() as i32
    }
    unsafe fn getPoint(&self, i: int32, offset: *mut int32, value: *mut ParamValue) -> tresult {
        let (o, v) = self.1[i as usize];
        unsafe {
            *offset = o;
            *value = v;
        }
        kResultOk
    }
    unsafe fn addPoint(&self, _: int32, _: ParamValue, _: *mut int32) -> tresult {
        kNotImplemented
    }
}

struct Changes(Vec<ComPtr<IParamValueQueue>>);
impl Class for Changes {
    type Interfaces = (IParameterChanges,);
}
impl IParameterChangesTrait for Changes {
    unsafe fn getParameterCount(&self) -> int32 {
        self.0.len() as i32
    }
    unsafe fn getParameterData(&self, i: int32) -> *mut IParamValueQueue {
        self.0
            .get(i as usize)
            .map_or(std::ptr::null_mut(), |q| q.as_ptr())
    }
    unsafe fn addParameterData(&self, _: *const ParamID, _: *mut int32) -> *mut IParamValueQueue {
        std::ptr::null_mut()
    }
}

fn changes(points: Vec<(ParamID, Vec<(i32, f64)>)>) -> ComPtr<IParameterChanges> {
    let queues = points
        .into_iter()
        .map(|(id, p)| {
            ComWrapper::new(Queue(id, p))
                .to_com_ptr::<IParamValueQueue>()
                .unwrap()
        })
        .collect();
    ComWrapper::new(Changes(queues)).to_com_ptr().unwrap()
}

fn wide(s: &[u16]) -> String {
    String::from_utf16_lossy(&s[..s.iter().position(|c| *c == 0).unwrap_or(s.len())])
}

fn cstr(s: &[std::ffi::c_char]) -> String {
    unsafe { CStr::from_ptr(s.as_ptr()) }
        .to_string_lossy()
        .into_owned()
}

// ---------- the test ----------

#[test]
fn behaves_like_a_vst3_plugin() {
    unsafe {
        let factory = ComPtr::from_raw(GetPluginFactory()).expect("factory");
        assert_eq!(factory.countClasses(), 1);

        let factory2 = factory.cast::<IPluginFactory2>().expect("IPluginFactory2");
        let mut info2: PClassInfo2 = std::mem::zeroed();
        assert_eq!(factory2.getClassInfo2(0, &mut info2), kResultOk);
        assert_eq!(cstr(&info2.subCategories), "Instrument|Synth");
        assert_eq!(cstr(&info2.name), "Probe");
        assert_eq!(cstr(&info2.category), "Audio Module Class");

        let mut obj = std::ptr::null_mut();
        let cid = info2.cid;
        assert_eq!(
            factory.createInstance(cid.as_ptr(), IComponent_iid.as_ptr() as FIDString, &mut obj),
            kResultOk
        );
        let component = ComPtr::<IComponent>::from_raw(obj as *mut IComponent).unwrap();
        assert_eq!(component.initialize(std::ptr::null_mut()), kResultOk);
        let processor = component
            .cast::<IAudioProcessor>()
            .expect("IAudioProcessor");
        let controller = component
            .cast::<IEditController>()
            .expect("single component controller");
        let mapping = component.cast::<IMidiMapping>().expect("IMidiMapping");

        // Buses: one stereo output, one event input and one event output.
        assert_eq!(
            component.getBusCount(MediaTypes_::kAudio as i32, BusDirections_::kInput as i32),
            0
        );
        assert_eq!(
            component.getBusCount(MediaTypes_::kAudio as i32, BusDirections_::kOutput as i32),
            1
        );
        assert_eq!(
            component.getBusCount(MediaTypes_::kEvent as i32, BusDirections_::kInput as i32),
            1
        );
        assert_eq!(
            component.getBusCount(MediaTypes_::kEvent as i32, BusDirections_::kOutput as i32),
            1
        );
        let mut stereo = SpeakerArr::kStereo;
        assert_eq!(
            processor.setBusArrangements(std::ptr::null_mut(), 0, &mut stereo, 1),
            kResultTrue
        );
        let mut mono = SpeakerArr::kMono;
        assert_eq!(
            processor.setBusArrangements(std::ptr::null_mut(), 0, &mut mono, 1),
            kResultFalse
        );

        // Parameters: level, mode, bypass, then 2080 hidden MIDI controllers.
        assert_eq!(controller.getParameterCount(), 3 + 2080);
        let mut infos = Vec::new();
        for i in 0..3 {
            let mut info: ParameterInfo = std::mem::zeroed();
            assert_eq!(controller.getParameterInfo(i, &mut info), kResultOk);
            infos.push(info);
        }
        assert_eq!(wide(&infos[0].title), "Level");
        assert_eq!(infos[1].stepCount, 4);
        assert_ne!(
            infos[2].flags & ParameterInfo_::ParameterFlags_::kIsBypass as i32,
            0
        );
        assert!(infos.iter().all(|i| i.id < 0x8000_0000));
        let (level_id, mode_id) = (infos[0].id, infos[1].id);
        let mut text: String128 = [0; 128];
        assert_eq!(
            controller.getParamStringByValue(level_id, 0.25, &mut text),
            kResultOk
        );
        assert_eq!(wide(&text), "0.25 x");
        assert_eq!(controller.normalizedParamToPlain(mode_id, 0.5), 2.0);
        // text a parameter shows reads back as its value (hosts let users type values)
        let mut all_ids: Vec<ParamID> = infos.iter().map(|i| i.id).collect();
        let mut midi: ParameterInfo = std::mem::zeroed();
        assert_eq!(controller.getParameterInfo(3, &mut midi), kResultOk);
        all_ids.push(midi.id);
        for id in all_ids {
            for v in [0.0, 1.0] {
                assert_eq!(
                    controller.getParamStringByValue(id, v, &mut text),
                    kResultOk
                );
                let mut back = -1.0;
                assert_eq!(
                    controller.getParamValueByString(id, text.as_mut_ptr(), &mut back),
                    kResultOk,
                    "id {id}: {:?} doesn't read back",
                    wide(&text)
                );
                assert!(
                    (back - v).abs() < 1e-6,
                    "id {id}: {v} -> {:?} -> {back}",
                    wide(&text)
                );
            }
        }

        let expressions = component
            .cast::<INoteExpressionController>()
            .expect("INoteExpressionController");
        assert_eq!(expressions.getNoteExpressionCount(0, 0), 6);
        let mut x: NoteExpressionTypeInfo = std::mem::zeroed();
        assert_eq!(
            expressions.getNoteExpressionInfo(0, 0, 2, &mut x),
            kResultOk
        );
        assert_eq!(wide(&x.title), "Tuning");
        assert_eq!(x.valueDesc.defaultValue, 0.5);
        assert_eq!(
            expressions.getNoteExpressionStringByValue(0, 0, x.typeId, 0.75, &mut text),
            kResultOk
        );
        assert_eq!(wide(&text), "+60.00");

        let mut cc7 = 0;
        assert_eq!(
            mapping.getMidiControllerAssignment(0, 0, 7, &mut cc7),
            kResultTrue
        );

        // Activate and process.
        let mut setup = ProcessSetup {
            processMode: ProcessModes_::kRealtime as i32,
            symbolicSampleSize: SymbolicSampleSizes_::kSample32 as i32,
            maxSamplesPerBlock: 64,
            sampleRate: 48_000.0,
        };
        assert_eq!(processor.setupProcessing(&mut setup), kResultOk);
        assert_eq!(component.setActive(1), kResultOk);
        assert_eq!(processor.setProcessing(1), kResultOk);

        let (mut left, mut right) = (vec![9.0f32; 16], vec![9.0f32; 16]);
        let mut channel_ptrs = [left.as_mut_ptr(), right.as_mut_ptr()];
        let mut out_bus: AudioBusBuffers = std::mem::zeroed();
        out_bus.numChannels = 2;
        out_bus.__field0.channelBuffers32 = channel_ptrs.as_mut_ptr();

        let mut note: vst3::Steinberg::Vst::Event = std::mem::zeroed();
        note.sampleOffset = 5;
        note.r#type = Event_::EventTypes_::kNoteOnEvent as u16;
        note.__field0.noteOn = NoteOnEvent {
            channel: 0,
            pitch: 60,
            tuning: 0.0,
            velocity: 0.8,
            length: 0,
            noteId: 7,
        };
        let mut tuning: vst3::Steinberg::Vst::Event = std::mem::zeroed();
        tuning.sampleOffset = 10;
        tuning.r#type = Event_::EventTypes_::kNoteExpressionValueEvent as u16;
        tuning.__field0.noteExpressionValue = NoteExpressionValueEvent {
            typeId: NoteExpressionTypeIDs_::kTuningTypeID as u32,
            noteId: 7,
            value: 0.75,
        };
        let input_events = ComWrapper::new(Events(RefCell::new(vec![note, tuning])))
            .to_com_ptr::<IEventList>()
            .unwrap();
        let output_events = ComWrapper::new(Events(RefCell::new(Vec::new())));
        let output_events_ptr = output_events.to_com_ptr::<IEventList>().unwrap();
        let param_changes = changes(vec![(level_id, vec![(8, 0.5)]), (cc7, vec![(3, 1.0)])]);

        let mut data: ProcessData = std::mem::zeroed();
        data.processMode = ProcessModes_::kRealtime as i32;
        data.symbolicSampleSize = SymbolicSampleSizes_::kSample32 as i32;
        data.numSamples = 16;
        data.numOutputs = 1;
        data.outputs = &mut out_bus;
        data.inputEvents = input_events.as_ptr();
        data.outputEvents = output_events_ptr.as_ptr();
        data.inputParameterChanges = param_changes.as_ptr();
        assert_eq!(processor.process(&mut data), kResultOk);

        // Level changes to 0.5 exactly at sample 8; the note lands on sample 5.
        let mut expected = vec![0.0f32; 16];
        expected[8..].fill(0.5);
        let mut expected_left = expected.clone();
        expected_left[5] += 1.0;
        assert_eq!(left, expected_left);
        assert_eq!(right, expected);
        assert_eq!(out_bus.silenceFlags, 0, "sound on both channels");

        // Level back to 0: silent output, flagged per channel.
        let to_zero = changes(vec![(level_id, vec![(0, 0.0)])]);
        data.inputEvents = std::ptr::null_mut();
        data.inputParameterChanges = to_zero.as_ptr();
        out_bus.silenceFlags = 0;
        assert_eq!(processor.process(&mut data), kResultOk);
        assert!(left.iter().chain(&right).all(|&x| x == 0.0));
        assert_eq!(out_bus.silenceFlags, 0b11, "both channels flagged silent");

        // CC 7 came in as a parameter, reached the plugin as an event, and went
        // back out as a legacy MIDI CC event at the same time.
        let sent = output_events.0.borrow();
        assert_eq!(sent.len(), 2);
        assert_eq!(sent[0].sampleOffset, 3);
        assert_eq!(
            sent[0].r#type,
            Event_::EventTypes_::kLegacyMIDICCOutEvent as u16
        );
        let cc = sent[0].__field0.midiCCOut;
        assert_eq!((cc.controlNumber, cc.value), (7, 127));
        // The note expression reached the plugin as +60 semitones on note 7
        // and went back out unchanged.
        assert_eq!(sent[1].sampleOffset, 10);
        assert_eq!(
            sent[1].r#type,
            Event_::EventTypes_::kNoteExpressionValueEvent as u16
        );
        let x = sent[1].__field0.noteExpressionValue;
        assert_eq!((x.noteId, x.value), (7, 0.75));
        drop(sent);

        // A controller move and automation later in the block don't hold back
        // the note: it still lands on sample 5.
        let later = changes(vec![(level_id, vec![(8, 0.5)]), (cc7, vec![(12, 0.5)])]);
        data.inputEvents = input_events.as_ptr();
        data.inputParameterChanges = later.as_ptr();
        assert_eq!(processor.process(&mut data), kResultOk);
        assert_eq!(left, expected_left);
        data.inputEvents = std::ptr::null_mut();
        data.inputParameterChanges = to_zero.as_ptr();
        assert_eq!(processor.process(&mut data), kResultOk);

        // A host switches to an offline render between blocks.
        assert_eq!(processor.process(&mut data), kResultOk);
        assert_eq!(right[15], 0.0);
        data.processMode = ProcessModes_::kOffline as i32;
        assert_eq!(processor.process(&mut data), kResultOk);
        assert_eq!(right[15], OFFLINE);
        data.processMode = ProcessModes_::kRealtime as i32;
        assert_eq!(processor.process(&mut data), kResultOk);

        // State round trip through a stream that only reads 7 bytes at a time.
        assert_eq!(controller.setParamNormalized(mode_id, 0.75), kResultOk);
        let stream = ComWrapper::new(Stream(RefCell::new((Vec::new(), 0))));
        let stream_ptr = stream.to_com_ptr::<IBStream>().unwrap();
        assert_eq!(component.getState(stream_ptr.as_ptr()), kResultOk);
        {
            let saved = &stream.0.borrow().0;
            assert!(saved.starts_with(b"ICHS"));
            assert!(
                saved.ends_with(b"init"),
                "custom state is saved after the parameters"
            );
        }
        assert_eq!(controller.setParamNormalized(mode_id, 0.0), kResultOk);
        assert_eq!(component.setState(stream_ptr.as_ptr()), kResultOk);
        assert_eq!(controller.getParamNormalized(mode_id), 0.75);

        assert_eq!(processor.setProcessing(0), kResultOk);
        assert_eq!(component.setActive(0), kResultOk);
        assert_eq!(component.terminate(), kResultOk);
        let _ = Event::new(
            0,
            EventKind::ProgramChange {
                channel: 0,
                program: 0,
            },
        );
        let _ = <TestParams as Params>::list;
        let _: Option<&dyn Param> = None;
    }
}
