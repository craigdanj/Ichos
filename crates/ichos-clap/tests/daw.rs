//! Drives the CLAP wrapper as a DAW does, through its C interface.

#![allow(unsafe_code)]

use clap_sys::audio_buffer::clap_audio_buffer;
use clap_sys::color::clap_color;
use clap_sys::events::*;
use clap_sys::ext::gui::*;
use clap_sys::ext::latency::*;
use clap_sys::ext::note_name::*;
use clap_sys::ext::param_indication::*;
use clap_sys::ext::params::*;
use clap_sys::ext::remote_controls::*;
use clap_sys::ext::render::*;
use clap_sys::ext::voice_info::*;
use clap_sys::factory::plugin_factory::{CLAP_PLUGIN_FACTORY_ID, clap_plugin_factory};
use clap_sys::host::clap_host;
use clap_sys::id::CLAP_INVALID_ID;
use clap_sys::plugin::clap_plugin;
use clap_sys::process::clap_process;
use clap_sys::version::CLAP_VERSION;
use ichos_core::voices::VoiceInfo;
use ichos_core::{
    Automation, Buffer, ControlPage, Editor, EditorError, EditorWindow, GuiHost, NoteName,
    NoteNames, ParentWindow, Plugin, PluginInfo, ProcessConfig, ProcessContext, ProcessStatus,
};
use ichos_params::{FloatParam, FloatRange, IntParam, stable_hash};
use std::cell::RefCell;
use std::ffi::{CStr, c_char, c_void};
use std::sync::Arc;

// ---------- the plugin under test ----------

#[derive(ichos_derive::Params)]
#[params(crate = "ichos_params", version = 2)]
struct ProbeParams {
    /// How many samples late the plugin says it is.
    quality: IntParam,
    polyphony: IntParam,
    /// "wet" and 0 to 1 in version 1, percent since.
    mix: FloatParam,
}

/// Plays 1 while prepared for, or processing, an offline render: the left
/// channel for one and the right for the other.
struct Probe {
    params: Arc<ProbeParams>,
    names: Arc<NoteNames>,
    prepared_offline: bool,
}

thread_local! {
    /// The names of the last probe made on this thread, for a test to change.
    static LAST_NAMES: RefCell<Arc<NoteNames>> = RefCell::default();
}

thread_local! {
    /// What the last editor opened on this thread reaches its host with.
    static EDITOR_HOST: RefCell<Option<Arc<dyn GuiHost>>> = const { RefCell::new(None) };
}

/// An editor without a window.
struct NoEditor;

impl Editor for NoEditor {
    fn size(&self) -> (u32, u32) {
        (100, 100)
    }
    fn run_window(&mut self, _: &str, _: Arc<dyn GuiHost>) -> Result<(), EditorError> {
        Ok(())
    }
    fn attach(
        &mut self,
        _: ParentWindow,
        host: Arc<dyn GuiHost>,
        _: f64,
    ) -> Result<Box<dyn EditorWindow>, EditorError> {
        EDITOR_HOST.set(Some(host));
        Ok(Box::new(NoEditor))
    }
}

impl EditorWindow for NoEditor {
    fn size(&self) -> (u32, u32) {
        (100, 100)
    }
}

impl Default for Probe {
    fn default() -> Self {
        let linear = |max| FloatRange::Linear { min: 0.0, max };
        Self {
            params: Arc::new(ProbeParams {
                mix: FloatParam::new("mix", "Mix", 100.0, linear(100.0))
                    .with_unit(" %")
                    .renamed_from(&["wet"])
                    .rescaled_in(2, linear(2.0), |v| v * 100.0, |v| v / 100.0),
                quality: IntParam::new("quality", "Quality", 0, 0..=64),
                polyphony: IntParam::new("polyphony", "Polyphony", 8, 0..=16),
            }),
            prepared_offline: false,
            names: LAST_NAMES.with_borrow_mut(|last| {
                *last = Arc::new(NoteNames::new([NoteName::new(36, "Kick")]));
                last.clone()
            }),
        }
    }
}

impl Plugin for Probe {
    const INFO: PluginInfo = PluginInfo {
        name: "Probe",
        vendor: "Ichos",
        id: "dev.ichos.test.clap-probe",
        ..PluginInfo::instrument()
    };
    type Params = ProbeParams;
    fn params(&self) -> Arc<ProbeParams> {
        self.params.clone()
    }
    fn control_pages(&self) -> Vec<ControlPage> {
        vec![
            ControlPage::new("Main", ["quality"]),
            ControlPage::new("More", ["", "quality"]).in_section("Extra"),
        ]
    }
    fn note_names(&self) -> Option<Arc<NoteNames>> {
        Some(self.names.clone())
    }
    fn voice_info(&self) -> Option<VoiceInfo> {
        Some(VoiceInfo {
            count: self.params.polyphony.value() as u32,
            capacity: 16,
            overlapping: true,
        })
    }
    fn editor(&mut self) -> Option<Box<dyn Editor>> {
        Some(Box::new(NoEditor))
    }
    fn latency_samples(&self) -> u32 {
        self.params.quality.value() as u32
    }
    fn prepare(&mut self, config: &ProcessConfig) -> bool {
        self.prepared_offline = !config.realtime;
        true
    }
    fn process(
        &mut self,
        buffer: &mut Buffer<'_, '_>,
        context: &mut ProcessContext<'_>,
    ) -> ProcessStatus {
        buffer
            .channel_mut(0)
            .fill(self.prepared_offline as u8 as f32);
        buffer.channel_mut(1).fill(!context.realtime as u8 as f32);
        ProcessStatus::Normal
    }
}

// ---------- the DAW ----------

/// Everything the plugin asked of the host, in order.
type Calls = RefCell<Vec<&'static str>>;

struct Daw {
    calls: Box<Calls>,
    _host: Box<clap_host>,
    plugin: *const clap_plugin,
}

unsafe fn call(host: *const clap_host, what: &'static str) {
    unsafe { &*((*host).host_data as *const Calls) }
        .borrow_mut()
        .push(what);
}

unsafe extern "C" fn host_extension(_: *const clap_host, id: *const c_char) -> *const c_void {
    static LATENCY: clap_host_latency = clap_host_latency {
        changed: Some(latency_changed),
    };
    let id = unsafe { CStr::from_ptr(id) };
    static NOTE_NAME: clap_host_note_name = clap_host_note_name {
        changed: Some(names_changed),
    };
    static VOICE_INFO: clap_host_voice_info = clap_host_voice_info {
        changed: Some(voices_changed),
    };
    if id == CLAP_EXT_LATENCY {
        (&raw const LATENCY).cast()
    } else if id == CLAP_EXT_VOICE_INFO {
        (&raw const VOICE_INFO).cast()
    } else if id == CLAP_EXT_NOTE_NAME {
        (&raw const NOTE_NAME).cast()
    } else {
        std::ptr::null()
    }
}
unsafe extern "C" fn latency_changed(host: *const clap_host) {
    unsafe { call(host, "latency changed") };
}
unsafe extern "C" fn names_changed(host: *const clap_host) {
    unsafe { call(host, "note names changed") };
}
unsafe extern "C" fn voices_changed(host: *const clap_host) {
    unsafe { call(host, "voices changed") };
}
unsafe extern "C" fn callback(host: *const clap_host) {
    unsafe { call(host, "callback") };
}
unsafe extern "C" fn restart(host: *const clap_host) {
    unsafe { call(host, "restart") };
}
unsafe extern "C" fn nothing(_: *const clap_host) {}

impl Daw {
    fn new() -> Self {
        let calls = Box::<Calls>::default();
        let host = Box::new(clap_host {
            clap_version: CLAP_VERSION,
            host_data: (&raw const *calls).cast_mut().cast(),
            name: c"Test".as_ptr(),
            vendor: c"".as_ptr(),
            url: c"".as_ptr(),
            version: c"1".as_ptr(),
            get_extension: Some(host_extension),
            request_restart: Some(restart),
            request_process: Some(nothing),
            request_callback: Some(callback),
        });
        let entry = ichos_clap::entry::<Probe>();
        let plugin = unsafe {
            let factory = entry.get_factory.unwrap()(CLAP_PLUGIN_FACTORY_ID.as_ptr())
                as *const clap_plugin_factory;
            let id = c"dev.ichos.test.clap-probe";
            let plugin = (*factory).create_plugin.unwrap()(factory, &*host, id.as_ptr());
            assert!((*plugin).init.unwrap()(plugin));
            plugin
        };
        Self {
            calls,
            _host: host,
            plugin,
        }
    }

    fn calls(&self) -> Vec<&'static str> {
        self.calls.take()
    }

    fn extension<T>(&self, id: &CStr) -> &T {
        unsafe {
            let ext = (*self.plugin).get_extension.unwrap()(self.plugin, id.as_ptr());
            assert!(!ext.is_null(), "{id:?}");
            &*ext.cast()
        }
    }

    /// The call the plugin asks for with "callback".
    fn call_back(&self) {
        unsafe { (*self.plugin).on_main_thread.unwrap()(self.plugin) };
    }

    fn activate(&self) {
        unsafe {
            let p = &*self.plugin;
            assert!(p.activate.unwrap()(p, 48_000.0, 1, 64));
            assert!(p.start_processing.unwrap()(p));
        }
    }

    fn deactivate(&self) {
        unsafe {
            let p = &*self.plugin;
            p.stop_processing.unwrap()(p);
            p.deactivate.unwrap()(p);
        }
    }

    /// One block, setting parameters (by ID, to plain CLAP values) at its start.
    /// Returns the first sample of each channel.
    fn block(&self, params: &[(&str, f64)]) -> [f32; 2] {
        let events: Vec<clap_event_param_value> = params
            .iter()
            .map(|&(id, value)| clap_event_param_value {
                header: clap_event_header {
                    size: size_of::<clap_event_param_value>() as u32,
                    time: 0,
                    space_id: CLAP_CORE_EVENT_SPACE_ID,
                    type_: CLAP_EVENT_PARAM_VALUE,
                    flags: 0,
                },
                param_id: stable_hash(id),
                cookie: std::ptr::null_mut(),
                note_id: -1,
                port_index: -1,
                channel: -1,
                key: -1,
                value,
            })
            .collect();
        unsafe extern "C" fn size(list: *const clap_input_events) -> u32 {
            unsafe { &*((*list).ctx as *const Vec<clap_event_param_value>) }.len() as u32
        }
        unsafe extern "C" fn get(
            list: *const clap_input_events,
            i: u32,
        ) -> *const clap_event_header {
            let events = unsafe { &*((*list).ctx as *const Vec<clap_event_param_value>) };
            &events[i as usize].header
        }
        unsafe extern "C" fn push(
            _: *const clap_output_events,
            _: *const clap_event_header,
        ) -> bool {
            true
        }
        let input = clap_input_events {
            ctx: (&raw const events).cast_mut().cast(),
            size: Some(size),
            get: Some(get),
        };
        let output = clap_output_events {
            ctx: std::ptr::null_mut(),
            try_push: Some(push),
        };
        let (mut l, mut r) = ([0.0f32; 64], [0.0f32; 64]);
        let mut channels = [l.as_mut_ptr(), r.as_mut_ptr()];
        let mut out = clap_audio_buffer {
            data32: channels.as_mut_ptr(),
            data64: std::ptr::null_mut(),
            channel_count: 2,
            latency: 0,
            constant_mask: 0,
        };
        let process = clap_process {
            steady_time: -1,
            frames_count: 64,
            transport: std::ptr::null(),
            audio_inputs: std::ptr::null(),
            audio_outputs: &mut out,
            audio_inputs_count: 0,
            audio_outputs_count: 1,
            in_events: &input,
            out_events: &output,
        };
        unsafe { (*self.plugin).process.unwrap()(self.plugin, &process) };
        [l[0], r[0]]
    }
}

impl Daw {
    /// Destroys the plugin and returns the record of its calls, which the
    /// host still keeps.
    fn finish(mut self) -> Box<Calls> {
        unsafe { (*self.plugin).destroy.unwrap()(self.plugin) };
        self.plugin = std::ptr::null();
        let calls = std::mem::take(&mut self.calls);
        // a late call would use the host: keep it
        std::mem::forget(self);
        calls
    }
}

impl Drop for Daw {
    fn drop(&mut self) {
        unsafe { (*self.plugin).destroy.unwrap()(self.plugin) };
    }
}

// ---------- the tests ----------

#[test]
fn a_new_latency_restarts_the_plugin() {
    let daw = Daw::new();
    let latency: &clap_plugin_latency = daw.extension(CLAP_EXT_LATENCY);
    let latency = || unsafe { latency.get.unwrap()(daw.plugin) };
    daw.activate();
    daw.block(&[]);
    assert_eq!(latency(), 0);
    assert_eq!(daw.calls(), [""; 0]);

    // CLAP: it may only change while activating, so ask to be restarted
    daw.block(&[("quality", 32.0)]);
    daw.block(&[]);
    assert_eq!(daw.calls(), ["restart"], "asked once");
    assert_eq!(latency(), 0, "not before the restart");
    daw.deactivate();
    daw.activate();
    assert_eq!(daw.calls(), ["latency changed"]);
    assert_eq!(latency(), 32);

    // an ordinary restart says nothing
    daw.deactivate();
    daw.activate();
    assert_eq!(daw.calls(), [""; 0]);
}

#[test]
fn plugins_hear_about_offline_renders() {
    let daw = Daw::new();
    let render: &clap_plugin_render = daw.extension(CLAP_EXT_RENDER);
    let set = |mode| unsafe { render.set.unwrap()(daw.plugin, mode) };
    assert!(!unsafe { render.has_hard_realtime_requirement.unwrap()(daw.plugin) });
    daw.activate();
    assert_eq!(daw.block(&[]), [0.0, 0.0]);
    // while it's running: each block says
    assert!(set(CLAP_RENDER_OFFLINE));
    assert_eq!(daw.block(&[]), [0.0, 1.0]);
    // and from the start
    daw.deactivate();
    daw.activate();
    assert_eq!(daw.block(&[]), [1.0, 1.0]);
    assert!(!set(7));
    assert!(set(CLAP_RENDER_REALTIME));
    assert_eq!(daw.block(&[]), [1.0, 0.0]);
    daw.deactivate();
    daw.activate();
    assert_eq!(daw.block(&[]), [0.0, 0.0]);
}

fn text(s: &[c_char]) -> &str {
    unsafe { CStr::from_ptr(s.as_ptr()) }.to_str().unwrap()
}

#[test]
fn controllers_get_the_plugins_knob_pages() {
    let daw = Daw::new();
    let pages: &clap_plugin_remote_controls = daw.extension(CLAP_EXT_REMOTE_CONTROLS);
    assert_eq!(unsafe { pages.count.unwrap()(daw.plugin) }, 2);
    let mut page: clap_remote_controls_page = unsafe { std::mem::zeroed() };
    assert!(unsafe { pages.get.unwrap()(daw.plugin, 1, &mut page) });
    assert_eq!(
        (text(&page.section_name), text(&page.page_name)),
        ("Extra", "More")
    );
    assert_eq!(
        page.param_ids[..3],
        [CLAP_INVALID_ID, stable_hash("quality"), CLAP_INVALID_ID]
    );
    assert!(!unsafe { pages.get.unwrap()(daw.plugin, 2, &mut page) });
}

#[test]
fn keys_have_names_that_can_change() {
    let daw = Daw::new();
    let ext: &clap_plugin_note_name = daw.extension(CLAP_EXT_NOTE_NAME);
    let names = || -> Vec<(String, i16, i16)> {
        (0..unsafe { ext.count.unwrap()(daw.plugin) })
            .map(|i| {
                let mut name: clap_note_name = unsafe { std::mem::zeroed() };
                assert!(unsafe { ext.get.unwrap()(daw.plugin, i, &mut name) });
                (text(&name.name).to_owned(), name.key, name.channel)
            })
            .collect()
    };
    assert_eq!(names(), [("Kick".to_owned(), 36, -1)]);

    // another kit; the host hears when it next calls on the main thread
    let held = LAST_NAMES.with_borrow(|n| n.clone());
    held.set([NoteName::new(38, "Snare").on_channel(9)]);
    assert_eq!(daw.calls(), ["callback"]);
    daw.call_back();
    daw.call_back();
    assert_eq!(daw.calls(), ["note names changed"], "said once");
    assert_eq!(names(), [("Snare".to_owned(), 38, 9)]);

    // a loader that finishes after the plugin is gone doesn't call the host
    let calls = daw.finish();
    held.set([]);
    assert_eq!(*calls.borrow(), [""; 0]);
}

#[test]
fn the_voice_count_follows_the_settings() {
    let daw = Daw::new();
    let ext: &clap_plugin_voice_info = daw.extension(CLAP_EXT_VOICE_INFO);
    let voices = || {
        let mut info: clap_voice_info = unsafe { std::mem::zeroed() };
        assert!(unsafe { ext.get.unwrap()(daw.plugin, &mut info) });
        (info.voice_count, info.voice_capacity, info.flags)
    };
    let overlapping = CLAP_VOICE_INFO_SUPPORTS_OVERLAPPING_NOTES;
    assert_eq!(voices(), (8, 16, overlapping), "before it's activated");
    daw.activate();
    daw.block(&[]);
    assert_eq!(daw.calls(), [""; 0]);
    daw.block(&[("polyphony", 1.0)]);
    daw.block(&[]);
    assert_eq!(daw.calls(), ["callback"]);
    daw.call_back();
    assert_eq!(daw.calls(), ["voices changed"]);
    assert_eq!(voices(), (1, 16, overlapping));
}

#[test]
fn the_editor_sees_which_knobs_are_mapped_and_automated() {
    let daw = Daw::new();
    let gui: &clap_plugin_gui = daw.extension(CLAP_EXT_GUI);
    let mut window: clap_window = unsafe { std::mem::zeroed() };
    window.api = if cfg!(target_os = "macos") {
        CLAP_WINDOW_API_COCOA.as_ptr()
    } else if cfg!(windows) {
        CLAP_WINDOW_API_WIN32.as_ptr()
    } else {
        CLAP_WINDOW_API_X11.as_ptr()
    };
    // never drawn in, only passed on
    window.specific.ptr = std::ptr::dangling_mut();
    unsafe {
        assert!(gui.create.unwrap()(daw.plugin, window.api, false));
        assert!(gui.set_parent.unwrap()(daw.plugin, &window));
    }
    let host = EDITOR_HOST.take().expect("the editor opened");
    let mark = || host.param_marks().unwrap().get(stable_hash("quality"));
    assert_eq!(mark(), None);

    let ext: &clap_plugin_param_indication = daw.extension(CLAP_EXT_PARAM_INDICATION);
    let (map, automate) = (ext.set_mapping.unwrap(), ext.set_automation.unwrap());
    let quality = stable_hash("quality");
    let orange = clap_color {
        alpha: 255,
        red: 255,
        green: 140,
        blue: 0,
    };
    let none = std::ptr::null();
    unsafe {
        map(daw.plugin, quality, true, &orange, c"K3".as_ptr(), none);
        automate(
            daw.plugin,
            quality,
            CLAP_PARAM_INDICATION_AUTOMATION_PLAYING,
            std::ptr::null(),
        );
        map(daw.plugin, 12345, true, &orange, none, none); // no such parameter
    }
    let shown = mark().unwrap();
    assert_eq!(shown.hardware.as_ref().unwrap().color, Some([255, 140, 0]));
    assert_eq!(shown.automation, Automation::Playing);
    assert_eq!(shown.text(), "On K3\nAutomation playing");

    unsafe {
        map(daw.plugin, quality, false, std::ptr::null(), none, none);
        automate(
            daw.plugin,
            quality,
            CLAP_PARAM_INDICATION_AUTOMATION_NONE,
            std::ptr::null(),
        );
    }
    assert_eq!(mark(), None);
    unsafe { gui.destroy.unwrap()(daw.plugin) };
}

#[test]
fn a_renamed_and_rescaled_knob_keeps_its_automation() {
    let daw = Daw::new();
    let ext: &clap_plugin_params = daw.extension(CLAP_EXT_PARAMS);
    let wet = stable_hash("wet");
    let value = || {
        let mut value = -1.0;
        assert!(unsafe { ext.get_value.unwrap()(daw.plugin, wet, &mut value) });
        value
    };
    // 100 % was 1 of 2
    assert_eq!(value(), 0.5);
    daw.activate();
    daw.block(&[("wet", 0.125)]);
    assert_eq!(value(), 0.125);
    let mut shown = [0 as c_char; 32];
    let write = ext.value_to_text.unwrap();
    assert!(unsafe { write(daw.plugin, wet, value(), shown.as_mut_ptr(), 32) });
    assert_eq!(text(&shown), "25.00 %");
    // beyond what it reaches now, it stays at its end
    daw.block(&[("wet", 0.9)]);
    assert_eq!(value(), 0.5);
}
