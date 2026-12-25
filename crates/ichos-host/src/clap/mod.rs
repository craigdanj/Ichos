//! Hosting CLAP plugins.

mod events;

use crate::{
    HostError, HostParam, HostedPlugin, ParamChange, PluginDescription, PluginFormat,
    ProcessBuffers, err,
};
use clap_sys::audio_buffer::clap_audio_buffer;
use clap_sys::entry::clap_plugin_entry;
use clap_sys::events::*;
use clap_sys::ext::audio_ports::*;
use clap_sys::ext::gui::*;
use clap_sys::ext::latency::*;
use clap_sys::ext::params::*;
use clap_sys::ext::state::*;
use clap_sys::ext::thread_check::*;
use clap_sys::factory::plugin_factory::*;
use clap_sys::fixedpoint::{CLAP_BEATTIME_FACTOR, CLAP_SECTIME_FACTOR};
use clap_sys::host::clap_host;
use clap_sys::plugin::clap_plugin;
use clap_sys::process::*;
use clap_sys::stream::{clap_istream, clap_ostream};
use clap_sys::version::CLAP_VERSION;
use events::{InputEvents, OutputEvents};
use ichos_core::{EditorError, Event, ParentWindow, Transport};
use std::collections::HashMap;
use std::ffi::{CStr, CString, c_char, c_void};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, OnceLock, Weak};

/// A loaded `.clap` library. `init` runs once per library, `deinit` when the
/// last instance is gone.
struct Library {
    _lib: libloading::Library,
    entry: *const clap_plugin_entry,
}

// SAFETY: the entry is immutable and CLAP entry functions are thread-safe.
unsafe impl Send for Library {}
unsafe impl Sync for Library {}

impl Drop for Library {
    fn drop(&mut self) {
        unsafe {
            if let Some(deinit) = (*self.entry).deinit {
                deinit();
            }
        }
    }
}

fn binary_path(path: &Path) -> PathBuf {
    if cfg!(target_os = "macos") && path.is_dir() {
        let stem = path.file_stem().unwrap_or_default();
        path.join("Contents/MacOS").join(stem)
    } else {
        path.to_path_buf()
    }
}

fn open(path: &Path) -> Result<Arc<Library>, HostError> {
    static CACHE: OnceLock<Mutex<HashMap<PathBuf, Weak<Library>>>> = OnceLock::new();
    let mut cache = CACHE
        .get_or_init(Default::default)
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    if let Some(lib) = cache.get(path).and_then(Weak::upgrade) {
        return Ok(lib);
    }
    let binary = binary_path(path);
    let lib = unsafe { libloading::Library::new(&binary) }
        .map_err(|e| err(format!("{}: {e}", binary.display())))?;
    let entry: *const clap_plugin_entry = unsafe {
        *lib.get::<*const clap_plugin_entry>(b"clap_entry\0")
            .map_err(|_| err(format!("{}: no clap_entry", path.display())))?
    };
    if entry.is_null() {
        return Err(err("clap_entry is null"));
    }
    let c_path = CString::new(path.to_string_lossy().as_bytes()).unwrap_or_default();
    let ok = unsafe { (*entry).init.is_some_and(|init| init(c_path.as_ptr())) };
    if !ok {
        return Err(err(format!("{}: clap_entry.init failed", path.display())));
    }
    let lib = Arc::new(Library { _lib: lib, entry });
    cache.insert(path.to_path_buf(), Arc::downgrade(&lib));
    Ok(lib)
}

fn factory(lib: &Library) -> Result<*const clap_plugin_factory, HostError> {
    let f = unsafe {
        (*lib.entry)
            .get_factory
            .map_or(std::ptr::null(), |g| g(CLAP_PLUGIN_FACTORY_ID.as_ptr()))
    };
    if f.is_null() {
        Err(err("no plugin factory"))
    } else {
        Ok(f.cast())
    }
}

fn string(ptr: *const c_char) -> String {
    if ptr.is_null() {
        String::new()
    } else {
        unsafe { CStr::from_ptr(ptr) }
            .to_string_lossy()
            .into_owned()
    }
}

pub(crate) fn describe(path: &Path) -> Result<Vec<PluginDescription>, HostError> {
    let lib = open(path)?;
    let f = factory(&lib)?;
    let mut out = Vec::new();
    unsafe {
        let count = (*f).get_plugin_count.map_or(0, |c| c(f));
        for i in 0..count {
            let d = (*f)
                .get_plugin_descriptor
                .map_or(std::ptr::null(), |g| g(f, i));
            if d.is_null() {
                continue;
            }
            let d = &*d;
            let mut instrument = false;
            if !d.features.is_null() {
                let mut j = 0;
                while !(*d.features.add(j)).is_null() {
                    instrument |= string(*d.features.add(j)) == "instrument";
                    j += 1;
                }
            }
            out.push(PluginDescription {
                format: PluginFormat::Clap,
                path: path.to_path_buf(),
                id: string(d.id),
                name: string(d.name),
                vendor: string(d.vendor),
                version: string(d.version),
                instrument,
            });
        }
    }
    Ok(out)
}

/// What the plugin asked of us, set from any thread and handled in `idle`.
#[repr(C)]
struct HostData {
    clap: clap_host,
    restart: AtomicBool,
    callback: AtomicBool,
    flush: AtomicBool,
    rescan: AtomicBool,
    params: clap_host_params,
    state: clap_host_state,
    latency: clap_host_latency,
    gui: clap_host_gui,
    thread_check: clap_host_thread_check,
}

thread_local! {
    static AUDIO_THREAD: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

unsafe fn data<'a>(host: *const clap_host) -> &'a HostData {
    unsafe { &*(host as *const HostData) }
}

unsafe extern "C" fn get_extension(host: *const clap_host, id: *const c_char) -> *const c_void {
    if host.is_null() || id.is_null() {
        return std::ptr::null();
    }
    let d = unsafe { data(host) };
    let id = unsafe { CStr::from_ptr(id) };
    if id == CLAP_EXT_PARAMS {
        (&d.params as *const clap_host_params).cast()
    } else if id == CLAP_EXT_STATE {
        (&d.state as *const clap_host_state).cast()
    } else if id == CLAP_EXT_LATENCY {
        (&d.latency as *const clap_host_latency).cast()
    } else if id == CLAP_EXT_GUI {
        (&d.gui as *const clap_host_gui).cast()
    } else if id == CLAP_EXT_THREAD_CHECK {
        (&d.thread_check as *const clap_host_thread_check).cast()
    } else {
        std::ptr::null()
    }
}

unsafe extern "C" fn request_restart(host: *const clap_host) {
    unsafe { data(host) }.restart.store(true, Ordering::Release);
}
unsafe extern "C" fn request_process(_: *const clap_host) {}
unsafe extern "C" fn request_callback(host: *const clap_host) {
    unsafe { data(host) }
        .callback
        .store(true, Ordering::Release);
}
unsafe extern "C" fn params_rescan(host: *const clap_host, _: u32) {
    unsafe { data(host) }.rescan.store(true, Ordering::Release);
}
unsafe extern "C" fn params_clear(_: *const clap_host, _: u32, _: u32) {}
unsafe extern "C" fn params_request_flush(host: *const clap_host) {
    unsafe { data(host) }.flush.store(true, Ordering::Release);
}
unsafe extern "C" fn mark_dirty(_: *const clap_host) {}
unsafe extern "C" fn latency_changed(host: *const clap_host) {
    unsafe { data(host) }.restart.store(true, Ordering::Release);
}
unsafe extern "C" fn gui_noop(_: *const clap_host) {}
unsafe extern "C" fn gui_request_resize(_: *const clap_host, _: u32, _: u32) -> bool {
    false
}
unsafe extern "C" fn gui_request(_: *const clap_host) -> bool {
    false
}
unsafe extern "C" fn gui_closed(_: *const clap_host, _: bool) {}
unsafe extern "C" fn is_main_thread(_: *const clap_host) -> bool {
    !AUDIO_THREAD.with(|t| t.get())
}
unsafe extern "C" fn is_audio_thread(_: *const clap_host) -> bool {
    AUDIO_THREAD.with(|t| t.get())
}

fn host_data() -> Box<HostData> {
    Box::new(HostData {
        clap: clap_host {
            clap_version: CLAP_VERSION,
            host_data: std::ptr::null_mut(),
            name: c"Ichos".as_ptr(),
            vendor: c"Ichos".as_ptr(),
            url: c"".as_ptr(),
            version: c"0.2.0".as_ptr(),
            get_extension: Some(get_extension),
            request_restart: Some(request_restart),
            request_process: Some(request_process),
            request_callback: Some(request_callback),
        },
        restart: AtomicBool::new(false),
        callback: AtomicBool::new(false),
        flush: AtomicBool::new(false),
        rescan: AtomicBool::new(false),
        params: clap_host_params {
            rescan: Some(params_rescan),
            clear: Some(params_clear),
            request_flush: Some(params_request_flush),
        },
        state: clap_host_state {
            mark_dirty: Some(mark_dirty),
        },
        latency: clap_host_latency {
            changed: Some(latency_changed),
        },
        gui: clap_host_gui {
            resize_hints_changed: Some(gui_noop),
            request_resize: Some(gui_request_resize),
            request_show: Some(gui_request),
            request_hide: Some(gui_request),
            closed: Some(gui_closed),
        },
        thread_check: clap_host_thread_check {
            is_main_thread: Some(is_main_thread),
            is_audio_thread: Some(is_audio_thread),
        },
    })
}

#[derive(Debug, Clone)]
struct ParamInfo {
    host: HostParam,
    min: f64,
    max: f64,
}

/// A CLAP plugin instance.
pub(crate) struct ClapPlugin {
    description: PluginDescription,
    plugin: *const clap_plugin,
    host: Box<HostData>,
    _lib: Arc<Library>,
    params_ext: *const clap_plugin_params,
    state_ext: *const clap_plugin_state,
    latency_ext: *const clap_plugin_latency,
    gui_ext: *const clap_plugin_gui,
    channels: (usize, usize, usize),
    params: Vec<ParamInfo>,
    active: Option<(f64, usize)>,
    processing: bool,
    gui_open: bool,
    pending: Vec<(u32, f64)>,
    inputs: InputEvents,
    outputs: OutputEvents,
    steady_time: i64,
}

// SAFETY: CLAP plugins may be moved between threads as long as main-thread and
// audio-thread calls aren't concurrent, which `&mut self` guarantees.
unsafe impl Send for ClapPlugin {}

pub(crate) fn load(description: &PluginDescription) -> Result<ClapPlugin, HostError> {
    let lib = open(&description.path)?;
    let f = factory(&lib)?;
    let mut host = host_data();
    host.clap.host_data = (&mut *host as *mut HostData).cast();
    let id = CString::new(description.id.as_str()).map_err(|_| err("bad plugin id"))?;
    let plugin = unsafe {
        (*f).create_plugin
            .map_or(std::ptr::null(), |c| c(f, &host.clap, id.as_ptr()))
    };
    if plugin.is_null() {
        return Err(err(format!("couldn't create {}", description.name)));
    }
    if !unsafe { (*plugin).init.is_some_and(|i| i(plugin)) } {
        unsafe { (*plugin).destroy.map(|d| d(plugin)) };
        return Err(err(format!("{} failed to initialize", description.name)));
    }
    let ext = |id: &CStr| unsafe {
        (*plugin)
            .get_extension
            .map_or(std::ptr::null(), |g| g(plugin, id.as_ptr()))
    };
    let mut p = ClapPlugin {
        description: description.clone(),
        plugin,
        params_ext: ext(CLAP_EXT_PARAMS).cast(),
        state_ext: ext(CLAP_EXT_STATE).cast(),
        latency_ext: ext(CLAP_EXT_LATENCY).cast(),
        gui_ext: ext(CLAP_EXT_GUI).cast(),
        host,
        _lib: lib,
        channels: (0, 0, 0),
        params: Vec::new(),
        active: None,
        processing: false,
        gui_open: false,
        pending: Vec::with_capacity(256),
        inputs: InputEvents::default(),
        outputs: OutputEvents::default(),
        steady_time: 0,
    };
    p.channels = p.read_ports(ext(CLAP_EXT_AUDIO_PORTS).cast());
    p.read_params();
    Ok(p)
}

impl ClapPlugin {
    fn read_ports(&self, ports: *const clap_plugin_audio_ports) -> (usize, usize, usize) {
        if ports.is_null() {
            return (0, 0, 0);
        }
        let mut result = (0, 0, 0);
        unsafe {
            let ports = &*ports;
            let (Some(count), Some(get)) = (ports.count, ports.get) else {
                return result;
            };
            for (input, n) in [
                (true, count(self.plugin, true)),
                (false, count(self.plugin, false)),
            ] {
                for i in 0..n {
                    let mut info: clap_audio_port_info = std::mem::zeroed();
                    if !get(self.plugin, i, input, &mut info) {
                        continue;
                    }
                    let ch = info.channel_count as usize;
                    let main = info.flags & CLAP_AUDIO_PORT_IS_MAIN != 0;
                    match (input, main) {
                        (true, true) => result.0 = ch,
                        (true, false) if result.1 == 0 => result.1 = ch,
                        (false, true) => result.2 = ch,
                        (false, false) if result.2 == 0 => result.2 = ch,
                        _ => {}
                    }
                }
            }
        }
        result
    }

    fn read_params(&mut self) {
        self.params.clear();
        if self.params_ext.is_null() {
            return;
        }
        unsafe {
            let ext = &*self.params_ext;
            let (Some(count), Some(get)) = (ext.count, ext.get_info) else {
                return;
            };
            for i in 0..count(self.plugin) {
                let mut info: clap_param_info = std::mem::zeroed();
                if !get(self.plugin, i, &mut info) {
                    continue;
                }
                let (min, max) = (info.min_value, info.max_value);
                let span = (max - min).abs().max(f64::EPSILON);
                let stepped = info.flags & CLAP_PARAM_IS_STEPPED != 0;
                self.params.push(ParamInfo {
                    host: HostParam {
                        id: info.id,
                        name: string(info.name.as_ptr()),
                        default: ((info.default_value - min) / span).clamp(0.0, 1.0),
                        steps: if stepped { span.round() as u32 } else { 0 },
                        automatable: info.flags & CLAP_PARAM_IS_AUTOMATABLE != 0,
                        bypass: info.flags & CLAP_PARAM_IS_BYPASS != 0,
                    },
                    min,
                    max,
                });
            }
        }
    }

    fn info(&self, id: u32) -> Option<&ParamInfo> {
        self.params.iter().find(|p| p.host.id == id)
    }

    fn to_plain(&self, id: u32, normalized: f64) -> Option<f64> {
        self.info(id)
            .map(|p| p.min + normalized.clamp(0.0, 1.0) * (p.max - p.min))
    }

    fn to_normalized(&self, id: u32, plain: f64) -> Option<f64> {
        self.info(id)
            .map(|p| ((plain - p.min) / (p.max - p.min).abs().max(f64::EPSILON)).clamp(0.0, 1.0))
    }

    /// Applies pending parameter changes outside `process`.
    fn flush(&mut self) {
        if self.params_ext.is_null() || self.processing {
            return;
        }
        let Some(flush) = (unsafe { (*self.params_ext).flush }) else {
            return;
        };
        self.inputs.clear();
        self.send_pending();
        self.outputs.clear();
        unsafe { flush(self.plugin, self.inputs.as_clap(), self.outputs.as_clap()) };
        self.convert_outputs();
    }

    /// Queues the pending parameter changes for the plugin. Keeps the list's
    /// storage: this and `set_param` run on the audio thread.
    fn send_pending(&mut self) {
        let mut pending = std::mem::take(&mut self.pending);
        for (id, v) in pending.drain(..) {
            if let Some(plain) = self.to_plain(id, v) {
                self.inputs.push_param(0, id, plain);
            }
        }
        self.pending = pending;
    }

    fn convert_outputs(&mut self) {
        let params = &self.params;
        self.outputs
            .convert(|id, plain| match params.iter().find(|p| p.host.id == id) {
                Some(p) => {
                    ((plain - p.min) / (p.max - p.min).abs().max(f64::EPSILON)).clamp(0.0, 1.0)
                }
                None => plain,
            });
    }

    fn stop(&mut self) {
        if self.processing {
            unsafe { (*self.plugin).stop_processing.map(|s| s(self.plugin)) };
            self.processing = false;
        }
    }
}

impl HostedPlugin for ClapPlugin {
    fn description(&self) -> &PluginDescription {
        &self.description
    }

    fn channels(&self) -> (usize, usize, usize) {
        self.channels
    }

    fn params(&self) -> Vec<HostParam> {
        self.params.iter().map(|p| p.host.clone()).collect()
    }

    fn param(&self, id: u32) -> Option<f64> {
        if self.params_ext.is_null() {
            return None;
        }
        let mut value = 0.0;
        let ok = unsafe {
            (*self.params_ext)
                .get_value
                .is_some_and(|g| g(self.plugin, id, &mut value))
        };
        ok.then(|| self.to_normalized(id, value)).flatten()
    }

    fn set_param(&mut self, id: u32, value: f64) {
        self.pending.push((id, value));
        if self.active.is_none() {
            self.flush();
        }
    }

    fn param_text(&self, id: u32, value: f64) -> Option<String> {
        let plain = self.to_plain(id, value)?;
        let mut buf = [0 as c_char; 256];
        let ok = unsafe {
            (*self.params_ext)
                .value_to_text
                .is_some_and(|f| f(self.plugin, id, plain, buf.as_mut_ptr(), buf.len() as u32))
        };
        ok.then(|| string(buf.as_ptr()))
    }

    fn activate(&mut self, sample_rate: f64, max_frames: usize) -> Result<(), HostError> {
        self.deactivate();
        let ok = unsafe {
            (*self.plugin)
                .activate
                .is_some_and(|a| a(self.plugin, sample_rate, 1, max_frames as u32))
        };
        if !ok {
            return Err(err(format!(
                "{} refused to activate at {sample_rate} Hz",
                self.description.name
            )));
        }
        self.active = Some((sample_rate, max_frames));
        Ok(())
    }

    fn deactivate(&mut self) {
        self.stop();
        if self.active.take().is_some() {
            unsafe { (*self.plugin).deactivate.map(|d| d(self.plugin)) };
        }
    }

    fn latency(&self) -> u32 {
        if self.latency_ext.is_null() {
            return 0;
        }
        unsafe { (*self.latency_ext).get.map_or(0, |g| g(self.plugin)) }
    }

    fn process(
        &mut self,
        buffers: ProcessBuffers<'_, '_>,
        events: &[Event],
        transport: Transport,
    ) -> Result<(), HostError> {
        let Some((sample_rate, max)) = self.active else {
            return Err(err("not active"));
        };
        if buffers.frames > max {
            return Err(err(format!(
                "block of {} frames exceeds the maximum of {max}",
                buffers.frames
            )));
        }
        AUDIO_THREAD.with(|t| t.set(true));
        if !self.processing {
            self.processing = unsafe {
                (*self.plugin)
                    .start_processing
                    .is_some_and(|s| s(self.plugin))
            };
        }

        self.inputs.clear();
        self.send_pending();
        for e in events {
            self.inputs.push_event(e);
        }
        self.outputs.clear();

        // Channel tables on the stack: no allocation on the audio thread.
        const MAX: usize = ichos_core::MAX_CHANNELS;
        let mut in_ptrs = [std::ptr::null_mut::<f32>(); MAX];
        let mut side_ptrs = [std::ptr::null_mut::<f32>(); MAX];
        let mut out_ptrs = [std::ptr::null_mut::<f32>(); MAX];
        let fill = |dst: &mut [*mut f32; MAX], src: &mut dyn Iterator<Item = *mut f32>| {
            let mut n = 0;
            for (d, s) in dst.iter_mut().zip(src) {
                *d = s;
                n += 1;
            }
            n
        };
        let n_in = fill(
            &mut in_ptrs,
            &mut buffers.inputs.iter().map(|c| c.as_ptr() as *mut f32),
        );
        let n_side = fill(
            &mut side_ptrs,
            &mut buffers.sidechain.iter().map(|c| c.as_ptr() as *mut f32),
        );
        let n_out = fill(
            &mut out_ptrs,
            &mut buffers.outputs.iter_mut().map(|c| c.as_mut_ptr()),
        );
        let buffer = |ptrs: &mut [*mut f32; MAX], n: usize| clap_audio_buffer {
            data32: ptrs.as_mut_ptr(),
            data64: std::ptr::null_mut(),
            channel_count: n as u32,
            latency: 0,
            constant_mask: 0,
        };
        let empty = clap_audio_buffer {
            data32: std::ptr::null_mut(),
            data64: std::ptr::null_mut(),
            channel_count: 0,
            latency: 0,
            constant_mask: 0,
        };
        let mut ins = [empty, empty];
        let mut n_ports = 0;
        if self.channels.0 > 0 {
            ins[n_ports] = buffer(&mut in_ptrs, n_in);
            n_ports += 1;
        }
        if self.channels.1 > 0 {
            ins[n_ports] = buffer(&mut side_ptrs, n_side);
            n_ports += 1;
        }
        let mut outs = [buffer(&mut out_ptrs, n_out)];
        let clap_transport = clap_transport(transport, sample_rate);
        let process = clap_process {
            steady_time: self.steady_time,
            frames_count: buffers.frames as u32,
            transport: &clap_transport,
            audio_inputs: ins.as_ptr(),
            audio_outputs: outs.as_mut_ptr(),
            audio_inputs_count: n_ports as u32,
            audio_outputs_count: outs.len() as u32,
            in_events: self.inputs.as_clap(),
            out_events: self.outputs.as_clap(),
        };
        let status = unsafe {
            (*self.plugin)
                .process
                .map_or(CLAP_PROCESS_ERROR, |p| p(self.plugin, &process))
        };
        self.steady_time += buffers.frames as i64;
        AUDIO_THREAD.with(|t| t.set(false));
        self.convert_outputs();
        if status == CLAP_PROCESS_ERROR {
            Err(err("the plugin reported a processing error"))
        } else {
            Ok(())
        }
    }

    fn output_events(&self) -> &[Event] {
        self.outputs.events()
    }

    fn take_param_changes(&mut self) -> Vec<ParamChange> {
        self.outputs.take_param_changes()
    }

    fn save_state(&mut self) -> Result<Vec<u8>, HostError> {
        if self.state_ext.is_null() {
            return Ok(Vec::new());
        }
        let mut data: Vec<u8> = Vec::new();
        unsafe extern "C" fn write(s: *const clap_ostream, buf: *const c_void, n: u64) -> i64 {
            let data = unsafe { &mut *((*s).ctx as *mut Vec<u8>) };
            data.extend_from_slice(unsafe {
                std::slice::from_raw_parts(buf as *const u8, n as usize)
            });
            n as i64
        }
        let stream = clap_ostream {
            ctx: (&mut data as *mut Vec<u8>).cast(),
            write: Some(write),
        };
        let ok = unsafe {
            (*self.state_ext)
                .save
                .is_some_and(|s| s(self.plugin, &stream))
        };
        if ok {
            Ok(data)
        } else {
            Err(err("the plugin couldn't save its state"))
        }
    }

    fn load_state(&mut self, state: &[u8]) -> Result<(), HostError> {
        if self.state_ext.is_null() {
            return Err(err("the plugin has no state"));
        }
        struct Cursor<'a>(&'a [u8], usize);
        unsafe extern "C" fn read(s: *const clap_istream, buf: *mut c_void, n: u64) -> i64 {
            let c = unsafe { &mut *((*s).ctx as *mut Cursor<'_>) };
            let count = (n as usize).min(c.0.len() - c.1);
            unsafe { std::ptr::copy_nonoverlapping(c.0[c.1..].as_ptr(), buf as *mut u8, count) };
            c.1 += count;
            count as i64
        }
        let mut cursor = Cursor(state, 0);
        let stream = clap_istream {
            ctx: (&mut cursor as *mut Cursor<'_>).cast(),
            read: Some(read),
        };
        let ok = unsafe {
            (*self.state_ext)
                .load
                .is_some_and(|l| l(self.plugin, &stream))
        };
        if ok {
            Ok(())
        } else {
            Err(err("the plugin rejected the state"))
        }
    }

    fn has_editor(&self) -> bool {
        !self.gui_ext.is_null()
            && unsafe {
                (*self.gui_ext)
                    .is_api_supported
                    .is_some_and(|f| f(self.plugin, api().as_ptr(), false))
            }
    }

    fn open_editor(&mut self, parent: ParentWindow) -> Result<(u32, u32), EditorError> {
        if !self.has_editor() {
            return Err(EditorError("this plugin has no editor".into()));
        }
        self.close_editor();
        let gui = unsafe { &*self.gui_ext };
        unsafe {
            if !gui
                .create
                .is_some_and(|c| c(self.plugin, api().as_ptr(), false))
            {
                return Err(EditorError("the plugin couldn't create its editor".into()));
            }
            self.gui_open = true;
            let specific = match parent {
                ParentWindow::X11(id) => clap_window_handle { x11: id as _ },
                ParentWindow::AppKit(view) => clap_window_handle { cocoa: view },
                ParentWindow::Win32(hwnd) => clap_window_handle { win32: hwnd },
                _ => return Err(EditorError("this window system isn't supported".into())),
            };
            let window = clap_window {
                api: api().as_ptr(),
                specific,
            };
            if !gui.set_parent.is_some_and(|s| s(self.plugin, &window)) {
                self.close_editor();
                return Err(EditorError("the plugin refused the parent window".into()));
            }
            gui.show.map(|s| s(self.plugin));
            let (mut w, mut h) = (0, 0);
            gui.get_size.map(|g| g(self.plugin, &mut w, &mut h));
            Ok((w, h))
        }
    }

    fn close_editor(&mut self) {
        if self.gui_open {
            unsafe { (*self.gui_ext).destroy.map(|d| d(self.plugin)) };
            self.gui_open = false;
        }
    }

    fn can_resize_editor(&self) -> bool {
        self.gui_open && unsafe { (*self.gui_ext).can_resize.is_some_and(|f| f(self.plugin)) }
    }

    fn resize_editor(&mut self, width: u32, height: u32) -> Option<(u32, u32)> {
        if !self.can_resize_editor() {
            return None;
        }
        let gui = unsafe { &*self.gui_ext };
        let (mut w, mut h) = (width, height);
        unsafe {
            if !gui
                .adjust_size
                .is_some_and(|a| a(self.plugin, &mut w, &mut h))
            {
                return None;
            }
            gui.set_size
                .is_some_and(|s| s(self.plugin, w, h))
                .then_some((w, h))
        }
    }

    fn idle(&mut self) {
        if self.host.callback.swap(false, Ordering::AcqRel) {
            unsafe { (*self.plugin).on_main_thread.map(|f| f(self.plugin)) };
        }
        if self.host.rescan.swap(false, Ordering::AcqRel) {
            self.read_params();
        }
        if self.host.flush.swap(false, Ordering::AcqRel) && self.active.is_none() {
            self.flush();
        }
        if self.host.restart.swap(false, Ordering::AcqRel) {
            if let Some((rate, max)) = self.active {
                let _ = self.activate(rate, max);
            }
        }
    }
}

impl Drop for ClapPlugin {
    fn drop(&mut self) {
        self.close_editor();
        self.deactivate();
        unsafe { (*self.plugin).destroy.map(|d| d(self.plugin)) };
    }
}

fn api() -> &'static CStr {
    if cfg!(target_os = "macos") {
        CLAP_WINDOW_API_COCOA
    } else if cfg!(target_os = "windows") {
        CLAP_WINDOW_API_WIN32
    } else {
        CLAP_WINDOW_API_X11
    }
}

fn clap_transport(t: Transport, sample_rate: f64) -> clap_event_transport {
    let mut flags = 0;
    if t.playing {
        flags |= CLAP_TRANSPORT_IS_PLAYING;
    }
    if t.recording {
        flags |= CLAP_TRANSPORT_IS_RECORDING;
    }
    if t.tempo.is_some() {
        flags |= CLAP_TRANSPORT_HAS_TEMPO;
    }
    if t.time_signature.is_some() {
        flags |= CLAP_TRANSPORT_HAS_TIME_SIGNATURE;
    }
    if t.position_beats.is_some() {
        flags |= CLAP_TRANSPORT_HAS_BEATS_TIMELINE;
    }
    if t.position_samples.is_some() {
        flags |= CLAP_TRANSPORT_HAS_SECONDS_TIMELINE;
    }
    let (num, denom) = t.time_signature.unwrap_or((4, 4));
    clap_event_transport {
        header: clap_event_header {
            size: std::mem::size_of::<clap_event_transport>() as u32,
            time: 0,
            space_id: CLAP_CORE_EVENT_SPACE_ID,
            type_: CLAP_EVENT_TRANSPORT,
            flags: 0,
        },
        flags,
        song_pos_beats: (t.position_beats.unwrap_or(0.0) * CLAP_BEATTIME_FACTOR as f64) as i64,
        song_pos_seconds: (t.position_samples.unwrap_or(0) as f64 / sample_rate
            * CLAP_SECTIME_FACTOR as f64) as i64,
        tempo: t.tempo.unwrap_or(120.0),
        tempo_inc: 0.0,
        loop_start_beats: 0,
        loop_end_beats: 0,
        loop_start_seconds: 0,
        loop_end_seconds: 0,
        bar_start: 0,
        bar_number: 0,
        tsig_num: num,
        tsig_denom: denom,
    }
}
