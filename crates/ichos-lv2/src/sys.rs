//! The handful of LV2 C structs we need (LV2 core, URID, atom).

#![allow(non_camel_case_types)]

use std::ffi::{c_char, c_void};

pub const URID_MAP: &str = "http://lv2plug.in/ns/ext/urid#map";
pub const ATOM_SEQUENCE: &str = "http://lv2plug.in/ns/ext/atom#Sequence";
pub const MIDI_EVENT: &str = "http://lv2plug.in/ns/ext/midi#MidiEvent";
pub const ATOM_FRAME_TIME: &str = "http://lv2plug.in/ns/ext/time#frame";

pub type LV2_Handle = *mut c_void;

#[repr(C)]
pub struct LV2_Feature {
    pub uri: *const c_char,
    pub data: *mut c_void,
}

#[repr(C)]
pub struct LV2_Descriptor {
    pub uri: *const c_char,
    pub instantiate: unsafe extern "C" fn(
        descriptor: *const LV2_Descriptor,
        sample_rate: f64,
        bundle_path: *const c_char,
        features: *const *const LV2_Feature,
    ) -> LV2_Handle,
    pub connect_port: unsafe extern "C" fn(instance: LV2_Handle, port: u32, data: *mut c_void),
    pub activate: Option<unsafe extern "C" fn(instance: LV2_Handle)>,
    pub run: unsafe extern "C" fn(instance: LV2_Handle, sample_count: u32),
    pub deactivate: Option<unsafe extern "C" fn(instance: LV2_Handle)>,
    pub cleanup: unsafe extern "C" fn(instance: LV2_Handle),
    pub extension_data: Option<unsafe extern "C" fn(uri: *const c_char) -> *const c_void>,
}

// SAFETY: descriptors are immutable after creation; the pointers are static strings.
unsafe impl Send for LV2_Descriptor {}
unsafe impl Sync for LV2_Descriptor {}

#[repr(C)]
pub struct LV2_URID_Map {
    pub handle: *mut c_void,
    pub map: unsafe extern "C" fn(handle: *mut c_void, uri: *const c_char) -> u32,
}

#[repr(C)]
#[derive(Clone, Copy)]
pub struct LV2_Atom {
    pub size: u32,
    pub type_: u32,
}

#[repr(C)]
#[derive(Clone, Copy)]
pub struct LV2_Atom_Sequence_Body {
    pub unit: u32,
    pub pad: u32,
}

#[repr(C)]
pub struct LV2_Atom_Sequence {
    pub atom: LV2_Atom,
    pub body: LV2_Atom_Sequence_Body,
}

#[repr(C)]
#[derive(Clone, Copy)]
pub struct LV2_Atom_Event {
    /// Time in frames (`time.frames` in the C union).
    pub frames: i64,
    pub body: LV2_Atom,
}

/// Atom bodies are padded to 8 bytes.
pub fn pad(size: u32) -> u32 {
    (size + 7) & !7
}

// ---- state ----

pub const STATE_INTERFACE: &str = "http://lv2plug.in/ns/ext/state#interface";
pub const ATOM_CHUNK: &str = "http://lv2plug.in/ns/ext/atom#Chunk";
pub const STATE_SUCCESS: u32 = 0;
pub const STATE_ERR_UNKNOWN: u32 = 1;
pub const STATE_ERR_NO_FEATURE: u32 = 4;
pub const STATE_IS_POD: u32 = 1;
pub const STATE_IS_PORTABLE: u32 = 2;

pub type LV2_State_Handle = *mut c_void;
pub type LV2_State_Store_Function = unsafe extern "C" fn(
    handle: LV2_State_Handle,
    key: u32,
    value: *const c_void,
    size: usize,
    type_: u32,
    flags: u32,
) -> u32;
pub type LV2_State_Retrieve_Function = unsafe extern "C" fn(
    handle: LV2_State_Handle,
    key: u32,
    size: *mut usize,
    type_: *mut u32,
    flags: *mut u32,
) -> *const c_void;

#[repr(C)]
pub struct LV2_State_Interface {
    pub save: unsafe extern "C" fn(
        instance: LV2_Handle,
        store: LV2_State_Store_Function,
        handle: LV2_State_Handle,
        flags: u32,
        features: *const *const LV2_Feature,
    ) -> u32,
    pub restore: unsafe extern "C" fn(
        instance: LV2_Handle,
        retrieve: LV2_State_Retrieve_Function,
        handle: LV2_State_Handle,
        flags: u32,
        features: *const *const LV2_Feature,
    ) -> u32,
}

// ---- UI ----

pub const UI_PARENT: &str = "http://lv2plug.in/ns/extensions/ui#parent";
pub const UI_RESIZE: &str = "http://lv2plug.in/ns/extensions/ui#resize";
pub const UI_TOUCH: &str = "http://lv2plug.in/ns/extensions/ui#touch";
pub const UI_IDLE_INTERFACE: &str = "http://lv2plug.in/ns/extensions/ui#idleInterface";
pub const INSTANCE_ACCESS: &str = "http://lv2plug.in/ns/ext/instance-access";

pub type LV2UI_Handle = *mut c_void;
pub type LV2UI_Controller = *mut c_void;
/// `port_protocol` 0: a control port's `f32` value.
pub type LV2UI_Write_Function = unsafe extern "C" fn(
    controller: LV2UI_Controller,
    port: u32,
    size: u32,
    protocol: u32,
    buffer: *const c_void,
);

#[repr(C)]
pub struct LV2UI_Descriptor {
    pub uri: *const c_char,
    pub instantiate: unsafe extern "C" fn(
        descriptor: *const LV2UI_Descriptor,
        plugin_uri: *const c_char,
        bundle_path: *const c_char,
        write: LV2UI_Write_Function,
        controller: LV2UI_Controller,
        widget: *mut *mut c_void,
        features: *const *const LV2_Feature,
    ) -> LV2UI_Handle,
    pub cleanup: unsafe extern "C" fn(ui: LV2UI_Handle),
    pub port_event: Option<
        unsafe extern "C" fn(
            ui: LV2UI_Handle,
            port: u32,
            size: u32,
            format: u32,
            buffer: *const c_void,
        ),
    >,
    pub extension_data: Option<unsafe extern "C" fn(uri: *const c_char) -> *const c_void>,
}

// SAFETY: as for `LV2_Descriptor`.
unsafe impl Send for LV2UI_Descriptor {}
unsafe impl Sync for LV2UI_Descriptor {}

#[repr(C)]
pub struct LV2UI_Idle_Interface {
    pub idle: unsafe extern "C" fn(ui: LV2UI_Handle) -> i32,
}

#[repr(C)]
pub struct LV2UI_Resize {
    pub handle: *mut c_void,
    pub ui_resize: unsafe extern "C" fn(handle: *mut c_void, width: i32, height: i32) -> i32,
}

#[repr(C)]
#[derive(Clone, Copy)]
pub struct LV2UI_Touch {
    pub handle: *mut c_void,
    pub touch: unsafe extern "C" fn(handle: *mut c_void, port: u32, grabbed: bool),
}
