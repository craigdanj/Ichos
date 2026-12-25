//! Hosting VST3 plugins.

#![allow(non_snake_case, clippy::unnecessary_cast)] // VST3 names; enum types differ by platform.

mod com;

use crate::{
    HostError, HostParam, HostedPlugin, ParamChange, PluginDescription, PluginFormat,
    ProcessBuffers, err,
};
use com::*;
use ichos_core::{EditorError, Event as IchosEvent, EventKind, ParentWindow, Transport};
use std::cell::RefCell;
use std::collections::HashMap;
use std::ffi::{CStr, c_char, c_void};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock, Weak};
use vst3::Steinberg::Vst::*;
use vst3::Steinberg::*;
use vst3::{ComPtr, ComWrapper};

/// A loaded `.vst3` module. Entry runs once per module, exit when the last
/// instance is gone.
struct Module {
    /// Released in `Drop`, before the exit function and before `lib` unloads.
    factory: Option<ComPtr<IPluginFactory>>,
    lib: libloading::Library,
    /// The `CFBundleRef` given to `bundleEntry`; held, and released after
    /// `bundleExit` and the unload (fields drop after `Drop::drop`).
    #[cfg(target_os = "macos")]
    _bundle: cf::Bundle,
}

/// The few CoreFoundation calls `bundleEntry` needs: plugins (VSTGUI ones
/// especially) find their resources through the bundle the host passes, and
/// crash opening their editor without it.
#[cfg(target_os = "macos")]
mod cf {
    use std::ffi::c_void;
    use std::os::unix::ffi::OsStrExt;
    use std::path::Path;

    #[link(name = "CoreFoundation", kind = "framework")]
    unsafe extern "C" {
        fn CFURLCreateFromFileSystemRepresentation(
            allocator: *const c_void,
            path: *const u8,
            length: isize,
            is_directory: u8,
        ) -> *const c_void;
        fn CFBundleCreate(allocator: *const c_void, url: *const c_void) -> *mut c_void;
        fn CFRelease(cf: *const c_void);
    }

    /// An owned `CFBundleRef` (null if the bundle couldn't be opened).
    pub(super) struct Bundle(pub(super) *mut c_void);

    impl Bundle {
        pub(super) fn open(path: &Path) -> Self {
            let bytes = path.as_os_str().as_bytes();
            unsafe {
                let url = CFURLCreateFromFileSystemRepresentation(
                    std::ptr::null(),
                    bytes.as_ptr(),
                    bytes.len() as isize,
                    1,
                );
                if url.is_null() {
                    return Bundle(std::ptr::null_mut());
                }
                let bundle = CFBundleCreate(std::ptr::null(), url);
                CFRelease(url);
                Bundle(bundle)
            }
        }
    }

    impl Drop for Bundle {
        fn drop(&mut self) {
            if !self.0.is_null() {
                unsafe { CFRelease(self.0) };
            }
        }
    }
}

impl Module {
    fn factory(&self) -> &ComPtr<IPluginFactory> {
        self.factory.as_ref().expect("factory lives until drop")
    }
}

// SAFETY: the factory is only used on the main thread; Arc just shares ownership.
unsafe impl Send for Module {}
unsafe impl Sync for Module {}

impl Drop for Module {
    fn drop(&mut self) {
        // Release the factory while the library's code is still loaded.
        self.factory = None;
        unsafe {
            #[cfg(target_os = "linux")]
            let exit = self
                .lib
                .get::<extern "system" fn() -> bool>(b"ModuleExit\0");
            #[cfg(target_os = "macos")]
            let exit = self
                .lib
                .get::<extern "system" fn() -> bool>(b"bundleExit\0");
            #[cfg(target_os = "windows")]
            let exit = self.lib.get::<extern "system" fn() -> bool>(b"ExitDll\0");
            if let Ok(exit) = exit {
                exit();
            }
        }
    }
}

fn binary_path(bundle: &Path) -> PathBuf {
    if bundle.is_file() {
        return bundle.to_path_buf(); // a single-file (legacy Windows) .vst3
    }
    let stem = bundle
        .file_stem()
        .unwrap_or_default()
        .to_string_lossy()
        .into_owned();
    if cfg!(target_os = "macos") {
        bundle.join("Contents/MacOS").join(stem)
    } else if cfg!(target_os = "windows") {
        bundle
            .join("Contents/x86_64-win")
            .join(format!("{stem}.vst3"))
    } else {
        let arch = if cfg!(target_arch = "aarch64") {
            "aarch64-linux"
        } else {
            "x86_64-linux"
        };
        bundle
            .join("Contents")
            .join(arch)
            .join(format!("{stem}.so"))
    }
}

fn open(path: &Path) -> Result<Arc<Module>, HostError> {
    static CACHE: OnceLock<Mutex<HashMap<PathBuf, Weak<Module>>>> = OnceLock::new();
    let mut cache = CACHE
        .get_or_init(Default::default)
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    if let Some(m) = cache.get(path).and_then(Weak::upgrade) {
        return Ok(m);
    }
    let binary = binary_path(path);
    let lib = unsafe { libloading::Library::new(&binary) }
        .map_err(|e| err(format!("{}: {e}", binary.display())))?;
    #[cfg(target_os = "macos")]
    let bundle = cf::Bundle::open(path);
    unsafe {
        // Linux plugins get their own dlopen handle, to find their bundle.
        #[cfg(target_os = "linux")]
        let (lib, entered) = {
            let raw = libloading::os::unix::Library::from(lib).into_raw();
            let lib = libloading::Library::from(libloading::os::unix::Library::from_raw(raw));
            let entered = lib
                .get::<extern "system" fn(*mut c_void) -> bool>(b"ModuleEntry\0")
                .map(|f| f(raw));
            (lib, entered)
        };
        #[cfg(target_os = "macos")]
        let entered = lib
            .get::<extern "system" fn(*mut c_void) -> bool>(b"bundleEntry\0")
            .map(|f| f(bundle.0));
        #[cfg(target_os = "windows")]
        let entered = lib
            .get::<extern "system" fn() -> bool>(b"InitDll\0")
            .map(|f| f());
        if matches!(entered, Ok(false)) {
            return Err(err(format!("{}: module entry failed", path.display())));
        }
        let get = lib
            .get::<extern "system" fn() -> *mut IPluginFactory>(b"GetPluginFactory\0")
            .map_err(|_| err(format!("{}: no GetPluginFactory", path.display())))?;
        let factory =
            ComPtr::from_raw(get()).ok_or_else(|| err("GetPluginFactory returned null"))?;
        let module = Arc::new(Module {
            factory: Some(factory),
            lib,
            #[cfg(target_os = "macos")]
            _bundle: bundle,
        });
        cache.insert(path.to_path_buf(), Arc::downgrade(&module));
        Ok(module)
    }
}

fn cstr(s: &[c_char]) -> String {
    unsafe { CStr::from_ptr(s.as_ptr()) }
        .to_string_lossy()
        .into_owned()
}

fn wstr(s: &[TChar]) -> String {
    let end = s.iter().position(|c| *c == 0).unwrap_or(s.len());
    String::from_utf16_lossy(&s[..end].iter().map(|c| *c as u16).collect::<Vec<_>>())
}

fn hex(cid: &TUID) -> String {
    cid.iter().map(|b| format!("{:02X}", *b as u8)).collect()
}

fn parse_hex(s: &str) -> Option<TUID> {
    let mut out = [0 as c_char; 16];
    for (i, o) in out.iter_mut().enumerate() {
        *o = u8::from_str_radix(s.get(i * 2..i * 2 + 2)?, 16).ok()? as c_char;
    }
    Some(out)
}

pub(crate) fn describe(path: &Path) -> Result<Vec<PluginDescription>, HostError> {
    let module = open(path)?;
    let f = module.factory();
    let mut factory_info: PFactoryInfo = unsafe { std::mem::zeroed() };
    unsafe { f.getFactoryInfo(&mut factory_info) };
    let f2 = f.cast::<IPluginFactory2>();
    let mut out = Vec::new();
    for i in 0..unsafe { f.countClasses() } {
        let mut info: PClassInfo = unsafe { std::mem::zeroed() };
        if unsafe { f.getClassInfo(i, &mut info) } != kResultOk
            || cstr(&info.category) != "Audio Module Class"
        {
            continue;
        }
        let (mut vendor, mut version, mut sub) =
            (cstr(&factory_info.vendor), String::new(), String::new());
        if let Some(f2) = &f2 {
            let mut info2: PClassInfo2 = unsafe { std::mem::zeroed() };
            if unsafe { f2.getClassInfo2(i, &mut info2) } == kResultOk {
                if !cstr(&info2.vendor).is_empty() {
                    vendor = cstr(&info2.vendor);
                }
                version = cstr(&info2.version);
                sub = cstr(&info2.subCategories);
            }
        }
        out.push(PluginDescription {
            format: PluginFormat::Vst3,
            path: path.to_path_buf(),
            id: hex(&info.cid),
            name: cstr(&info.name),
            vendor,
            version,
            instrument: sub.split('|').any(|s| s == "Instrument"),
        });
    }
    Ok(out)
}

/// One loaded VST3 plugin: component, processor and (maybe separate) controller.
pub(crate) struct Vst3Plugin {
    description: PluginDescription,
    _host: ComPtr<IHostApplication>,
    component: ComPtr<IComponent>,
    processor: ComPtr<IAudioProcessor>,
    controller: Option<ComPtr<IEditController>>,
    separate_controller: bool,
    connections: Option<(ComPtr<IConnectionPoint>, ComPtr<IConnectionPoint>)>,
    handler: Arc<Mutex<HandlerState>>,
    _handler_ptr: ComPtr<IComponentHandler>,
    /// Audio input buses: `(channels, is_main)`.
    in_buses: Vec<(usize, bool)>,
    out_buses: Vec<usize>,
    event_in: bool,
    active: Option<(f64, usize)>,
    processing: bool,
    scratch_in: Vec<Vec<f32>>,
    scratch_out: Vec<Vec<f32>>,
    in_events: ComWrapper<EventList>,
    in_events_ptr: ComPtr<IEventList>,
    out_events: ComWrapper<EventList>,
    out_events_ptr: ComPtr<IEventList>,
    in_params: ComWrapper<ParamChanges>,
    in_params_ptr: ComPtr<IParameterChanges>,
    out_params: ComWrapper<ParamChanges>,
    out_params_ptr: ComPtr<IParameterChanges>,
    pending: Vec<(u32, f64)>,
    /// The parameter each MIDI controller, channel pressure and pitch bend
    /// drives, per channel (IMidiMapping), if the plugin maps any.
    midi_map: Option<Box<MidiAssignments>>,
    /// Values MIDI set this block, for the controller on the main thread.
    midi_values: Vec<(u32, f64)>,
    output: Vec<IchosEvent>,
    changes: Vec<ParamChange>,
    view: Option<ComPtr<IPlugView>>,
    _frame: Option<ComPtr<IPlugFrame>>,
    #[cfg(target_os = "linux")]
    run_loop: Arc<Mutex<RunLoopState>>,
    /// Last field: dropped after every COM object above, so the library
    /// isn't unloaded while they're still being released.
    _module: Arc<Module>,
}

// SAFETY: like CLAP, a VST3 instance may move between threads as long as calls
// aren't concurrent, which `&mut self` guarantees.
unsafe impl Send for Vst3Plugin {}

pub(crate) fn load(description: &PluginDescription) -> Result<Vst3Plugin, HostError> {
    let module = open(&description.path)?;
    let cid = parse_hex(&description.id).ok_or_else(|| err("bad VST3 class id"))?;
    let host = ComWrapper::new(HostApplication)
        .to_com_ptr::<IHostApplication>()
        .ok_or_else(|| err("host object"))?;
    let host_unknown = host.cast::<FUnknown>().ok_or_else(|| err("host object"))?;

    let create = |cid: &TUID, iid: &TUID| -> Option<*mut c_void> {
        let mut obj = std::ptr::null_mut();
        let ok = unsafe {
            module
                .factory()
                .createInstance(cid.as_ptr(), iid.as_ptr() as FIDString, &mut obj)
        };
        (ok == kResultOk && !obj.is_null()).then_some(obj)
    };
    let component = create(&cid, &IComponent_iid)
        .and_then(|p| unsafe { ComPtr::from_raw(p as *mut IComponent) })
        .ok_or_else(|| err(format!("couldn't create {}", description.name)))?;
    if unsafe { component.initialize(host_unknown.as_ptr()) } != kResultOk {
        return Err(err(format!("{} failed to initialize", description.name)));
    }
    let processor = component
        .cast::<IAudioProcessor>()
        .ok_or_else(|| err("the component has no IAudioProcessor"))?;

    // Single-component plugins implement the controller on the same object.
    let (controller, separate) = match component.cast::<IEditController>() {
        Some(c) => (Some(c), false),
        None => {
            let mut controller_cid: TUID = [0; 16];
            let c = if unsafe { component.getControllerClassId(&mut controller_cid) } == kResultOk {
                create(&controller_cid, &IEditController_iid)
                    .and_then(|p| unsafe { ComPtr::from_raw(p as *mut IEditController) })
            } else {
                None
            };
            if let Some(c) = &c {
                unsafe { c.initialize(host_unknown.as_ptr()) };
            }
            (c, true)
        }
    };

    // Connect component and controller so they can message each other.
    let connections = match (&controller, separate) {
        (Some(c), true) => match (
            component.cast::<IConnectionPoint>(),
            c.cast::<IConnectionPoint>(),
        ) {
            (Some(a), Some(b)) => unsafe {
                a.connect(b.as_ptr());
                b.connect(a.as_ptr());
                Some((a, b))
            },
            _ => None,
        },
        _ => None,
    };

    let handler_state = Arc::new(Mutex::new(HandlerState::default()));
    let handler = ComWrapper::new(ComponentHandler(handler_state.clone()))
        .to_com_ptr::<IComponentHandler>()
        .ok_or_else(|| err("handler object"))?;
    if let Some(c) = &controller {
        unsafe { c.setComponentHandler(handler.as_ptr()) };
    }

    let in_events = ComWrapper::new(EventList(RefCell::new(Vec::with_capacity(2048))));
    let out_events = ComWrapper::new(EventList(RefCell::new(Vec::with_capacity(2048))));
    let in_params = ComWrapper::new(ParamChanges::new(256));
    let out_params = ComWrapper::new(ParamChanges::new(256));
    let mut plugin = Vst3Plugin {
        description: description.clone(),
        in_events_ptr: in_events.to_com_ptr().ok_or_else(|| err("event list"))?,
        out_events_ptr: out_events.to_com_ptr().ok_or_else(|| err("event list"))?,
        in_params_ptr: in_params.to_com_ptr().ok_or_else(|| err("param changes"))?,
        out_params_ptr: out_params
            .to_com_ptr()
            .ok_or_else(|| err("param changes"))?,
        in_events,
        out_events,
        in_params,
        out_params,
        _module: module,
        _host: host,
        component,
        processor,
        controller,
        separate_controller: separate,
        connections,
        handler: handler_state,
        _handler_ptr: handler,
        in_buses: Vec::new(),
        out_buses: Vec::new(),
        event_in: false,
        active: None,
        processing: false,
        scratch_in: Vec::new(),
        scratch_out: Vec::new(),
        pending: Vec::new(),
        midi_map: None,
        midi_values: Vec::with_capacity(256),
        output: Vec::with_capacity(1024),
        changes: Vec::new(),
        view: None,
        _frame: None,
        #[cfg(target_os = "linux")]
        run_loop: Arc::new(Mutex::new(RunLoopState::default())),
    };
    plugin.read_buses();
    plugin.sync_controller();
    plugin.read_midi_map();
    Ok(plugin)
}

impl Vst3Plugin {
    fn read_buses(&mut self) {
        let audio = MediaTypes_::kAudio as MediaType;
        for (dir, input) in [
            (BusDirections_::kInput as BusDirection, true),
            (BusDirections_::kOutput as BusDirection, false),
        ] {
            for i in 0..unsafe { self.component.getBusCount(audio, dir) } {
                let mut info: BusInfo = unsafe { std::mem::zeroed() };
                if unsafe { self.component.getBusInfo(audio, dir, i, &mut info) } != kResultOk {
                    continue;
                }
                unsafe { self.component.activateBus(audio, dir, i, 1) };
                let ch = info.channelCount.max(0) as usize;
                if input {
                    self.in_buses
                        .push((ch, info.busType == BusTypes_::kMain as BusType));
                } else {
                    self.out_buses.push(ch);
                }
            }
        }
        let event = MediaTypes_::kEvent as MediaType;
        for (dir, input) in [
            (BusDirections_::kInput as BusDirection, true),
            (BusDirections_::kOutput as BusDirection, false),
        ] {
            let n = unsafe { self.component.getBusCount(event, dir) };
            for i in 0..n {
                unsafe { self.component.activateBus(event, dir, i, 1) };
            }
            if input {
                self.event_in = n > 0;
            }
        }
    }

    /// Asks the controller which parameters MIDI controllers drive.
    fn read_midi_map(&mut self) {
        self.midi_map = self
            .controller
            .as_ref()
            .and_then(|c| c.cast::<IMidiMapping>())
            .map(|m| read_assignments(&m));
    }

    /// Gives a separate controller the component's current state.
    fn sync_controller(&self) {
        if !self.separate_controller {
            return;
        }
        let Some(controller) = &self.controller else {
            return;
        };
        let stream = ComWrapper::new(Stream(RefCell::new((Vec::new(), 0))));
        let Some(ptr) = stream.to_com_ptr::<IBStream>() else {
            return;
        };
        if unsafe { self.component.getState(ptr.as_ptr()) } == kResultOk {
            stream.0.borrow_mut().1 = 0;
            unsafe { controller.setComponentState(ptr.as_ptr()) };
        }
    }

    fn info(&self, index: i32) -> Option<ParameterInfo> {
        let c = self.controller.as_ref()?;
        let mut info: ParameterInfo = unsafe { std::mem::zeroed() };
        (unsafe { c.getParameterInfo(index, &mut info) } == kResultOk).then_some(info)
    }

    fn stop(&mut self) {
        if self.processing {
            unsafe { self.processor.setProcessing(0) };
            self.processing = false;
        }
    }
}

impl HostedPlugin for Vst3Plugin {
    fn description(&self) -> &PluginDescription {
        &self.description
    }

    fn channels(&self) -> (usize, usize, usize) {
        let main_in = self.in_buses.iter().find(|b| b.1).map_or(0, |b| b.0);
        let side = self.in_buses.iter().find(|b| !b.1).map_or(0, |b| b.0);
        (main_in, side, self.out_buses.first().copied().unwrap_or(0))
    }

    fn params(&self) -> Vec<HostParam> {
        let Some(c) = &self.controller else {
            return Vec::new();
        };
        use ParameterInfo_::ParameterFlags_::*;
        (0..unsafe { c.getParameterCount() })
            .filter_map(|i| self.info(i))
            .filter(|info| info.flags & kIsHidden as i32 == 0)
            .map(|info| HostParam {
                id: info.id,
                name: wstr(&info.title),
                default: info.defaultNormalizedValue,
                steps: info.stepCount.max(0) as u32,
                automatable: info.flags & kCanAutomate as i32 != 0,
                bypass: info.flags & kIsBypass as i32 != 0,
            })
            .collect()
    }

    fn param(&self, id: u32) -> Option<f64> {
        self.controller
            .as_ref()
            .map(|c| unsafe { c.getParamNormalized(id) })
    }

    fn set_param(&mut self, id: u32, value: f64) {
        if let Some(c) = &self.controller {
            unsafe { c.setParamNormalized(id, value) };
        }
        self.pending.push((id, value));
    }

    fn param_text(&self, id: u32, value: f64) -> Option<String> {
        let c = self.controller.as_ref()?;
        let mut s: String128 = [0; 128];
        (unsafe { c.getParamStringByValue(id, value, &mut s) } == kResultOk).then(|| wstr(&s))
    }

    fn activate(&mut self, sample_rate: f64, max_frames: usize) -> Result<(), HostError> {
        self.deactivate();
        let mut setup = ProcessSetup {
            processMode: ProcessModes_::kRealtime as i32,
            symbolicSampleSize: SymbolicSampleSizes_::kSample32 as i32,
            maxSamplesPerBlock: max_frames as i32,
            sampleRate: sample_rate,
        };
        if unsafe { self.processor.setupProcessing(&mut setup) } != kResultOk {
            return Err(err(format!(
                "{} rejected {sample_rate} Hz / {max_frames} frames",
                self.description.name
            )));
        }
        if unsafe { self.component.setActive(1) } != kResultOk {
            return Err(err(format!(
                "{} refused to activate",
                self.description.name
            )));
        }
        let total_in: usize = self.in_buses.iter().map(|b| b.0).sum();
        let total_out: usize = self.out_buses.iter().sum();
        self.scratch_in = vec![vec![0.0; max_frames]; total_in];
        self.scratch_out = vec![vec![0.0; max_frames]; total_out];
        self.active = Some((sample_rate, max_frames));
        Ok(())
    }

    fn deactivate(&mut self) {
        self.stop();
        if self.active.take().is_some() {
            unsafe { self.component.setActive(0) };
        }
    }

    fn latency(&self) -> u32 {
        unsafe { self.processor.getLatencySamples() }
    }

    fn process(
        &mut self,
        buffers: ProcessBuffers<'_, '_>,
        events: &[IchosEvent],
        transport: Transport,
    ) -> Result<(), HostError> {
        let Some((sample_rate, max)) = self.active else {
            return Err(err("not active"));
        };
        let frames = buffers.frames;
        if frames > max {
            return Err(err(format!(
                "block of {frames} frames exceeds the maximum of {max}"
            )));
        }
        if !self.processing {
            unsafe { self.processor.setProcessing(1) };
            self.processing = true;
        }

        // Copy inputs into scratch (plugins may write to input buffers), then
        // point every bus at scratch.
        let mut channel = 0;
        for &(ch, main) in &self.in_buses {
            let source = if main {
                buffers.inputs
            } else {
                buffers.sidechain
            };
            for c in 0..ch {
                let dst = &mut self.scratch_in[channel][..frames];
                match source.get(c) {
                    Some(src) => dst.copy_from_slice(&src[..frames]),
                    None => dst.fill(0.0),
                }
                channel += 1;
            }
        }
        const MAX: usize = ichos_core::MAX_CHANNELS;
        let mut in_ptrs = [std::ptr::null_mut::<f32>(); MAX];
        let mut out_ptrs = [std::ptr::null_mut::<f32>(); MAX];
        for (p, s) in in_ptrs.iter_mut().zip(self.scratch_in.iter_mut()) {
            *p = s.as_mut_ptr();
        }
        for (p, s) in out_ptrs.iter_mut().zip(self.scratch_out.iter_mut()) {
            *p = s.as_mut_ptr();
        }
        let mut in_buses = [unsafe { std::mem::zeroed::<AudioBusBuffers>() }; 8];
        let mut out_buses = [unsafe { std::mem::zeroed::<AudioBusBuffers>() }; 8];
        let mut offset = 0;
        for (b, &(ch, _)) in in_buses.iter_mut().zip(&self.in_buses) {
            b.numChannels = ch as i32;
            b.__field0.channelBuffers32 = in_ptrs[offset..].as_mut_ptr();
            offset += ch;
        }
        offset = 0;
        for (b, &ch) in out_buses.iter_mut().zip(&self.out_buses) {
            b.numChannels = ch as i32;
            b.__field0.channelBuffers32 = out_ptrs[offset..].as_mut_ptr();
            offset += ch;
        }

        // Parameter changes and note events.
        self.in_params.clear();
        for (id, v) in self.pending.drain(..) {
            self.in_params.add(id, 0, v);
        }
        self.in_events.0.borrow_mut().clear();
        if self.event_in {
            let mut list = self.in_events.0.borrow_mut();
            for e in events {
                // controllers, pressure and bend reach VST3 plugins as the
                // parameters they map them to
                if let Some((id, value)) = self
                    .midi_map
                    .as_deref()
                    .and_then(|m| midi_param(m, &e.kind))
                {
                    self.in_params.add(id, e.time as i32, value);
                    if self.midi_values.len() < self.midi_values.capacity() {
                        self.midi_values.push((id, value));
                    }
                    continue;
                }
                if let Some(v) = to_vst_event(e) {
                    if list.len() < list.capacity() {
                        list.push(v);
                    }
                }
            }
        }
        self.out_params.clear();
        self.out_events.0.borrow_mut().clear();

        let mut context = vst_context(transport, sample_rate);
        let mut data: ProcessData = unsafe { std::mem::zeroed() };
        data.processMode = ProcessModes_::kRealtime as i32;
        data.symbolicSampleSize = SymbolicSampleSizes_::kSample32 as i32;
        data.numSamples = frames as i32;
        data.numInputs = self.in_buses.len().min(8) as i32;
        data.numOutputs = self.out_buses.len().min(8) as i32;
        data.inputs = in_buses.as_mut_ptr();
        data.outputs = out_buses.as_mut_ptr();
        data.inputParameterChanges = self.in_params_ptr.as_ptr();
        data.outputParameterChanges = self.out_params_ptr.as_ptr();
        data.inputEvents = self.in_events_ptr.as_ptr();
        data.outputEvents = self.out_events_ptr.as_ptr();
        data.processContext = &mut context;
        let result = unsafe { self.processor.process(&mut data) };

        // Main output bus back to the caller.
        for (c, dst) in buffers.outputs.iter_mut().enumerate() {
            match self.scratch_out.get(c) {
                Some(src) if c < self.out_buses.first().copied().unwrap_or(0) => {
                    dst[..frames].copy_from_slice(&src[..frames])
                }
                _ => dst[..frames].fill(0.0),
            }
        }
        self.output.clear();
        for e in self.out_events.0.borrow().iter() {
            if let Some(ev) = from_vst_event(e) {
                self.output.push(ev);
            }
        }
        if result == kResultOk {
            Ok(())
        } else {
            Err(err("the plugin reported a processing error"))
        }
    }

    fn output_events(&self) -> &[IchosEvent] {
        &self.output
    }

    fn take_param_changes(&mut self) -> Vec<ParamChange> {
        // Changes the processor reported (meters, internal modulation) go to
        // a separate controller so its UI stays in sync.
        let mut from_processor = Vec::new();
        self.out_params
            .last_values(|id, v| from_processor.push((id, v)));
        if self.separate_controller {
            if let Some(c) = &self.controller {
                for (id, v) in &from_processor {
                    unsafe { c.setParamNormalized(*id, *v) };
                }
            }
        }
        // and so do values MIDI controllers set, whichever layout
        if let Some(c) = &self.controller {
            for (id, v) in self.midi_values.drain(..) {
                unsafe { c.setParamNormalized(id, v) };
            }
        }
        let mut state = self.handler.lock().unwrap_or_else(|e| e.into_inner());
        // Edits from the plugin's own editor must reach the processor too.
        for c in &state.changes {
            if let ParamChange::Set(id, v) = c {
                self.pending.push((*id, *v));
            }
        }
        self.changes.append(&mut state.changes);
        std::mem::take(&mut self.changes)
    }

    fn save_state(&mut self) -> Result<Vec<u8>, HostError> {
        let save = |getter: &dyn Fn(*mut IBStream) -> tresult| -> Option<Vec<u8>> {
            let stream = ComWrapper::new(Stream(RefCell::new((Vec::new(), 0))));
            let ptr = stream.to_com_ptr::<IBStream>()?;
            (getter(ptr.as_ptr()) == kResultOk).then(|| stream.0.borrow().0.clone())
        };
        let component = save(&|s| unsafe { self.component.getState(s) })
            .ok_or_else(|| err("the plugin couldn't save its state"))?;
        let controller = match (&self.controller, self.separate_controller) {
            (Some(c), true) => save(&|s| unsafe { c.getState(s) }).unwrap_or_default(),
            _ => Vec::new(),
        };
        // Our container: magic, component length, component, controller.
        let mut out = b"ICV3".to_vec();
        out.extend_from_slice(&(component.len() as u64).to_le_bytes());
        out.extend(component);
        out.extend(controller);
        Ok(out)
    }

    fn load_state(&mut self, state: &[u8]) -> Result<(), HostError> {
        let bad = || err("not a state saved by this host");
        if state.len() < 12 || &state[..4] != b"ICV3" {
            return Err(bad());
        }
        let len = u64::from_le_bytes(state[4..12].try_into().map_err(|_| bad())?) as usize;
        let component = state.get(12..12 + len).ok_or_else(bad)?;
        let controller = &state[12 + len..];
        let load = |data: &[u8], setter: &dyn Fn(*mut IBStream) -> tresult| -> bool {
            let stream = ComWrapper::new(Stream(RefCell::new((data.to_vec(), 0))));
            stream
                .to_com_ptr::<IBStream>()
                .is_some_and(|p| setter(p.as_ptr()) == kResultOk)
        };
        if !load(component, &|s| unsafe { self.component.setState(s) }) {
            return Err(err("the plugin rejected the state"));
        }
        if let (Some(c), true) = (&self.controller, self.separate_controller) {
            load(component, &|s| unsafe { c.setComponentState(s) });
            if !controller.is_empty() {
                load(controller, &|s| unsafe { c.setState(s) });
            }
        }
        Ok(())
    }

    fn has_editor(&self) -> bool {
        self.controller.is_some()
    }

    fn open_editor(&mut self, parent: ParentWindow) -> Result<(u32, u32), EditorError> {
        self.close_editor();
        let c = self
            .controller
            .as_ref()
            .ok_or_else(|| EditorError("no controller".into()))?;
        let view = unsafe { ComPtr::from_raw(c.createView(c"editor".as_ptr())) }
            .ok_or_else(|| EditorError("this plugin has no editor".into()))?;
        let (ptr, kind): (*mut c_void, &CStr) = match parent {
            ParentWindow::X11(id) => (id as usize as *mut c_void, c"X11EmbedWindowID"),
            ParentWindow::AppKit(v) => (v, c"NSView"),
            ParentWindow::Win32(h) => (h, c"HWND"),
            _ => return Err(EditorError("this window system isn't supported".into())),
        };
        if unsafe { view.isPlatformTypeSupported(kind.as_ptr()) } != kResultTrue {
            return Err(EditorError(
                "the editor doesn't support this window system".into(),
            ));
        }
        let frame = ComWrapper::new(PlugFrame {
            #[cfg(target_os = "linux")]
            run_loop: self.run_loop.clone(),
        })
        .to_com_ptr::<IPlugFrame>();
        if let Some(f) = &frame {
            unsafe { view.setFrame(f.as_ptr()) };
        }
        if unsafe { view.attached(ptr, kind.as_ptr()) } != kResultOk {
            return Err(EditorError(
                "the editor couldn't attach to the window".into(),
            ));
        }
        let mut rect: ViewRect = unsafe { std::mem::zeroed() };
        unsafe { view.getSize(&mut rect) };
        self.view = Some(view);
        self._frame = frame;
        Ok((
            (rect.right - rect.left).max(0) as u32,
            (rect.bottom - rect.top).max(0) as u32,
        ))
    }

    fn close_editor(&mut self) {
        if let Some(view) = self.view.take() {
            unsafe {
                view.removed();
                view.setFrame(std::ptr::null_mut());
            }
        }
        self._frame = None;
    }

    fn can_resize_editor(&self) -> bool {
        self.view
            .as_ref()
            .is_some_and(|v| unsafe { v.canResize() } == kResultTrue)
    }

    fn resize_editor(&mut self, width: u32, height: u32) -> Option<(u32, u32)> {
        if !self.can_resize_editor() {
            return None;
        }
        let view = self.view.as_ref()?;
        let mut rect = ViewRect {
            left: 0,
            top: 0,
            right: width as i32,
            bottom: height as i32,
        };
        unsafe {
            // The plugin may change the rect to a size it supports.
            view.checkSizeConstraint(&mut rect);
            if view.onSize(&mut rect) != kResultOk {
                return None;
            }
            view.getSize(&mut rect);
        }
        Some((
            (rect.right - rect.left).max(0) as u32,
            (rect.bottom - rect.top).max(0) as u32,
        ))
    }

    fn idle(&mut self) {
        #[cfg(target_os = "linux")]
        com::pump(&self.run_loop);
        let flags = std::mem::take(
            &mut self
                .handler
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .restart_flags,
        );
        if flags & RestartFlags_::kMidiCCAssignmentChanged as i32 != 0 {
            self.read_midi_map();
        }
        if flags & RestartFlags_::kLatencyChanged as i32 != 0 {
            if let Some((rate, max)) = self.active {
                let _ = self.activate(rate, max);
            }
        }
    }
}

impl Drop for Vst3Plugin {
    fn drop(&mut self) {
        self.close_editor();
        self.deactivate();
        unsafe {
            if let Some((a, b)) = self.connections.take() {
                a.disconnect(b.as_ptr());
                b.disconnect(a.as_ptr());
            }
            if let Some(c) = &self.controller {
                c.setComponentHandler(std::ptr::null_mut());
                if self.separate_controller {
                    c.terminate();
                }
            }
            self.component.terminate();
        }
    }
}

fn to_vst_event(e: &IchosEvent) -> Option<Event> {
    let mut out: Event = unsafe { std::mem::zeroed() };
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
        // CC, pitch bend and channel pressure travel as parameters
        // (IMidiMapping, see `midi_param`): there's no event for them
        _ => return None,
    }
    Some(out)
}

/// No parameter (VST3's `kNoParamId`).
const NO_PARAM: ParamID = u32::MAX;
/// Controllers 0–127, then channel pressure (128) and pitch bend (129), as
/// VST3 numbers them.
const MIDI_CONTROLS: usize = 130;
type MidiAssignments = [[ParamID; MIDI_CONTROLS]; 16];

/// Every assignment the plugin makes on its first event bus.
fn read_assignments(mapping: &ComPtr<IMidiMapping>) -> Box<MidiAssignments> {
    let mut map = Box::new([[NO_PARAM; MIDI_CONTROLS]; 16]);
    for (channel, row) in map.iter_mut().enumerate() {
        for (control, slot) in row.iter_mut().enumerate() {
            let mut id = NO_PARAM;
            let found = unsafe {
                mapping.getMidiControllerAssignment(
                    0,
                    channel as i16,
                    control as CtrlNumber,
                    &mut id,
                )
            };
            if found == kResultTrue {
                *slot = id;
            }
        }
    }
    map
}

/// The parameter and normalized value a controller, channel pressure or
/// pitch bend event sets, if the plugin maps it.
fn midi_param(map: &MidiAssignments, kind: &EventKind) -> Option<(ParamID, f64)> {
    let (channel, control, value) = match *kind {
        EventKind::ControlChange { channel, cc, value } if cc < 128 => {
            (channel, cc as usize, value as f64)
        }
        EventKind::ChannelPressure { channel, pressure } => (
            channel,
            ControllerNumbers_::kAfterTouch as usize,
            pressure as f64,
        ),
        EventKind::PitchBend { channel, value } => (
            channel,
            ControllerNumbers_::kPitchBend as usize,
            (value as f64 + 1.0) / 2.0,
        ),
        _ => return None,
    };
    let id = *map.get(channel as usize)?.get(control)?;
    (id != NO_PARAM).then_some((id, value.clamp(0.0, 1.0)))
}

fn from_vst_event(e: &Event) -> Option<IchosEvent> {
    let time = e.sampleOffset.max(0) as u32;
    let kind = unsafe {
        match e.r#type as u32 {
            t if t == Event_::EventTypes_::kNoteOnEvent as u32 => {
                let n = e.__field0.noteOn;
                EventKind::NoteOn {
                    channel: n.channel as u8,
                    key: n.pitch as u8,
                    velocity: n.velocity,
                    note_id: n.noteId,
                }
            }
            t if t == Event_::EventTypes_::kNoteOffEvent as u32 => {
                let n = e.__field0.noteOff;
                EventKind::NoteOff {
                    channel: n.channel as u8,
                    key: n.pitch as u8,
                    velocity: n.velocity,
                    note_id: n.noteId,
                }
            }
            t if t == Event_::EventTypes_::kLegacyMIDICCOutEvent as u32 => {
                let m = e.__field0.midiCCOut;
                let channel = m.channel as u8 & 0x0F;
                match m.controlNumber {
                    128 => EventKind::ChannelPressure {
                        channel,
                        pressure: m.value as u8 as f32 / 127.0,
                    },
                    129 => {
                        let raw = (m.value2 as u8 as i32) << 7 | m.value as u8 as i32;
                        EventKind::PitchBend {
                            channel,
                            value: ((raw - 8192) as f32 / 8192.0).clamp(-1.0, 1.0),
                        }
                    }
                    130 => EventKind::ProgramChange {
                        channel,
                        program: m.value as u8,
                    },
                    cc if cc < 128 => EventKind::ControlChange {
                        channel,
                        cc,
                        value: m.value as u8 as f32 / 127.0,
                    },
                    _ => return None,
                }
            }
            _ => return None,
        }
    };
    Some(IchosEvent::new(time, kind))
}

fn vst_context(t: Transport, sample_rate: f64) -> ProcessContext {
    use ProcessContext_::StatesAndFlags_::*;
    let mut c: ProcessContext = unsafe { std::mem::zeroed() };
    c.sampleRate = sample_rate;
    c.projectTimeSamples = t.position_samples.unwrap_or(0);
    let mut state = 0;
    if t.playing {
        state |= kPlaying;
    }
    if t.recording {
        state |= kRecording;
    }
    if let Some(tempo) = t.tempo {
        c.tempo = tempo;
        state |= kTempoValid;
    }
    if let Some((n, d)) = t.time_signature {
        c.timeSigNumerator = n as i32;
        c.timeSigDenominator = d as i32;
        state |= kTimeSigValid;
    }
    if let Some(beats) = t.position_beats {
        c.projectTimeMusic = beats;
        state |= kProjectTimeMusicValid;
    }
    c.state = state as uint32; // signed on Windows
    c
}

#[cfg(test)]
mod midi_tests {
    use super::*;

    /// Maps CC 74 on channel 0, pressure on channel 1 and pitch bend on
    /// every channel; answers nothing on other buses.
    struct Mapping;

    impl vst3::Class for Mapping {
        type Interfaces = (IMidiMapping,);
    }

    impl IMidiMappingTrait for Mapping {
        unsafe fn getMidiControllerAssignment(
            &self,
            bus: int32,
            channel: int16,
            control: CtrlNumber,
            id: *mut ParamID,
        ) -> tresult {
            let found = match (bus, channel, control) {
                (0, 0, 74) => 7,
                (0, 1, 128) => 8,
                (0, c, 129) => 100 + c as u32,
                _ => return kResultFalse,
            };
            unsafe { *id = found };
            kResultTrue
        }
    }

    #[test]
    fn controllers_pressure_and_bend_become_parameters() {
        let mapping = ComWrapper::new(Mapping)
            .to_com_ptr::<IMidiMapping>()
            .unwrap();
        let map = read_assignments(&mapping);
        let cc =
            |channel, cc, value| midi_param(&map, &EventKind::ControlChange { channel, cc, value });
        assert_eq!(cc(0, 74, 0.25), Some((7, 0.25)));
        assert_eq!(cc(1, 74, 0.25), None);
        assert_eq!(cc(0, 1, 0.5), None);
        assert_eq!(
            midi_param(
                &map,
                &EventKind::ChannelPressure {
                    channel: 1,
                    pressure: 0.75
                }
            ),
            Some((8, 0.75))
        );
        assert_eq!(
            midi_param(
                &map,
                &EventKind::ChannelPressure {
                    channel: 0,
                    pressure: 0.75
                }
            ),
            None
        );
        // bend −1..1 to 0..1, centre at ½
        for (channel, value, want) in [
            (0u8, 0.0f32, 0.5f64),
            (3, -1.0, 0.0),
            (15, 1.0, 1.0),
            (2, 0.5, 0.75),
        ] {
            assert_eq!(
                midi_param(&map, &EventKind::PitchBend { channel, value }),
                Some((100 + channel as u32, want))
            );
        }
        // notes still travel as events
        let on = EventKind::NoteOn {
            channel: 0,
            key: 60,
            velocity: 1.0,
            note_id: -1,
        };
        assert_eq!(midi_param(&map, &on), None);
        assert!(to_vst_event(&IchosEvent::new(0, on)).is_some());
        assert!(
            to_vst_event(&IchosEvent::new(
                0,
                EventKind::PitchBend {
                    channel: 0,
                    value: 0.0
                }
            ))
            .is_none()
        );
    }
}
