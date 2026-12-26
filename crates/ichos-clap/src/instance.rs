use crate::events::{read_input_events, write_output_events};
use crate::util::SendPtr;
use crate::{params, state};
use clap_sys::audio_buffer::clap_audio_buffer;
use clap_sys::events::{clap_event_transport, *};
use clap_sys::ext::ambisonic::{
    CLAP_EXT_AMBISONIC, CLAP_EXT_AMBISONIC_COMPAT, clap_plugin_ambisonic,
};
use clap_sys::ext::audio_ports::*;
use clap_sys::ext::latency::{CLAP_EXT_LATENCY, clap_host_latency, clap_plugin_latency};
use clap_sys::ext::note_name::{CLAP_EXT_NOTE_NAME, clap_host_note_name, clap_plugin_note_name};
use clap_sys::ext::note_ports::*;
use clap_sys::ext::param_indication::{
    CLAP_EXT_PARAM_INDICATION, CLAP_EXT_PARAM_INDICATION_COMPAT, clap_plugin_param_indication,
};
use clap_sys::ext::params::{
    CLAP_EXT_PARAMS, CLAP_PARAM_RESCAN_VALUES, clap_host_params, clap_plugin_params,
};
use clap_sys::ext::preset_load::{
    CLAP_EXT_PRESET_LOAD, CLAP_EXT_PRESET_LOAD_COMPAT, clap_plugin_preset_load,
};
use clap_sys::ext::remote_controls::{
    CLAP_EXT_REMOTE_CONTROLS, CLAP_EXT_REMOTE_CONTROLS_COMPAT, clap_plugin_remote_controls,
};
use clap_sys::ext::render::{
    CLAP_EXT_RENDER, CLAP_RENDER_OFFLINE, CLAP_RENDER_REALTIME, clap_plugin_render,
    clap_plugin_render_mode,
};
use clap_sys::ext::state::{CLAP_EXT_STATE, clap_plugin_state};
use clap_sys::ext::surround::{CLAP_EXT_SURROUND, CLAP_EXT_SURROUND_COMPAT, clap_plugin_surround};
use clap_sys::ext::tail::{CLAP_EXT_TAIL, clap_plugin_tail};
use clap_sys::ext::voice_info::{
    CLAP_EXT_VOICE_INFO, clap_host_voice_info, clap_plugin_voice_info,
};
use clap_sys::fixedpoint::{CLAP_BEATTIME_FACTOR, CLAP_SECTIME_FACTOR};
use clap_sys::host::clap_host;
use clap_sys::id::CLAP_INVALID_ID;
use clap_sys::plugin::{clap_plugin, clap_plugin_descriptor};
use clap_sys::process::*;
use ichos_core::wrapper::{
    HostPage, ParamTable, Shell, Timing, WrapperParams, host_pages, report_crashes,
};
use ichos_core::{
    Editor, NoteNames, Plugin, PluginState, ProcessStatus, QueuedHost, Tail, Transport,
};
use std::ffi::{CStr, c_char, c_void};
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, OnceLock};

/// Host extension pointers, read once in `init`.
#[derive(Clone, Copy)]
pub(crate) struct HostExts {
    pub params: SendPtr<clap_host_params>,
    pub latency: SendPtr<clap_host_latency>,
    pub note_name: SendPtr<clap_host_note_name>,
    pub voice_info: SendPtr<clap_host_voice_info>,
}

/// What to tell the host on the main thread, the next time it calls there.
#[derive(Default)]
pub(crate) struct News {
    pub note_names: AtomicBool,
    pub voices: AtomicBool,
}

/// One plugin instance. `#[repr(C)]` with `clap_plugin` first so the host's
/// `*const clap_plugin` is also a pointer to this.
#[repr(C)]
pub(crate) struct Instance<P: Plugin> {
    pub clap: clap_plugin,
    pub host: SendPtr<clap_host>,
    pub host_exts: OnceLock<HostExts>,
    pub table: OnceLock<Arc<ParamTable>>,
    pub params: OnceLock<Arc<WrapperParams<P::Params>>>,
    pub shell: Mutex<Option<Shell<P>>>,
    /// The shell's latency and tail, readable while it's busy.
    pub timing: OnceLock<Arc<Timing>>,
    /// The host is exporting rather than playing live.
    pub offline: AtomicBool,
    pub editor: Mutex<Option<Box<dyn Editor>>>,
    pub gui_host: OnceLock<Arc<QueuedHost>>,
    /// The plugin's own saved state ([`Plugin::state`]).
    pub state: OnceLock<Option<Arc<dyn PluginState>>>,
    /// Knob pages for hardware controllers.
    pub pages: OnceLock<Vec<HostPage>>,
    pub note_names: OnceLock<Option<Arc<NoteNames>>>,
    pub news: Arc<News>,
    pub gui: Mutex<crate::gui::GuiState>,
    // Extension vtables live here because generic statics aren't possible.
    pub ext_params: clap_plugin_params,
    pub ext_state: clap_plugin_state,
    pub ext_audio_ports: clap_plugin_audio_ports,
    pub ext_note_ports: clap_plugin_note_ports,
    pub ext_latency: clap_plugin_latency,
    pub ext_tail: clap_plugin_tail,
    pub ext_render: clap_plugin_render,
    pub ext_remote_controls: clap_plugin_remote_controls,
    pub ext_note_name: clap_plugin_note_name,
    pub ext_voice_info: clap_plugin_voice_info,
    pub ext_param_indication: clap_plugin_param_indication,
    pub ext_gui: clap_sys::ext::gui::clap_plugin_gui,
    pub ext_preset_load: clap_plugin_preset_load,
    pub ext_surround: clap_sys::ext::surround::clap_plugin_surround,
    pub ext_ambisonic: clap_sys::ext::ambisonic::clap_plugin_ambisonic,
}

/// Runs `f` with the instance behind `plugin`, or returns `default` if the
/// pointer is null or `f` panics. Panics must never cross into the host.
pub(crate) fn with<P: Plugin, R>(
    plugin: *const clap_plugin,
    default: R,
    f: impl FnOnce(&Instance<P>) -> R,
) -> R {
    if plugin.is_null() {
        return default;
    }
    // SAFETY: CLAP passes back the pointer we returned from `create`, which
    // points at the first field of a live `Instance<P>`.
    let instance = unsafe { &*(plugin as *const Instance<P>) };
    catch_unwind(AssertUnwindSafe(|| f(instance))).unwrap_or(default)
}

impl<P: Plugin> Instance<P> {
    pub fn create(
        host: *const clap_host,
        descriptor: *const clap_plugin_descriptor,
    ) -> *const clap_plugin {
        let instance = Box::new(Instance::<P> {
            clap: clap_plugin {
                desc: descriptor,
                plugin_data: std::ptr::null_mut(),
                init: Some(Self::init),
                destroy: Some(Self::destroy),
                activate: Some(Self::activate),
                deactivate: Some(Self::deactivate),
                start_processing: Some(Self::start_processing),
                stop_processing: Some(Self::stop_processing),
                reset: Some(Self::reset),
                process: Some(Self::process),
                get_extension: Some(Self::get_extension),
                on_main_thread: Some(Self::on_main_thread),
            },
            host: SendPtr(host),
            host_exts: OnceLock::new(),
            table: OnceLock::new(),
            params: OnceLock::new(),
            shell: Mutex::new(None),
            timing: OnceLock::new(),
            offline: AtomicBool::new(false),
            editor: Mutex::new(None),
            gui_host: OnceLock::new(),
            state: OnceLock::new(),
            pages: OnceLock::new(),
            note_names: OnceLock::new(),
            news: Arc::default(),
            gui: Mutex::new(crate::gui::GuiState::default()),
            ext_params: params::vtable::<P>(),
            ext_state: clap_plugin_state {
                save: Some(state::save::<P>),
                load: Some(state::load::<P>),
            },
            ext_audio_ports: clap_plugin_audio_ports {
                count: Some(Self::audio_ports_count),
                get: Some(Self::audio_ports_get),
            },
            ext_note_ports: clap_plugin_note_ports {
                count: Some(Self::note_ports_count),
                get: Some(Self::note_ports_get),
            },
            ext_latency: clap_plugin_latency {
                get: Some(Self::latency),
            },
            ext_tail: clap_plugin_tail {
                get: Some(Self::tail),
            },
            ext_render: clap_plugin_render {
                has_hard_realtime_requirement: Some(Self::needs_realtime),
                set: Some(Self::set_render_mode),
            },
            ext_remote_controls: crate::remote::vtable::<P>(),
            ext_note_name: crate::notes::vtable::<P>(),
            ext_voice_info: crate::voices::vtable::<P>(),
            ext_param_indication: crate::indication::vtable::<P>(),
            ext_gui: crate::gui::vtable::<P>(),
            ext_surround: crate::surround::surround_vtable::<P>(),
            ext_ambisonic: crate::surround::ambisonic_vtable::<P>(),
            ext_preset_load: clap_plugin_preset_load {
                from_location: Some(crate::presets::from_location::<P>),
            },
        });
        let raw = Box::into_raw(instance);
        // SAFETY: just allocated.
        unsafe { (*raw).clap.plugin_data = raw.cast() };
        raw as *const clap_plugin
    }

    pub fn table(&self) -> Option<&Arc<ParamTable>> {
        self.table.get()
    }

    pub fn note_names(&self) -> Option<&NoteNames> {
        self.note_names.get().and_then(|n| n.as_deref())
    }

    pub fn custom_state(&self) -> Option<&dyn PluginState> {
        self.state.get().and_then(|s| s.as_deref())
    }

    /// Tells the host every parameter value may have changed (state or preset
    /// loaded). Main thread.
    pub fn rescan_param_values(&self) {
        if let Some(exts) = self.host_exts.get() {
            let hp = exts.params.0;
            if !hp.is_null() {
                if let Some(rescan) = unsafe { (*hp).rescan } {
                    unsafe { rescan(self.host.0, CLAP_PARAM_RESCAN_VALUES) };
                }
            }
        }
    }

    /// Has the host deactivate and activate the plugin, the only time CLAP
    /// lets the latency change. Any thread.
    fn request_restart(&self) {
        let host = self.host.0;
        unsafe {
            if let Some(restart) = (*host).request_restart {
                restart(host);
            }
        }
    }

    /// Main thread, during `activate`.
    fn tell_latency_changed(&self) {
        let ext = self
            .host_exts
            .get()
            .map_or(std::ptr::null(), |e| e.latency.0);
        if !ext.is_null() {
            if let Some(changed) = unsafe { (*ext).changed } {
                unsafe { changed(self.host.0) };
            }
        }
    }

    /// Asks the host for an extension by ID.
    pub(crate) unsafe fn host_extension<T>(&self, id: &CStr) -> SendPtr<T> {
        let host = self.host.0;
        let ptr = unsafe {
            (*host)
                .get_extension
                .map_or(std::ptr::null(), |f| f(host, id.as_ptr()))
        };
        SendPtr(ptr.cast())
    }

    unsafe extern "C" fn init(plugin: *const clap_plugin) -> bool {
        with::<P, _>(plugin, false, |this| {
            let exts = HostExts {
                params: unsafe { this.host_extension(CLAP_EXT_PARAMS) },
                latency: unsafe { this.host_extension(CLAP_EXT_LATENCY) },
                note_name: unsafe { this.host_extension(CLAP_EXT_NOTE_NAME) },
                voice_info: unsafe { this.host_extension(CLAP_EXT_VOICE_INFO) },
            };
            let _ = this.host_exts.set(exts);

            report_crashes(P::INFO, "CLAP");
            let mut plugin = P::default();
            let (table, params) = ParamTable::for_plugin(plugin.params());
            let table = Arc::new(table);
            let editor = plugin.editor();
            let _ = this.state.set(plugin.state());
            let names = plugin.note_names();
            if let Some(names) = &names {
                let (host, news) = (this.host, this.news.clone());
                names.listen(Some(Box::new(move || {
                    news.note_names.store(true, Ordering::Relaxed);
                    unsafe { request_callback(host) };
                })));
            }
            let _ = this.note_names.set(names);
            let _ = this.pages.set(host_pages(plugin.control_pages(), &table));

            let (host, host_params) = (this.host, exts.params);
            let mut gui_host = QueuedHost::new(move || {
                // Thread-safe in CLAP: lets the host call params.flush or process.
                let hp = host_params.get();
                if !hp.is_null() {
                    unsafe {
                        if let Some(flush) = (*hp).request_flush {
                            flush(host.get());
                        }
                    }
                }
            });
            if P::INFO.wants_midi {
                gui_host = gui_host.with_midi_map(table.midi_map().clone());
            }
            gui_host = gui_host
                .with_presets(table.preset_sync().clone())
                .with_process_load(table.process_load().clone())
                .with_param_marks(table.param_marks().clone());
            let gui_host = Arc::new(gui_host);

            let _ = this.table.set(table.clone());
            let _ = this.params.set(params);
            let _ = this.gui_host.set(gui_host);
            *this.editor.lock().unwrap_or_else(|e| e.into_inner()) = editor;
            let shell = Shell::new(plugin, table);
            let _ = this.timing.set(shell.timing().clone());
            *this.shell.lock().unwrap_or_else(|e| e.into_inner()) = Some(shell);
            true
        })
    }

    unsafe extern "C" fn destroy(plugin: *const clap_plugin) {
        if plugin.is_null() {
            return;
        }
        // SAFETY: created by Box::into_raw in `create`; the host calls destroy once.
        let instance = unsafe { Box::from_raw(plugin as *mut Instance<P>) };
        // the names may outlive the plugin (on a loader's thread, say), but
        // the host may not
        if let Some(names) = instance.note_names() {
            names.listen(None);
        }
        let _ = catch_unwind(AssertUnwindSafe(move || drop(instance)));
    }

    unsafe extern "C" fn activate(
        plugin: *const clap_plugin,
        sample_rate: f64,
        _min: u32,
        max: u32,
    ) -> bool {
        with::<P, _>(plugin, false, |this| {
            let mut guard = this.shell.lock().unwrap_or_else(|e| e.into_inner());
            let Some(shell) = guard.as_mut() else {
                return false;
            };
            let first = shell.config().is_none();
            let before = shell.timing().prepared_latency();
            let realtime = !this.offline.load(Ordering::Relaxed);
            if !shell.prepare(sample_rate, max as usize, realtime) {
                return false;
            }
            let changed = !first && shell.timing().prepared_latency() != before;
            // not held while calling the host, which may call straight back
            drop(guard);
            if changed {
                this.tell_latency_changed();
            }
            true
        })
    }

    unsafe extern "C" fn deactivate(_: *const clap_plugin) {}

    unsafe extern "C" fn start_processing(_: *const clap_plugin) -> bool {
        true
    }

    unsafe extern "C" fn stop_processing(_: *const clap_plugin) {}

    unsafe extern "C" fn reset(plugin: *const clap_plugin) {
        with::<P, _>(plugin, (), |this| {
            if let Ok(mut shell) = this.shell.try_lock() {
                if let Some(s) = shell.as_mut() {
                    s.reset();
                }
            }
        })
    }

    unsafe extern "C" fn on_main_thread(plugin: *const clap_plugin) {
        with::<P, _>(plugin, (), |this| {
            let Some(exts) = this.host_exts.get() else {
                return;
            };
            if this.news.note_names.swap(false, Ordering::Relaxed) {
                if let Some(ext) = unsafe { exts.note_name.0.as_ref() } {
                    if let Some(changed) = ext.changed {
                        unsafe { changed(this.host.0) };
                    }
                }
            }
            if this.news.voices.swap(false, Ordering::Relaxed) {
                if let Some(ext) = unsafe { exts.voice_info.0.as_ref() } {
                    if let Some(changed) = ext.changed {
                        unsafe { changed(this.host.0) };
                    }
                }
            }
        })
    }

    unsafe extern "C" fn get_extension(
        plugin: *const clap_plugin,
        id: *const c_char,
    ) -> *const c_void {
        if id.is_null() {
            return std::ptr::null();
        }
        let id = unsafe { CStr::from_ptr(id) };
        with::<P, _>(plugin, std::ptr::null(), |this| {
            let info = P::INFO;
            if id == CLAP_EXT_PARAMS {
                (&this.ext_params as *const clap_plugin_params).cast()
            } else if id == CLAP_EXT_STATE {
                (&this.ext_state as *const clap_plugin_state).cast()
            } else if id == CLAP_EXT_AUDIO_PORTS {
                (&this.ext_audio_ports as *const clap_plugin_audio_ports).cast()
            } else if id == CLAP_EXT_NOTE_PORTS && (info.wants_midi || info.produces_midi) {
                (&this.ext_note_ports as *const clap_plugin_note_ports).cast()
            } else if id == CLAP_EXT_LATENCY {
                (&this.ext_latency as *const clap_plugin_latency).cast()
            } else if id == CLAP_EXT_TAIL {
                (&this.ext_tail as *const clap_plugin_tail).cast()
            } else if id == CLAP_EXT_RENDER {
                (&this.ext_render as *const clap_plugin_render).cast()
            } else if id == CLAP_EXT_REMOTE_CONTROLS || id == CLAP_EXT_REMOTE_CONTROLS_COMPAT {
                (&this.ext_remote_controls as *const clap_plugin_remote_controls).cast()
            } else if id == CLAP_EXT_NOTE_NAME && this.note_names().is_some() {
                (&this.ext_note_name as *const clap_plugin_note_name).cast()
            } else if id == CLAP_EXT_VOICE_INFO
                && this.timing.get().is_some_and(|t| t.voices().is_some())
            {
                (&this.ext_voice_info as *const clap_plugin_voice_info).cast()
            } else if id == CLAP_EXT_PARAM_INDICATION || id == CLAP_EXT_PARAM_INDICATION_COMPAT {
                (&this.ext_param_indication as *const clap_plugin_param_indication).cast()
            } else if id == CLAP_EXT_PRESET_LOAD || id == CLAP_EXT_PRESET_LOAD_COMPAT {
                (&this.ext_preset_load as *const clap_plugin_preset_load).cast()
            } else if (id == CLAP_EXT_SURROUND || id == CLAP_EXT_SURROUND_COMPAT)
                && crate::surround::has_surround::<P>()
            {
                (&this.ext_surround as *const clap_plugin_surround).cast()
            } else if (id == CLAP_EXT_AMBISONIC || id == CLAP_EXT_AMBISONIC_COMPAT)
                && crate::surround::has_ambisonic::<P>()
            {
                (&this.ext_ambisonic as *const clap_plugin_ambisonic).cast()
            } else {
                crate::instance::gui_extension(this, id)
            }
        })
    }

    unsafe extern "C" fn process(
        plugin: *const clap_plugin,
        process: *const clap_process,
    ) -> clap_process_status {
        if process.is_null() {
            return CLAP_PROCESS_ERROR;
        }
        with::<P, _>(plugin, CLAP_PROCESS_ERROR, |this| {
            let process = unsafe { &*process };
            let Ok(mut guard) = this.shell.try_lock() else {
                unsafe { silence_outputs(process) };
                return CLAP_PROCESS_CONTINUE;
            };
            let Some(shell) = guard.as_mut() else {
                return CLAP_PROCESS_ERROR;
            };
            let host_frames = process.frames_count as usize;
            // a host running in double precision hands over 64-bit buffers
            let frames = if unsafe { uses_f64(process) } {
                shell.begin_f64(host_frames)
            } else {
                shell.begin(host_frames)
            };

            unsafe { read_inputs(process, shell, frames) };
            unsafe { read_input_events(process.in_events, shell) };
            let transport = unsafe {
                transport(
                    process.transport,
                    shell.config().map_or(48_000.0, |c| c.sample_rate),
                )
            };
            shell.set_realtime(!this.offline.load(Ordering::Relaxed));
            let status = shell.run(transport);
            if shell.latency_moved() {
                this.request_restart();
            }
            if shell.voices_changed() {
                this.news.voices.store(true, Ordering::Relaxed);
                unsafe { request_callback(this.host) };
            }
            unsafe { write_outputs(process, shell, host_frames) };
            unsafe { write_output_events(process.out_events, shell, this.gui_host.get()) };

            match status {
                ProcessStatus::Sleep if P::INFO.kind == ichos_core::PluginKind::Effect => {
                    CLAP_PROCESS_CONTINUE_IF_NOT_QUIET
                }
                ProcessStatus::Sleep => CLAP_PROCESS_SLEEP,
                _ => CLAP_PROCESS_CONTINUE,
            }
        })
    }

    unsafe extern "C" fn latency(plugin: *const clap_plugin) -> u32 {
        with::<P, _>(plugin, 0, |this| {
            this.timing.get().map_or(0, |t| t.prepared_latency())
        })
    }

    unsafe extern "C" fn tail(plugin: *const clap_plugin) -> u32 {
        with::<P, _>(plugin, 0, |this| {
            match this.timing.get().map(|t| t.tail()).unwrap_or_default() {
                Tail::None => 0,
                Tail::Samples(n) => n.min(i32::MAX as u32 - 1),
                Tail::Infinite => u32::MAX,
            }
        })
    }

    /// Only for plugins tied to hardware, say, that can't render faster.
    unsafe extern "C" fn needs_realtime(_: *const clap_plugin) -> bool {
        false
    }

    unsafe extern "C" fn set_render_mode(
        plugin: *const clap_plugin,
        mode: clap_plugin_render_mode,
    ) -> bool {
        with::<P, _>(plugin, false, |this| {
            if mode != CLAP_RENDER_REALTIME && mode != CLAP_RENDER_OFFLINE {
                return false;
            }
            this.offline
                .store(mode == CLAP_RENDER_OFFLINE, Ordering::Relaxed);
            true
        })
    }

    fn input_ports() -> u32 {
        (P::INFO.input_channels > 0) as u32 + (P::INFO.sidechain_channels > 0) as u32
    }

    unsafe extern "C" fn audio_ports_count(_: *const clap_plugin, is_input: bool) -> u32 {
        if is_input {
            Self::input_ports()
        } else {
            (P::INFO.output_channels > 0) as u32
        }
    }

    unsafe extern "C" fn audio_ports_get(
        _: *const clap_plugin,
        index: u32,
        is_input: bool,
        info: *mut clap_audio_port_info,
    ) -> bool {
        if info.is_null() {
            return false;
        }
        let i = P::INFO;
        let (id, name, channels, main) = match (is_input, index) {
            (true, 0) if i.input_channels > 0 => (0, "Input", i.input_channels, true),
            (true, 0) | (true, 1)
                if i.sidechain_channels > 0 && index == Self::input_ports() - 1 =>
            {
                (1, "Sidechain", i.sidechain_channels, false)
            }
            (false, 0) if i.output_channels > 0 => (0, "Output", i.output_channels, true),
            _ => return false,
        };
        let info = unsafe { &mut *info };
        info.id = id;
        crate::util::write_cstr(&mut info.name, name);
        info.flags = if main { CLAP_AUDIO_PORT_IS_MAIN } else { 0 };
        // 64-bit audio is welcome: plugins with `DOUBLE_PRECISION` process it
        // as is, others through f32
        info.flags |= CLAP_AUDIO_PORT_SUPPORTS_64BITS;
        if P::DOUBLE_PRECISION {
            info.flags |= CLAP_AUDIO_PORT_PREFERS_64BITS;
        }
        info.channel_count = channels;
        info.port_type = crate::surround::port_type(
            crate::surround::main_layout::<P>(is_input, index),
            channels,
        );
        info.in_place_pair = CLAP_INVALID_ID;
        true
    }

    unsafe extern "C" fn note_ports_count(_: *const clap_plugin, is_input: bool) -> u32 {
        if is_input {
            P::INFO.wants_midi as u32
        } else {
            P::INFO.produces_midi as u32
        }
    }

    unsafe extern "C" fn note_ports_get(
        _: *const clap_plugin,
        index: u32,
        is_input: bool,
        info: *mut clap_note_port_info,
    ) -> bool {
        let exists = index == 0
            && if is_input {
                P::INFO.wants_midi
            } else {
                P::INFO.produces_midi
            };
        if !exists || info.is_null() {
            return false;
        }
        let info = unsafe { &mut *info };
        info.id = 0;
        info.supported_dialects =
            CLAP_NOTE_DIALECT_CLAP | CLAP_NOTE_DIALECT_MIDI | CLAP_NOTE_DIALECT_MIDI2;
        if is_input && P::INFO.note_expressions {
            info.supported_dialects |= CLAP_NOTE_DIALECT_MIDI_MPE;
        }
        info.preferred_dialect = CLAP_NOTE_DIALECT_CLAP;
        crate::util::write_cstr(
            &mut info.name,
            if is_input { "Notes In" } else { "Notes Out" },
        );
        true
    }
}

/// Asks for a call to `on_main_thread`. Any thread.
///
/// # Safety
/// `host` must be live.
unsafe fn request_callback(host: SendPtr<clap_host>) {
    let host = host.get();
    unsafe {
        if let Some(request) = (*host).request_callback {
            request(host);
        }
    }
}

/// The GUI extension, offered only when the plugin has an editor.
pub(crate) fn gui_extension<P: Plugin>(this: &Instance<P>, id: &CStr) -> *const c_void {
    let has_editor = this.editor.lock().is_ok_and(|e| e.is_some());
    if id == clap_sys::ext::gui::CLAP_EXT_GUI && has_editor {
        (&this.ext_gui as *const clap_sys::ext::gui::clap_plugin_gui).cast()
    } else {
        std::ptr::null()
    }
}

/// Copies host input (main and sidechain) into the shell.
///
/// # Safety
/// `process` must be a valid CLAP process struct for this call.
unsafe fn read_inputs<P: Plugin>(process: &clap_process, shell: &mut Shell<P>, frames: usize) {
    if process.audio_inputs.is_null() {
        return;
    }
    let inputs = unsafe {
        std::slice::from_raw_parts(process.audio_inputs, process.audio_inputs_count as usize)
    };
    let mut port = 0;
    if P::INFO.input_channels > 0 {
        if let Some(buffer) = inputs.get(port) {
            for c in 0..buffer.channel_count as usize {
                match unsafe { channel(buffer, c, frames) } {
                    Some(Channel::F32(src)) => shell.write_input(c, src),
                    Some(Channel::F64(src)) => shell.write_input(c, src),
                    None => {}
                }
            }
        }
        port += 1;
    }
    if P::INFO.sidechain_channels > 0 {
        if let Some(buffer) = inputs.get(port) {
            for c in 0..buffer.channel_count as usize {
                match unsafe { channel(buffer, c, frames) } {
                    Some(Channel::F32(src)) => shell.write_sidechain(c, src),
                    Some(Channel::F64(src)) => shell.write_sidechain(c, src),
                    None => {}
                }
            }
        }
    }
}

/// A read-only view of one host channel. The view is dropped before outputs
/// are written, so in-place buffers are never borrowed twice.
unsafe fn channel(buffer: &clap_audio_buffer, index: usize, frames: usize) -> Option<Channel<'_>> {
    if index >= buffer.channel_count as usize {
        return None;
    }
    if !buffer.data32.is_null() {
        let ptr = unsafe { *buffer.data32.add(index) };
        (!ptr.is_null()).then(|| Channel::F32(unsafe { std::slice::from_raw_parts(ptr, frames) }))
    } else if !buffer.data64.is_null() {
        let ptr = unsafe { *buffer.data64.add(index) };
        (!ptr.is_null()).then(|| Channel::F64(unsafe { std::slice::from_raw_parts(ptr, frames) }))
    } else {
        None
    }
}

/// One host channel in whichever precision the host chose.
enum Channel<'a> {
    F32(&'a [f32]),
    F64(&'a [f64]),
}

/// Whether the host's main output (or, for an effect with no outputs, its
/// input) is 64-bit.
///
/// # Safety
/// `process` must be a valid CLAP process struct for this call.
unsafe fn uses_f64(process: &clap_process) -> bool {
    let first =
        |ptr: *const clap_audio_buffer, n: u32| (!ptr.is_null() && n > 0).then(|| unsafe { &*ptr });
    first(process.audio_outputs, process.audio_outputs_count)
        .or_else(|| first(process.audio_inputs, process.audio_inputs_count))
        .is_some_and(|b| b.data32.is_null() && !b.data64.is_null())
}

unsafe fn write_outputs<P: Plugin>(process: &clap_process, shell: &Shell<P>, host_frames: usize) {
    if process.audio_outputs.is_null() {
        return;
    }
    let outputs = unsafe {
        std::slice::from_raw_parts_mut(process.audio_outputs, process.audio_outputs_count as usize)
    };
    if let Some(buffer) = outputs.first_mut() {
        buffer.constant_mask = 0;
        for c in 0..buffer.channel_count as usize {
            if !buffer.data32.is_null() {
                let ptr = unsafe { *buffer.data32.add(c) };
                if !ptr.is_null() {
                    shell.read_output(c, unsafe {
                        std::slice::from_raw_parts_mut(ptr, host_frames)
                    });
                }
            } else if !buffer.data64.is_null() {
                let ptr = unsafe { *buffer.data64.add(c) };
                if !ptr.is_null() {
                    shell.read_output(c, unsafe {
                        std::slice::from_raw_parts_mut(ptr, host_frames)
                    });
                }
            }
        }
    }
    // Any extra output ports we didn't declare: silence.
    for buffer in outputs.iter_mut().skip(1) {
        unsafe { silence_buffer(buffer, host_frames) };
    }
}

unsafe fn silence_buffer(buffer: &mut clap_audio_buffer, frames: usize) {
    buffer.constant_mask = u64::MAX;
    for c in 0..buffer.channel_count as usize {
        if !buffer.data32.is_null() {
            let ptr = unsafe { *buffer.data32.add(c) };
            if !ptr.is_null() {
                unsafe { std::slice::from_raw_parts_mut(ptr, frames) }.fill(0.0);
            }
        } else if !buffer.data64.is_null() {
            let ptr = unsafe { *buffer.data64.add(c) };
            if !ptr.is_null() {
                unsafe { std::slice::from_raw_parts_mut(ptr, frames) }.fill(0.0);
            }
        }
    }
}

unsafe fn silence_outputs(process: &clap_process) {
    if process.audio_outputs.is_null() {
        return;
    }
    let outputs = unsafe {
        std::slice::from_raw_parts_mut(process.audio_outputs, process.audio_outputs_count as usize)
    };
    for buffer in outputs {
        unsafe { silence_buffer(buffer, process.frames_count as usize) };
    }
}

unsafe fn transport(t: *const clap_event_transport, sample_rate: f64) -> Transport {
    if t.is_null() {
        return Transport::default();
    }
    let t = unsafe { &*t };
    let has = |flag| t.flags & flag != 0;
    Transport {
        playing: has(CLAP_TRANSPORT_IS_PLAYING),
        recording: has(CLAP_TRANSPORT_IS_RECORDING),
        tempo: has(CLAP_TRANSPORT_HAS_TEMPO).then_some(t.tempo),
        time_signature: has(CLAP_TRANSPORT_HAS_TIME_SIGNATURE)
            .then_some((t.tsig_num, t.tsig_denom)),
        position_samples: has(CLAP_TRANSPORT_HAS_SECONDS_TIMELINE).then(|| {
            (t.song_pos_seconds as f64 / CLAP_SECTIME_FACTOR as f64 * sample_rate).round() as i64
        }),
        position_beats: has(CLAP_TRANSPORT_HAS_BEATS_TIMELINE)
            .then_some(t.song_pos_beats as f64 / CLAP_BEATTIME_FACTOR as f64),
        bar_start_beats: has(CLAP_TRANSPORT_HAS_BEATS_TIMELINE)
            .then_some(t.bar_start as f64 / CLAP_BEATTIME_FACTOR as f64),
    }
}
