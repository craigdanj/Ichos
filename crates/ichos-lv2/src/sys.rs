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
