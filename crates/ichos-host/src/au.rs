//! Hosting Audio Units (version 2 API, which also opens version 3 units)
//! on macOS, through AudioToolbox.
//!
//! Units aren't files: [`audio_units`] lists the system's registry, which
//! runs no plugin code. Supported: effects, instruments and MIDI-controlled
//! effects; parameters (with the unit's own value strings); MIDI in;
//! tempo, position and play state through the host callbacks; latency;
//! and state (the unit's class info, as a binary property list). Not yet:
//! editors, sidechain inputs, MIDI out and parameter change notifications.

#![allow(non_upper_case_globals)]

use crate::{
    HostError, HostParam, HostedPlugin, ParamChange, PluginDescription, PluginFormat,
    ProcessBuffers, err,
};
use ichos_core::{EditorError, Event, EventKind, ParentWindow, Transport};
use std::ffi::c_void;
use std::path::PathBuf;
use std::ptr;

type OSStatus = i32;
type AudioUnit = *mut c_void;
type AudioComponent = *mut c_void;
type CFTypeRef = *const c_void;

#[repr(C)]
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
struct ComponentDescription {
    kind: u32,
    sub_type: u32,
    manufacturer: u32,
    flags: u32,
    flags_mask: u32,
}

#[repr(C)]
struct StreamFormat {
    sample_rate: f64,
    format_id: u32,
    format_flags: u32,
    bytes_per_packet: u32,
    frames_per_packet: u32,
    bytes_per_frame: u32,
    channels_per_frame: u32,
    bits_per_channel: u32,
    reserved: u32,
}

#[repr(C)]
#[derive(Default)]
struct SmpteTime {
    subframes: i16,
    subframe_divisor: i16,
    counter: u32,
    kind: u32,
    flags: u32,
    hours: i16,
    minutes: i16,
    seconds: i16,
    frames: i16,
}

#[repr(C)]
#[derive(Default)]
struct TimeStamp {
    sample_time: f64,
    host_time: u64,
    rate_scalar: f64,
    word_clock_time: u64,
    smpte: SmpteTime,
    flags: u32,
    reserved: u32,
}

#[repr(C)]
#[derive(Clone, Copy)]
struct Buffer {
    channels: u32,
    bytes: u32,
    data: *mut c_void,
}

const MAX_CHANNELS: usize = 64;

#[repr(C)]
struct BufferList {
    count: u32,
    buffers: [Buffer; MAX_CHANNELS],
}

type RenderCallback = unsafe extern "C" fn(
    *mut c_void,
    *mut u32,
    *const TimeStamp,
    u32,
    u32,
    *mut BufferList,
) -> OSStatus;

#[repr(C)]
struct RenderCallbackStruct {
    proc_: RenderCallback,
    ref_con: *mut c_void,
}

#[repr(C)]
struct HostCallbacks {
    user_data: *mut c_void,
    beat_and_tempo: Option<unsafe extern "C" fn(*mut c_void, *mut f64, *mut f64) -> OSStatus>,
    musical_time: Option<
        unsafe extern "C" fn(*mut c_void, *mut u32, *mut f32, *mut u32, *mut f64) -> OSStatus,
    >,
    transport_state: Option<
        unsafe extern "C" fn(
            *mut c_void,
            *mut u8,
            *mut u8,
            *mut f64,
            *mut u8,
            *mut f64,
            *mut f64,
        ) -> OSStatus,
    >,
    transport_state2: *const c_void,
}

#[repr(C)]
struct ParameterInfo {
    name: [u8; 52],
    unit_name: CFTypeRef,
    clump_id: u32,
    cf_name: CFTypeRef,
    unit: u32,
    min: f32,
    max: f32,
    default: f32,
    flags: u32,
}

#[repr(C)]
struct StringFromValue {
    param: u32,
    value: *const f32,
    out: CFTypeRef,
}

#[link(name = "AudioToolbox", kind = "framework")]
unsafe extern "C" {
    fn AudioComponentFindNext(
        after: AudioComponent,
        desc: *const ComponentDescription,
    ) -> AudioComponent;
    fn AudioComponentGetDescription(c: AudioComponent, out: *mut ComponentDescription) -> OSStatus;
    fn AudioComponentCopyName(c: AudioComponent, out: *mut CFTypeRef) -> OSStatus;
    fn AudioComponentGetVersion(c: AudioComponent, out: *mut u32) -> OSStatus;
    fn AudioComponentInstanceNew(c: AudioComponent, out: *mut AudioUnit) -> OSStatus;
    fn AudioComponentInstanceDispose(unit: AudioUnit) -> OSStatus;
    fn AudioUnitGetPropertyInfo(
        unit: AudioUnit,
        id: u32,
        scope: u32,
        element: u32,
        size: *mut u32,
        writable: *mut u8,
    ) -> OSStatus;
    fn AudioUnitGetProperty(
        unit: AudioUnit,
        id: u32,
        scope: u32,
        element: u32,
        data: *mut c_void,
        size: *mut u32,
    ) -> OSStatus;
    fn AudioUnitSetProperty(
        unit: AudioUnit,
        id: u32,
        scope: u32,
        element: u32,
        data: *const c_void,
        size: u32,
    ) -> OSStatus;
    fn AudioUnitInitialize(unit: AudioUnit) -> OSStatus;
    fn AudioUnitUninitialize(unit: AudioUnit) -> OSStatus;
    fn AudioUnitReset(unit: AudioUnit, scope: u32, element: u32) -> OSStatus;
    fn AudioUnitRender(
        unit: AudioUnit,
        flags: *mut u32,
        time: *const TimeStamp,
        bus: u32,
        frames: u32,
        data: *mut BufferList,
    ) -> OSStatus;
    fn AudioUnitGetParameter(
        unit: AudioUnit,
        id: u32,
        scope: u32,
        element: u32,
        value: *mut f32,
    ) -> OSStatus;
    fn AudioUnitSetParameter(
        unit: AudioUnit,
        id: u32,
        scope: u32,
        element: u32,
        value: f32,
        offset: u32,
    ) -> OSStatus;
    fn MusicDeviceMIDIEvent(
        unit: AudioUnit,
        status: u32,
        d1: u32,
        d2: u32,
        offset: u32,
    ) -> OSStatus;
}

#[link(name = "CoreFoundation", kind = "framework")]
unsafe extern "C" {
    fn CFRelease(cf: CFTypeRef);
    fn CFStringGetLength(s: CFTypeRef) -> isize;
    fn CFStringGetCString(s: CFTypeRef, buf: *mut u8, size: isize, encoding: u32) -> u8;
    fn CFStringGetMaximumSizeForEncoding(len: isize, encoding: u32) -> isize;
    fn CFArrayGetCount(a: CFTypeRef) -> isize;
    fn CFArrayGetValueAtIndex(a: CFTypeRef, i: isize) -> CFTypeRef;
    fn CFDataCreate(alloc: CFTypeRef, bytes: *const u8, len: isize) -> CFTypeRef;
    fn CFDataGetBytePtr(d: CFTypeRef) -> *const u8;
    fn CFDataGetLength(d: CFTypeRef) -> isize;
    fn CFPropertyListCreateData(
        alloc: CFTypeRef,
        plist: CFTypeRef,
        format: isize,
        options: usize,
        error: *mut CFTypeRef,
    ) -> CFTypeRef;
    fn CFPropertyListCreateWithData(
        alloc: CFTypeRef,
        data: CFTypeRef,
        options: usize,
        format: *mut isize,
        error: *mut CFTypeRef,
    ) -> CFTypeRef;
}

const UTF8: u32 = 0x0800_0100;

// property IDs and scopes
const ClassInfo: u32 = 0;
const ParameterList: u32 = 3;
const ParameterInfoProp: u32 = 4;
const StreamFormatProp: u32 = 8;
const ElementCount: u32 = 11;
const Latency: u32 = 12;
const SupportedNumChannels: u32 = 13;
const MaximumFramesPerSlice: u32 = 14;
const ParameterValueStrings: u32 = 16;
const SetRenderCallback: u32 = 23;
const HostCallbacksProp: u32 = 27;
const ParameterStringFromValue: u32 = 33;
const GLOBAL: u32 = 0;
const INPUT: u32 = 1;
const OUTPUT: u32 = 2;

// parameter flags and units
const FLAG_HAS_CF_NAME: u32 = 1 << 27;
const FLAG_CF_NAME_RELEASE: u32 = 1 << 4;
const FLAG_WRITABLE: u32 = 1 << 31;
const FLAG_LOGARITHMIC: u32 = 1 << 22;
const UNIT_INDEXED: u32 = 1;
const UNIT_BOOLEAN: u32 = 2;

const fn code(s: &[u8; 4]) -> u32 {
    u32::from_be_bytes(*s)
}

/// Component types this host runs.
const TYPES: [u32; 4] = [code(b"aufx"), code(b"aumu"), code(b"aumf"), code(b"augn")];

fn four(c: u32) -> String {
    c.to_be_bytes()
        .iter()
        .map(|&b| {
            if (0x20..0x7f).contains(&b) {
                b as char
            } else {
                '?'
            }
        })
        .collect()
}

fn parse_id(id: &str) -> Option<ComponentDescription> {
    let b = id.as_bytes();
    if b.len() != 14 || b[4] != b':' || b[9] != b':' {
        return None;
    }
    let part = |i: usize| u32::from_be_bytes([b[i], b[i + 1], b[i + 2], b[i + 3]]);
    Some(ComponentDescription {
        kind: part(0),
        sub_type: part(5),
        manufacturer: part(10),
        ..Default::default()
    })
}

/// A CFString's text, released afterwards if `release`.
fn cf_string(s: CFTypeRef, release: bool) -> Option<String> {
    if s.is_null() {
        return None;
    }
    // SAFETY: a CFString the caller got from the system.
    unsafe {
        let len = CFStringGetLength(s);
        let size = CFStringGetMaximumSizeForEncoding(len, UTF8) + 1;
        let mut buf = vec![0u8; size.max(1) as usize];
        let ok = CFStringGetCString(s, buf.as_mut_ptr(), size, UTF8) != 0;
        if release {
            CFRelease(s);
        }
        ok.then(|| {
            let end = buf.iter().position(|&b| b == 0).unwrap_or(buf.len());
            String::from_utf8_lossy(&buf[..end]).into_owned()
        })
    }
}

fn describe_component(c: AudioComponent) -> Option<PluginDescription> {
    let mut d = ComponentDescription::default();
    // SAFETY: a component from AudioComponentFindNext.
    if unsafe { AudioComponentGetDescription(c, &mut d) } != 0 || !TYPES.contains(&d.kind) {
        return None;
    }
    let mut name = ptr::null();
    // SAFETY: as above; the copied name is ours to release.
    unsafe { AudioComponentCopyName(c, &mut name) };
    let full = cf_string(name, true).unwrap_or_default();
    let (vendor, name) = match full.split_once(": ") {
        Some((v, n)) => (v.to_owned(), n.to_owned()),
        None => (four(d.manufacturer), full),
    };
    let mut v = 0u32;
    // SAFETY: as above.
    unsafe { AudioComponentGetVersion(c, &mut v) };
    Some(PluginDescription {
        format: PluginFormat::Au,
        path: PathBuf::new(),
        id: format!(
            "{}:{}:{}",
            four(d.kind),
            four(d.sub_type),
            four(d.manufacturer)
        ),
        name,
        vendor,
        version: format!("{}.{}.{}", v >> 16, (v >> 8) & 0xff, v & 0xff),
        instrument: d.kind == code(b"aumu"),
    })
}

/// The Audio Units the system knows of: effects, instruments, MIDI effects
/// and generators. Reading the registry runs no plugin code, so this is
/// safe to call in the host's own process.
pub fn audio_units() -> Vec<PluginDescription> {
    let mut found = Vec::new();
    for kind in TYPES {
        let wanted = ComponentDescription {
            kind,
            ..Default::default()
        };
        let mut c = ptr::null_mut();
        loop {
            // SAFETY: walking the registry; null ends it.
            c = unsafe { AudioComponentFindNext(c, &wanted) };
            if c.is_null() {
                break;
            }
            if let Some(d) = describe_component(c) {
                found.push(d);
            }
        }
    }
    found.sort_by(|a, b| (&a.vendor, &a.name).cmp(&(&b.vendor, &b.name)));
    found
}

/// What the callbacks read, at a fixed address.
struct Shared {
    inputs: [*const f32; MAX_CHANNELS],
    input_count: usize,
    transport: Transport,
    sample_rate: f64,
    time: f64,
}

unsafe extern "C" fn render_input(
    ref_con: *mut c_void,
    _flags: *mut u32,
    _time: *const TimeStamp,
    _bus: u32,
    frames: u32,
    data: *mut BufferList,
) -> OSStatus {
    // SAFETY: ref_con is our Shared; data is the unit's buffer list.
    let (s, list) = unsafe { (&*(ref_con as *const Shared), &mut *data) };
    let n = (list.count as usize).min(MAX_CHANNELS);
    for c in 0..n {
        let b = &mut list.buffers[c];
        let src = if c < s.input_count {
            s.inputs[c]
        } else {
            ptr::null()
        };
        if b.data.is_null() {
            // the unit asks for our buffer as is (it won't write to it)
            b.data = src as *mut c_void;
            b.bytes = frames * 4;
            if src.is_null() {
                return -10_874; // kAudioUnitErr_NoConnection
            }
            continue;
        }
        let len = (frames as usize).min(b.bytes as usize / 4);
        // SAFETY: the unit's buffer of `bytes`, and our input of `frames`.
        unsafe {
            let dst = std::slice::from_raw_parts_mut(b.data as *mut f32, len);
            if src.is_null() {
                dst.fill(0.0);
            } else {
                dst.copy_from_slice(std::slice::from_raw_parts(src, len));
            }
        }
    }
    0
}

unsafe extern "C" fn beat_and_tempo(ud: *mut c_void, beat: *mut f64, tempo: *mut f64) -> OSStatus {
    // SAFETY: ud is our Shared; null out-pointers are skipped.
    let s = unsafe { &*(ud as *const Shared) };
    unsafe {
        if !beat.is_null() {
            *beat = s.transport.position_beats.unwrap_or(0.0);
        }
        if !tempo.is_null() {
            *tempo = s.transport.tempo.unwrap_or(120.0);
        }
    }
    0
}

unsafe extern "C" fn musical_time(
    ud: *mut c_void,
    to_next: *mut u32,
    num: *mut f32,
    den: *mut u32,
    downbeat: *mut f64,
) -> OSStatus {
    // SAFETY: as in beat_and_tempo.
    let s = unsafe { &*(ud as *const Shared) };
    let (n, d) = s.transport.time_signature.unwrap_or((4, 4));
    let beat = s.transport.position_beats.unwrap_or(0.0);
    let tempo = s.transport.tempo.unwrap_or(120.0);
    unsafe {
        if !to_next.is_null() {
            let frac = 1.0 - beat.fract();
            *to_next = (frac * 60.0 / tempo * s.sample_rate) as u32;
        }
        if !num.is_null() {
            *num = n as f32;
        }
        if !den.is_null() {
            *den = d as u32;
        }
        if !downbeat.is_null() {
            *downbeat = s.transport.bar_start_beats.unwrap_or(0.0);
        }
    }
    0
}

unsafe extern "C" fn transport_state(
    ud: *mut c_void,
    playing: *mut u8,
    changed: *mut u8,
    sample: *mut f64,
    cycling: *mut u8,
    start: *mut f64,
    end: *mut f64,
) -> OSStatus {
    // SAFETY: as in beat_and_tempo.
    let s = unsafe { &*(ud as *const Shared) };
    unsafe {
        if !playing.is_null() {
            *playing = s.transport.playing as u8;
        }
        if !changed.is_null() {
            *changed = 0;
        }
        if !sample.is_null() {
            *sample = s.transport.position_samples.map_or(s.time, |p| p as f64);
        }
        if !cycling.is_null() {
            *cycling = 0;
        }
        if !start.is_null() {
            *start = 0.0;
        }
        if !end.is_null() {
            *end = 0.0;
        }
    }
    0
}

#[derive(Debug, Clone)]
struct Param {
    id: u32,
    name: String,
    min: f32,
    max: f32,
    default: f32,
    steps: u32,
    log: bool,
}

/// An Audio Unit instance.
pub(crate) struct AuPlugin {
    description: PluginDescription,
    unit: AudioUnit,
    kind: u32,
    channels: (usize, usize),
    params: Vec<Param>,
    shared: Box<Shared>,
    list: Box<BufferList>,
    active: bool,
}

// SAFETY: used from one thread at a time, as HostedPlugin says.
unsafe impl Send for AuPlugin {}

fn check(status: OSStatus, what: &str) -> Result<(), HostError> {
    if status == 0 {
        Ok(())
    } else {
        Err(err(format!("couldn't {what} (error {status})")))
    }
}

pub(crate) fn load(description: &PluginDescription) -> Result<AuPlugin, HostError> {
    let wanted = parse_id(&description.id)
        .ok_or_else(|| err(format!("{}: not an Audio Unit id", description.id)))?;
    // SAFETY: a registry lookup.
    let c = unsafe { AudioComponentFindNext(ptr::null_mut(), &wanted) };
    if c.is_null() {
        return Err(err(format!(
            "no Audio Unit {} is installed",
            description.id
        )));
    }
    let description = describe_component(c).unwrap_or_else(|| description.clone());
    let mut unit = ptr::null_mut();
    // SAFETY: instantiating the component; disposed in Drop.
    check(
        unsafe { AudioComponentInstanceNew(c, &mut unit) },
        "open the Audio Unit",
    )?;
    if unit.is_null() {
        return Err(err("the Audio Unit didn't open"));
    }
    let mut plugin = AuPlugin {
        description,
        unit,
        kind: wanted.kind,
        channels: (0, 2),
        params: Vec::new(),
        shared: Box::new(Shared {
            inputs: [ptr::null(); MAX_CHANNELS],
            input_count: 0,
            transport: Transport::default(),
            sample_rate: 48_000.0,
            time: 0.0,
        }),
        list: Box::new(BufferList {
            count: 0,
            buffers: [Buffer {
                channels: 1,
                bytes: 0,
                data: ptr::null_mut(),
            }; MAX_CHANNELS],
        }),
        active: false,
    };
    plugin.channels = plugin.pick_channels();
    plugin.params = plugin.read_params();
    let callbacks = HostCallbacks {
        user_data: &mut *plugin.shared as *mut Shared as *mut c_void,
        beat_and_tempo: Some(beat_and_tempo),
        musical_time: Some(musical_time),
        transport_state: Some(transport_state),
        transport_state2: ptr::null(),
    };
    // optional: units that don't care say so
    plugin.set(HostCallbacksProp, GLOBAL, 0, &callbacks);
    Ok(plugin)
}

impl AuPlugin {
    fn set<T>(&self, id: u32, scope: u32, element: u32, value: &T) -> OSStatus {
        // SAFETY: the unit's own setter, with a value of the property's type.
        unsafe {
            AudioUnitSetProperty(
                self.unit,
                id,
                scope,
                element,
                value as *const T as *const c_void,
                size_of::<T>() as u32,
            )
        }
    }

    fn get<T: Copy>(&self, id: u32, scope: u32, element: u32, value: &mut T) -> OSStatus {
        let mut size = size_of::<T>() as u32;
        // SAFETY: as above, into a value of the property's type.
        unsafe {
            AudioUnitGetProperty(
                self.unit,
                id,
                scope,
                element,
                value as *mut T as *mut c_void,
                &mut size,
            )
        }
    }

    /// Bytes of a variable-size property.
    fn get_bytes(&self, id: u32, scope: u32, element: u32) -> Option<Vec<u8>> {
        let (mut size, mut writable) = (0u32, 0u8);
        // SAFETY: the unit's own property calls.
        unsafe {
            if AudioUnitGetPropertyInfo(self.unit, id, scope, element, &mut size, &mut writable)
                != 0
                || size == 0
            {
                return None;
            }
            let mut buf = vec![0u8; size as usize];
            if AudioUnitGetProperty(
                self.unit,
                id,
                scope,
                element,
                buf.as_mut_ptr() as *mut c_void,
                &mut size,
            ) != 0
            {
                return None;
            }
            buf.truncate(size as usize);
            Some(buf)
        }
    }

    fn pick_channels(&self) -> (usize, usize) {
        let instrument = self.kind == code(b"aumu") || self.kind == code(b"augn");
        let mut inputs = 0u32;
        let no_inputs = self.get(ElementCount, INPUT, 0, &mut inputs) == 0 && inputs == 0;
        let preferred = if instrument || no_inputs {
            (0, 2)
        } else {
            (2, 2)
        };
        let Some(bytes) = self.get_bytes(SupportedNumChannels, GLOBAL, 0) else {
            return preferred;
        };
        let options: Vec<(usize, usize)> = bytes
            .chunks_exact(4)
            .map(|c| {
                let (a, b) = (
                    i16::from_ne_bytes([c[0], c[1]]),
                    i16::from_ne_bytes([c[2], c[3]]),
                );
                match (a, b) {
                    // -1 means "any", or "the same as the other side"
                    (a, b) if a < 0 && b < 0 => preferred,
                    (-1, b) => (b as usize, b as usize),
                    (a, -1) => (a as usize, a as usize),
                    (a, b) if a < 0 => (preferred.0.min(-a as usize), b as usize),
                    (a, b) if b < 0 => (a as usize, preferred.1.min(-b as usize)),
                    (a, b) => (a as usize, b as usize),
                }
            })
            .collect();
        let pick = options
            .iter()
            .copied()
            .find(|&o| o == preferred)
            .or_else(|| options.iter().copied().find(|o| o.1 == 2))
            .or_else(|| options.first().copied())
            .unwrap_or(preferred);
        let pick = if no_inputs { (0, pick.1) } else { pick };
        (pick.0.min(MAX_CHANNELS), pick.1.min(MAX_CHANNELS))
    }

    fn read_params(&self) -> Vec<Param> {
        let Some(bytes) = self.get_bytes(ParameterList, GLOBAL, 0) else {
            return Vec::new();
        };
        let ids = bytes
            .chunks_exact(4)
            .map(|c| u32::from_ne_bytes([c[0], c[1], c[2], c[3]]));
        let mut params = Vec::new();
        for id in ids {
            // SAFETY: zeroed is a valid ParameterInfo (null CF refs).
            let mut info: ParameterInfo = unsafe { std::mem::zeroed() };
            let mut size = size_of::<ParameterInfo>() as u32;
            // SAFETY: the unit fills its ParameterInfo.
            let status = unsafe {
                AudioUnitGetProperty(
                    self.unit,
                    ParameterInfoProp,
                    GLOBAL,
                    id,
                    &mut info as *mut ParameterInfo as *mut c_void,
                    &mut size,
                )
            };
            if status != 0 || info.flags & FLAG_WRITABLE == 0 {
                continue;
            }
            let name = if info.flags & FLAG_HAS_CF_NAME != 0 && !info.cf_name.is_null() {
                cf_string(info.cf_name, info.flags & FLAG_CF_NAME_RELEASE != 0)
            } else {
                None
            }
            .unwrap_or_else(|| {
                let end = info.name.iter().position(|&b| b == 0).unwrap_or(52);
                String::from_utf8_lossy(&info.name[..end]).into_owned()
            });
            let (min, max) = if info.max > info.min {
                (info.min, info.max)
            } else {
                (0.0, 1.0)
            };
            let steps = match info.unit {
                UNIT_BOOLEAN => 1,
                UNIT_INDEXED => (max - min).round().max(1.0) as u32,
                _ => 0,
            };
            params.push(Param {
                id,
                name,
                min,
                max,
                default: info.default.clamp(min, max),
                steps,
                log: info.flags & FLAG_LOGARITHMIC != 0 && min > 0.0,
            });
        }
        params
    }

    fn param_info(&self, id: u32) -> Option<&Param> {
        self.params.iter().find(|p| p.id == id)
    }

    fn to_normal(p: &Param, v: f32) -> f64 {
        let t = if p.log {
            (v / p.min).ln() / (p.max / p.min).ln()
        } else {
            (v - p.min) / (p.max - p.min)
        };
        t.clamp(0.0, 1.0) as f64
    }

    fn from_normal(p: &Param, n: f64) -> f32 {
        let n = n.clamp(0.0, 1.0) as f32;
        let v = if p.log {
            p.min * (p.max / p.min).powf(n)
        } else {
            p.min + n * (p.max - p.min)
        };
        if p.steps > 0 {
            v.round().clamp(p.min, p.max)
        } else {
            v
        }
    }

    fn takes_midi(&self) -> bool {
        self.kind == code(b"aumu") || self.kind == code(b"aumf")
    }
}

impl HostedPlugin for AuPlugin {
    fn description(&self) -> &PluginDescription {
        &self.description
    }

    fn channels(&self) -> (usize, usize, usize) {
        (self.channels.0, 0, self.channels.1)
    }

    fn params(&self) -> Vec<HostParam> {
        self.params
            .iter()
            .map(|p| HostParam {
                id: p.id,
                name: p.name.clone(),
                default: Self::to_normal(p, p.default),
                steps: p.steps,
                automatable: true,
                bypass: false,
            })
            .collect()
    }

    fn param(&self, id: u32) -> Option<f64> {
        let p = self.param_info(id)?;
        let mut v = 0.0f32;
        // SAFETY: reading one of the unit's parameters.
        let status = unsafe { AudioUnitGetParameter(self.unit, id, GLOBAL, 0, &mut v) };
        (status == 0).then(|| Self::to_normal(p, v))
    }

    fn set_param(&mut self, id: u32, value: f64) {
        if let Some(p) = self.param_info(id) {
            let v = Self::from_normal(p, value);
            // SAFETY: setting one of the unit's parameters.
            unsafe { AudioUnitSetParameter(self.unit, id, GLOBAL, 0, v, 0) };
        }
    }

    fn param_text(&self, id: u32, value: f64) -> Option<String> {
        let p = self.param_info(id)?;
        let v = Self::from_normal(p, value);
        // the unit's own text for the value
        let mut q = StringFromValue {
            param: id,
            value: &v,
            out: ptr::null(),
        };
        let mut size = size_of::<StringFromValue>() as u32;
        // SAFETY: the unit fills `out` with a CFString we release.
        let status = unsafe {
            AudioUnitGetProperty(
                self.unit,
                ParameterStringFromValue,
                GLOBAL,
                0,
                &mut q as *mut StringFromValue as *mut c_void,
                &mut size,
            )
        };
        if status == 0
            && let Some(s) = cf_string(q.out, true)
        {
            return Some(s);
        }
        // or its list of names for an indexed parameter
        let mut list: CFTypeRef = ptr::null();
        let mut size = size_of::<CFTypeRef>() as u32;
        // SAFETY: the unit returns a CFArray of CFStrings we release.
        let status = unsafe {
            AudioUnitGetProperty(
                self.unit,
                ParameterValueStrings,
                GLOBAL,
                id,
                &mut list as *mut CFTypeRef as *mut c_void,
                &mut size,
            )
        };
        if status == 0 && !list.is_null() {
            // SAFETY: as above.
            let text = unsafe {
                let i = (v - p.min).round() as isize;
                let text = (0..CFArrayGetCount(list))
                    .contains(&i)
                    .then(|| cf_string(CFArrayGetValueAtIndex(list, i), false))
                    .flatten();
                CFRelease(list);
                text
            };
            if text.is_some() {
                return text;
            }
        }
        Some(if p.steps > 0 {
            format!("{}", v as i64)
        } else if v.abs() >= 100.0 {
            format!("{v:.0}")
        } else {
            format!("{v:.2}")
        })
    }

    fn activate(&mut self, sample_rate: f64, max_frames: usize) -> Result<(), HostError> {
        self.deactivate();
        let format = |channels: usize| StreamFormat {
            sample_rate,
            format_id: code(b"lpcm"),
            format_flags: 1 | 8 | 32, // float, packed, non-interleaved
            bytes_per_packet: 4,
            frames_per_packet: 1,
            bytes_per_frame: 4,
            channels_per_frame: channels as u32,
            bits_per_channel: 32,
            reserved: 0,
        };
        let (ins, outs) = self.channels;
        if ins > 0 {
            check(
                self.set(StreamFormatProp, INPUT, 0, &format(ins)),
                "set the input format",
            )?;
            let cb = RenderCallbackStruct {
                proc_: render_input,
                ref_con: &mut *self.shared as *mut Shared as *mut c_void,
            };
            check(
                self.set(SetRenderCallback, INPUT, 0, &cb),
                "connect the input",
            )?;
        }
        check(
            self.set(StreamFormatProp, OUTPUT, 0, &format(outs)),
            "set the output format",
        )?;
        let frames = max_frames.clamp(1, u32::MAX as usize) as u32;
        check(
            self.set(MaximumFramesPerSlice, GLOBAL, 0, &frames),
            "set the block size",
        )?;
        // SAFETY: the unit's own lifecycle calls.
        check(
            unsafe { AudioUnitInitialize(self.unit) },
            "initialize the Audio Unit",
        )?;
        unsafe { AudioUnitReset(self.unit, GLOBAL, 0) };
        self.shared.sample_rate = sample_rate;
        self.shared.time = 0.0;
        self.active = true;
        Ok(())
    }

    fn deactivate(&mut self) {
        if self.active {
            self.active = false;
            // SAFETY: paired with AudioUnitInitialize.
            unsafe { AudioUnitUninitialize(self.unit) };
        }
    }

    fn latency(&self) -> u32 {
        let mut seconds = 0.0f64;
        if self.get(Latency, GLOBAL, 0, &mut seconds) != 0 {
            return 0;
        }
        (seconds * self.shared.sample_rate).round().max(0.0) as u32
    }

    fn process(
        &mut self,
        buffers: ProcessBuffers<'_, '_>,
        events: &[Event],
        transport: Transport,
    ) -> Result<(), HostError> {
        let frames = buffers.frames;
        let silent = |outputs: &mut [&mut [f32]]| {
            for o in outputs.iter_mut() {
                o[..frames].fill(0.0);
            }
        };
        if !self.active {
            silent(buffers.outputs);
            return Err(err("not active"));
        }
        if self.takes_midi() {
            for e in events {
                if matches!(e.kind, EventKind::NoteEnd { .. }) {
                    continue;
                }
                let (m, n) = e.kind.to_midi();
                if n > 0 {
                    let offset = (e.time as usize).min(frames.saturating_sub(1)) as u32;
                    // SAFETY: the unit's MIDI entry point.
                    unsafe {
                        MusicDeviceMIDIEvent(
                            self.unit,
                            m[0] as u32,
                            m.get(1).copied().unwrap_or(0) as u32,
                            if n > 2 { m[2] as u32 } else { 0 },
                            offset,
                        )
                    };
                }
            }
        }
        let s = &mut *self.shared;
        s.transport = transport;
        s.input_count = buffers.inputs.len().min(self.channels.0);
        for (c, input) in buffers.inputs.iter().take(MAX_CHANNELS).enumerate() {
            s.inputs[c] = input.as_ptr();
        }
        let outs = self.channels.1;
        let list = &mut *self.list;
        list.count = outs as u32;
        for (c, slot) in list.buffers.iter_mut().enumerate().take(outs) {
            // channels the caller has no buffer for: the unit renders into its own
            *slot = match buffers.outputs.get_mut(c) {
                Some(o) => Buffer {
                    channels: 1,
                    bytes: (frames * 4) as u32,
                    data: o.as_mut_ptr() as *mut c_void,
                },
                None => Buffer {
                    channels: 1,
                    bytes: 0,
                    data: ptr::null_mut(),
                },
            };
        }
        let time = TimeStamp {
            sample_time: s.time,
            flags: 1, // sample time valid
            ..Default::default()
        };
        let mut flags = 0u32;
        // SAFETY: the buffer list points at the caller's outputs for `frames`.
        let status =
            unsafe { AudioUnitRender(self.unit, &mut flags, &time, 0, frames as u32, list) };
        s.time += frames as f64;
        s.inputs = [ptr::null(); MAX_CHANNELS];
        s.input_count = 0;
        if status != 0 {
            silent(buffers.outputs);
            return Err(err(format!(
                "the Audio Unit failed to render (error {status})"
            )));
        }
        // a unit may answer with its own buffers instead of filling ours
        for c in 0..outs.min(buffers.outputs.len()) {
            let b = list.buffers[c];
            let out = &mut buffers.outputs[c];
            if b.data != out.as_mut_ptr() as *mut c_void && !b.data.is_null() {
                let n = frames.min(b.bytes as usize / 4);
                // SAFETY: the unit's buffer of `bytes`, valid until the next render.
                out[..n].copy_from_slice(unsafe {
                    std::slice::from_raw_parts(b.data as *const f32, n)
                });
            }
        }
        for o in buffers.outputs.iter_mut().skip(outs) {
            o[..frames].fill(0.0);
        }
        Ok(())
    }

    fn output_events(&self) -> &[Event] {
        &[]
    }

    fn take_param_changes(&mut self) -> Vec<ParamChange> {
        Vec::new()
    }

    fn save_state(&mut self) -> Result<Vec<u8>, HostError> {
        let mut plist: CFTypeRef = ptr::null();
        check(
            self.get(ClassInfo, GLOBAL, 0, &mut plist),
            "read the Audio Unit's state",
        )?;
        if plist.is_null() {
            return Err(err("the Audio Unit has no state"));
        }
        // SAFETY: a property list we own and release; the data is ours too.
        unsafe {
            let data = CFPropertyListCreateData(ptr::null(), plist, 200, 0, ptr::null_mut());
            CFRelease(plist);
            if data.is_null() {
                return Err(err("couldn't encode the Audio Unit's state"));
            }
            let bytes =
                std::slice::from_raw_parts(CFDataGetBytePtr(data), CFDataGetLength(data) as usize)
                    .to_vec();
            CFRelease(data);
            Ok(bytes)
        }
    }

    fn load_state(&mut self, state: &[u8]) -> Result<(), HostError> {
        // SAFETY: decoding bytes into a property list we release.
        unsafe {
            let data = CFDataCreate(ptr::null(), state.as_ptr(), state.len() as isize);
            if data.is_null() {
                return Err(err("couldn't read the state"));
            }
            let plist = CFPropertyListCreateWithData(
                ptr::null(),
                data,
                0,
                ptr::null_mut(),
                ptr::null_mut(),
            );
            CFRelease(data);
            if plist.is_null() {
                return Err(err("not an Audio Unit state"));
            }
            let status = self.set(ClassInfo, GLOBAL, 0, &plist);
            CFRelease(plist);
            check(status, "restore the Audio Unit's state")
        }
    }

    fn has_editor(&self) -> bool {
        false
    }

    fn open_editor(&mut self, _parent: ParentWindow) -> Result<(u32, u32), EditorError> {
        Err(EditorError("Audio Unit editors aren't hosted yet".into()))
    }

    fn close_editor(&mut self) {}

    fn can_resize_editor(&self) -> bool {
        false
    }

    fn resize_editor(&mut self, _width: u32, _height: u32) -> Option<(u32, u32)> {
        None
    }

    fn idle(&mut self) {}
}

impl Drop for AuPlugin {
    fn drop(&mut self) {
        self.deactivate();
        // SAFETY: the instance from AudioComponentInstanceNew, once.
        unsafe { AudioComponentInstanceDispose(self.unit) };
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ids_round_trip() {
        let d = parse_id("aumu:dls :appl").unwrap();
        assert_eq!(d.kind, code(b"aumu"));
        assert_eq!(four(d.sub_type), "dls ");
        assert_eq!(four(d.manufacturer), "appl");
        assert!(parse_id("aumu:dls").is_none());
    }
}
