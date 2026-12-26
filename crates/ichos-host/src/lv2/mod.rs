//! Hosting LV2 plugins: bundles are read with our own Turtle reader, so no
//! C libraries (lilv, serd) are needed.
//!
//! Supported: audio, control and CV ports, MIDI in and out through atom
//! sequences, sidechain inputs, latency reporting, `lv2:enabled` as a
//! bypass parameter, the URID, options, bounded-block-length and worker
//! features (work is done straight away, which suits offline and most live
//! use), and state. Not yet: plugin UIs, `time:Position` transport atoms,
//! presets, and state's file-path features.

mod turtle;

use crate::{
    HostError, HostParam, HostedPlugin, ParamChange, PluginDescription, PluginFormat,
    ProcessBuffers, err,
};
use ichos_core::{EditorError, Event, EventKind, ParentWindow, Transport};
use std::collections::HashMap;
use std::ffi::{CStr, CString, c_char, c_void};
use std::path::{Path, PathBuf};
use std::ptr;
use std::sync::{Arc, Mutex};
use turtle::{Graph, RDF_TYPE, Term};

const LV2: &str = "http://lv2plug.in/ns/lv2core#";
const ATOM: &str = "http://lv2plug.in/ns/ext/atom#";
const DOAP: &str = "http://usefulinc.com/ns/doap#";
const FOAF: &str = "http://xmlns.com/foaf/0.1/";
const RDFS: &str = "http://www.w3.org/2000/01/rdf-schema#";
const PPROPS: &str = "http://lv2plug.in/ns/ext/port-props#";
const MIDI_EVENT: &str = "http://lv2plug.in/ns/ext/midi#MidiEvent";
const URID_MAP: &str = "http://lv2plug.in/ns/ext/urid#map";
const URID_UNMAP: &str = "http://lv2plug.in/ns/ext/urid#unmap";
const OPTIONS: &str = "http://lv2plug.in/ns/ext/options#options";
const BOUNDED: &str = "http://lv2plug.in/ns/ext/buf-size#boundedBlockLength";
const WORKER_SCHEDULE: &str = "http://lv2plug.in/ns/ext/worker#schedule";
const WORKER_INTERFACE: &str = "http://lv2plug.in/ns/ext/worker#interface";
const STATE_INTERFACE: &str = "http://lv2plug.in/ns/ext/state#interface";
const MAX_BLOCK: &str = "http://lv2plug.in/ns/ext/buf-size#maxBlockLength";
const MIN_BLOCK: &str = "http://lv2plug.in/ns/ext/buf-size#minBlockLength";
const NOMINAL_BLOCK: &str = "http://lv2plug.in/ns/ext/buf-size#nominalBlockLength";
const SEQ_SIZE: &str = "http://lv2plug.in/ns/ext/buf-size#sequenceSize";
const SAMPLE_RATE: &str = "http://lv2plug.in/ns/ext/parameters#sampleRate";
const ATOM_INT: &str = "http://lv2plug.in/ns/ext/atom#Int";
const ATOM_FLOAT: &str = "http://lv2plug.in/ns/ext/atom#Float";

/// Features a plugin may require that need nothing from the host, or that
/// the host provides.
const SUPPORTED: &[&str] = &[
    URID_MAP,
    URID_UNMAP,
    OPTIONS,
    BOUNDED,
    WORKER_SCHEDULE,
    "http://lv2plug.in/ns/lv2core#hardRTCapable",
    "http://lv2plug.in/ns/lv2core#inPlaceBroken",
    "http://lv2plug.in/ns/lv2core#isLive",
    "http://lv2plug.in/ns/ext/state#threadSafeRestore",
    "http://lv2plug.in/ns/ext/state#loadDefaultState",
];

/// Atom sequence buffers: 64 KiB each.
const ATOM_BYTES: usize = 65_536;

fn uri(ns: &str, name: &str) -> String {
    format!("{ns}{name}")
}

fn file_uri(path: &Path) -> String {
    path_to_uri(&path.to_string_lossy(), cfg!(windows))
}

/// `C:\a b` is `file:///C:/a%20b`, and `\\server\share` `file://server/share`.
fn path_to_uri(path: &str, windows: bool) -> String {
    let mut s = String::from("file://");
    let path = if windows {
        // the prefix of canonical paths
        let path = path
            .strip_prefix(r"\\?\")
            .unwrap_or(path)
            .replace('\\', "/");
        match path.strip_prefix("//") {
            Some(share) => share.to_owned(),
            None => format!("/{}", path.trim_start_matches('/')),
        }
    } else {
        path.to_owned()
    };
    for c in path.chars() {
        match c {
            ' ' => s.push_str("%20"),
            '#' => s.push_str("%23"),
            '%' => s.push_str("%25"),
            c => s.push(c),
        }
    }
    s
}

fn uri_path(uri: &str) -> Option<PathBuf> {
    uri_to_path(uri, cfg!(windows)).map(PathBuf::from)
}

fn uri_to_path(uri: &str, windows: bool) -> Option<String> {
    let rest = uri.strip_prefix("file://")?;
    let rest = rest.strip_prefix("localhost").unwrap_or(rest);
    let mut out = Vec::new();
    let b = rest.as_bytes();
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'%'
            && let Some(v) = b
                .get(i + 1..i + 3)
                .and_then(|h| std::str::from_utf8(h).ok())
                .and_then(|h| u8::from_str_radix(h, 16).ok())
        {
            out.push(v);
            i += 3;
            continue;
        }
        out.push(b[i]);
        i += 1;
    }
    let s = String::from_utf8_lossy(&out).into_owned();
    Some(match s.strip_prefix('/') {
        Some(path) if windows => path.replace('/', "\\"),
        None if windows => format!(r"\\{}", s.replace('/', "\\")),
        _ => s,
    })
}

// ---- what a bundle says ----

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Kind {
    Audio,
    Control,
    Atom,
    Cv,
}

#[derive(Debug, Clone)]
struct PortInfo {
    index: u32,
    symbol: String,
    name: String,
    kind: Kind,
    output: bool,
    default: f32,
    min: f32,
    max: f32,
    toggled: bool,
    integer: bool,
    logarithmic: bool,
    sidechain: bool,
    /// `lv2:designation lv2:latency`, or the older `lv2:reportsLatency`.
    latency: bool,
    enabled: bool,
    free_wheeling: bool,
    sample_rate: bool,
    midi: bool,
    scale: Vec<(f32, String)>,
}

/// One plugin's metadata, as its bundle describes it.
#[derive(Debug, Clone)]
struct Info {
    description: PluginDescription,
    binary: PathBuf,
    ports: Vec<PortInfo>,
    required: Vec<String>,
}

/// Reads every plugin a bundle declares.
fn read_bundle(bundle: &Path) -> Result<Vec<Info>, HostError> {
    let manifest = bundle.join("manifest.ttl");
    let text = std::fs::read_to_string(&manifest)
        .map_err(|e| err(format!("{}: {e}", manifest.display())))?;
    let mut g = Graph::default();
    g.read(&text, &file_uri(&manifest))
        .map_err(|e| err(format!("{}: {e}", manifest.display())))?;
    let plugin_type = Term::Iri(uri(LV2, "Plugin"));
    let plugins: Vec<Term> = g.subjects(RDF_TYPE, &plugin_type).cloned().collect();
    // read every file the manifest points to, once
    let mut seen = Vec::new();
    for p in &plugins {
        let also: Vec<String> = g
            .objects(p, &uri(RDFS, "seeAlso"))
            .filter_map(|t| t.iri().map(str::to_owned))
            .collect();
        for file in also {
            if seen.contains(&file) {
                continue;
            }
            seen.push(file.clone());
            let Some(path) = uri_path(&file) else {
                continue;
            };
            match std::fs::read_to_string(&path) {
                Ok(text) => g
                    .read(&text, &file)
                    .map_err(|e| err(format!("{}: {e}", path.display())))?,
                Err(e) => log::warn!("{}: {e}", path.display()),
            }
        }
    }
    let mut found = Vec::new();
    for p in &plugins {
        let Some(id) = p.iri() else { continue };
        let Some(binary) = g
            .object(p, &uri(LV2, "binary"))
            .and_then(Term::iri)
            .and_then(uri_path)
        else {
            continue;
        };
        let text = |s: &Term, pred: &str| g.object(s, pred).and_then(Term::text).map(str::to_owned);
        let vendor = g
            .object(p, &uri(DOAP, "maintainer"))
            .or_else(|| g.object(p, &uri(DOAP, "developer")))
            .and_then(|m| text(m, &uri(FOAF, "name")))
            .unwrap_or_default();
        let num = |s: &Term, pred: &str| g.object(s, pred).and_then(Term::number);
        let version = match (
            num(p, &uri(LV2, "minorVersion")),
            num(p, &uri(LV2, "microVersion")),
        ) {
            (Some(minor), Some(micro)) => format!("{minor}.{micro}"),
            _ => String::new(),
        };
        let is = |s: &Term, ns: &str, t: &str| g.has(s, RDF_TYPE, &Term::Iri(uri(ns, t)));
        let mut ports = Vec::new();
        for port in g.objects(p, &uri(LV2, "port")) {
            let kind = if is(port, LV2, "AudioPort") {
                Kind::Audio
            } else if is(port, LV2, "ControlPort") {
                Kind::Control
            } else if is(port, ATOM, "AtomPort") {
                Kind::Atom
            } else if is(port, LV2, "CVPort") {
                Kind::Cv
            } else {
                return Err(err(format!(
                    "{id}: a port of a type this host doesn't know"
                )));
            };
            let prop = |ns: &str, name: &str| {
                g.has(port, &uri(LV2, "portProperty"), &Term::Iri(uri(ns, name)))
            };
            let designated =
                |name: &str| g.has(port, &uri(LV2, "designation"), &Term::Iri(uri(LV2, name)));
            let index = num(port, &uri(LV2, "index"))
                .ok_or_else(|| err(format!("{id}: a port without lv2:index")))?;
            let min = num(port, &uri(LV2, "minimum"));
            let max = num(port, &uri(LV2, "maximum"));
            let toggled = prop(LV2, "toggled");
            let (min, max) = match (min, max) {
                (Some(a), Some(b)) if b > a => (a as f32, b as f32),
                _ if toggled => (0.0, 1.0),
                (Some(a), _) => (a as f32, a as f32 + 1.0),
                _ => (0.0, 1.0),
            };
            let mut scale: Vec<(f32, String)> = g
                .objects(port, &uri(LV2, "scalePoint"))
                .filter_map(|sp| {
                    let v = num(sp, &format!("{}value", turtle::RDF))?;
                    Some((v as f32, text(sp, &uri(RDFS, "label"))?))
                })
                .collect();
            scale.sort_by(|a, b| a.0.total_cmp(&b.0));
            ports.push(PortInfo {
                index: index as u32,
                symbol: text(port, &uri(LV2, "symbol")).unwrap_or_default(),
                name: text(port, &uri(LV2, "name")).unwrap_or_default(),
                kind,
                output: is(port, LV2, "OutputPort"),
                default: num(port, &uri(LV2, "default"))
                    .map_or(min, |d| d as f32)
                    .clamp(min, max),
                min,
                max,
                toggled,
                integer: prop(LV2, "integer") || prop(LV2, "enumeration"),
                logarithmic: prop(PPROPS, "logarithmic") && min > 0.0,
                sidechain: prop(LV2, "isSideChain"),
                latency: designated("latency") || prop(LV2, "reportsLatency"),
                enabled: designated("enabled"),
                free_wheeling: designated("freeWheeling"),
                sample_rate: g.has(
                    port,
                    &uri(LV2, "designation"),
                    &Term::Iri(SAMPLE_RATE.into()),
                ),
                midi: g.has(port, &uri(ATOM, "supports"), &Term::Iri(MIDI_EVENT.into())),
                scale,
            });
        }
        ports.sort_by_key(|p| p.index);
        if ports.iter().enumerate().any(|(i, p)| p.index != i as u32) {
            return Err(err(format!("{id}: its port indexes have gaps")));
        }
        let required = g
            .objects(p, &uri(LV2, "requiredFeature"))
            .filter_map(|t| t.iri().map(str::to_owned))
            .collect();
        let instrument = is(p, LV2, "InstrumentPlugin")
            || (ports
                .iter()
                .any(|p| p.kind == Kind::Atom && p.midi && !p.output)
                && !ports.iter().any(|p| p.kind == Kind::Audio && !p.output));
        found.push(Info {
            description: PluginDescription {
                format: PluginFormat::Lv2,
                path: bundle.to_path_buf(),
                id: id.to_owned(),
                name: text(p, &uri(DOAP, "name")).unwrap_or_else(|| id.to_owned()),
                vendor,
                version,
                instrument,
            },
            binary,
            ports,
            required,
        });
    }
    Ok(found)
}

pub(crate) fn describe(bundle: &Path) -> Result<Vec<PluginDescription>, HostError> {
    Ok(read_bundle(bundle)?
        .into_iter()
        .map(|i| i.description)
        .collect())
}

// ---- the C side ----

#[repr(C)]
struct Feature {
    uri: *const c_char,
    data: *mut c_void,
}

#[repr(C)]
struct Descriptor {
    uri: *const c_char,
    instantiate: unsafe extern "C" fn(
        *const Descriptor,
        f64,
        *const c_char,
        *const *const Feature,
    ) -> *mut c_void,
    connect_port: unsafe extern "C" fn(*mut c_void, u32, *mut c_void),
    activate: Option<unsafe extern "C" fn(*mut c_void)>,
    run: unsafe extern "C" fn(*mut c_void, u32),
    deactivate: Option<unsafe extern "C" fn(*mut c_void)>,
    cleanup: unsafe extern "C" fn(*mut c_void),
    extension_data: Option<unsafe extern "C" fn(*const c_char) -> *const c_void>,
}

#[repr(C)]
struct UridMap {
    handle: *mut c_void,
    map: unsafe extern "C" fn(*mut c_void, *const c_char) -> u32,
}

#[repr(C)]
struct UridUnmap {
    handle: *mut c_void,
    unmap: unsafe extern "C" fn(*mut c_void, u32) -> *const c_char,
}

#[repr(C)]
struct OptionEntry {
    context: u32,
    subject: u32,
    key: u32,
    size: u32,
    type_: u32,
    value: *const c_void,
}

#[repr(C)]
struct WorkerSchedule {
    handle: *mut c_void,
    schedule_work: unsafe extern "C" fn(*mut c_void, u32, *const c_void) -> u32,
}

type Respond = unsafe extern "C" fn(*mut c_void, u32, *const c_void) -> u32;

#[repr(C)]
struct WorkerInterface {
    work: unsafe extern "C" fn(*mut c_void, Respond, *mut c_void, u32, *const c_void) -> u32,
    work_response: unsafe extern "C" fn(*mut c_void, u32, *const c_void) -> u32,
    end_run: Option<unsafe extern "C" fn(*mut c_void) -> u32>,
}

type Store = unsafe extern "C" fn(*mut c_void, u32, *const c_void, usize, u32, u32) -> u32;
type Retrieve =
    unsafe extern "C" fn(*mut c_void, u32, *mut usize, *mut u32, *mut u32) -> *const c_void;

#[repr(C)]
struct StateInterface {
    save: unsafe extern "C" fn(*mut c_void, Store, *mut c_void, u32, *const *const Feature) -> u32,
    restore:
        unsafe extern "C" fn(*mut c_void, Retrieve, *mut c_void, u32, *const *const Feature) -> u32,
}

/// URIs to numbers and back, shared by every plugin the process loads.
struct Urids {
    inner: Mutex<(HashMap<String, u32>, Vec<CString>)>,
}

impl Urids {
    fn get() -> &'static Urids {
        static URIDS: std::sync::OnceLock<Urids> = std::sync::OnceLock::new();
        URIDS.get_or_init(|| Urids {
            inner: Mutex::new((HashMap::new(), Vec::new())),
        })
    }

    fn map(&self, uri: &str) -> u32 {
        let mut g = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(&id) = g.0.get(uri) {
            return id;
        }
        let Ok(c) = CString::new(uri) else { return 0 };
        g.1.push(c);
        let id = g.1.len() as u32;
        g.0.insert(uri.to_owned(), id);
        id
    }

    /// The URI's C string, which lives as long as the process.
    fn unmap(&self, id: u32) -> Option<*const c_char> {
        let g = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        g.1.get(id.checked_sub(1)? as usize).map(|c| c.as_ptr())
    }

    fn unmap_string(&self, id: u32) -> Option<String> {
        // SAFETY: unmap's pointers live as long as the process.
        self.unmap(id)
            .map(|p| unsafe { CStr::from_ptr(p) }.to_string_lossy().into_owned())
    }
}

/// The atom types `process` writes and reads, looked up beforehand: building
/// their URIs allocates, and the table is behind a lock.
struct AtomTypes {
    sequence: u32,
    chunk: u32,
    midi: u32,
}

impl AtomTypes {
    fn new() -> Self {
        let urids = Urids::get();
        Self {
            sequence: urids.map(&uri(ATOM, "Sequence")),
            chunk: urids.map(&uri(ATOM, "Chunk")),
            midi: urids.map(MIDI_EVENT),
        }
    }
}

unsafe extern "C" fn map_fn(_: *mut c_void, uri: *const c_char) -> u32 {
    if uri.is_null() {
        return 0;
    }
    // SAFETY: the plugin passes a C string.
    let uri = unsafe { CStr::from_ptr(uri) }.to_string_lossy();
    Urids::get().map(&uri)
}

unsafe extern "C" fn unmap_fn(_: *mut c_void, id: u32) -> *const c_char {
    Urids::get().unmap(id).unwrap_or(ptr::null())
}

/// Work scheduled during `run`, done straight away; responses are handed
/// back once `run` returns.
struct Worker {
    instance: *mut c_void,
    iface: *const WorkerInterface,
    /// Responses: length-prefixed, in one preallocated buffer.
    responses: Vec<u8>,
}

unsafe extern "C" fn schedule_fn(handle: *mut c_void, size: u32, data: *const c_void) -> u32 {
    // SAFETY: the handle is the plugin's boxed Worker, alive while it is.
    let w = unsafe { &mut *(handle as *mut Worker) };
    if w.iface.is_null() || w.instance.is_null() {
        return 1; // LV2_WORKER_ERR_UNKNOWN
    }
    // SAFETY: the plugin's own worker interface and instance.
    unsafe { ((*w.iface).work)(w.instance, respond_fn, handle, size, data) }
}

unsafe extern "C" fn respond_fn(handle: *mut c_void, size: u32, data: *const c_void) -> u32 {
    // SAFETY: as in schedule_fn.
    let w = unsafe { &mut *(handle as *mut Worker) };
    if w.responses.len() + 4 + size as usize > w.responses.capacity() {
        return 2; // LV2_WORKER_ERR_NO_SPACE
    }
    w.responses.extend_from_slice(&size.to_le_bytes());
    // SAFETY: the plugin passes `size` bytes.
    w.responses
        .extend_from_slice(unsafe { std::slice::from_raw_parts(data as *const u8, size as usize) });
    0
}

/// Properties a plugin stored, keyed by URID.
struct StateStore {
    entries: Vec<(u32, u32, u32, Vec<u8>)>,
}

unsafe extern "C" fn store_fn(
    h: *mut c_void,
    key: u32,
    value: *const c_void,
    size: usize,
    type_: u32,
    flags: u32,
) -> u32 {
    // SAFETY: the handle is our StateStore for the duration of the call.
    let s = unsafe { &mut *(h as *mut StateStore) };
    if value.is_null() && size > 0 {
        return 1;
    }
    // SAFETY: the plugin passes `size` bytes.
    let bytes = if size == 0 {
        Vec::new()
    } else {
        unsafe { std::slice::from_raw_parts(value as *const u8, size) }.to_vec()
    };
    s.entries.retain(|e| e.0 != key);
    s.entries.push((key, type_, flags, bytes));
    0
}

unsafe extern "C" fn retrieve_fn(
    h: *mut c_void,
    key: u32,
    size: *mut usize,
    type_: *mut u32,
    flags: *mut u32,
) -> *const c_void {
    // SAFETY: as in store_fn.
    let s = unsafe { &*(h as *const StateStore) };
    let Some(e) = s.entries.iter().find(|e| e.0 == key) else {
        return ptr::null();
    };
    // SAFETY: the out-pointers may be null; when not, they're the plugin's.
    unsafe {
        if !size.is_null() {
            *size = e.3.len();
        }
        if !type_.is_null() {
            *type_ = e.1;
        }
        if !flags.is_null() {
            *flags = e.2;
        }
    }
    e.3.as_ptr() as *const c_void
}

// ---- a loaded plugin ----

/// Feature data that must stay put while the instance lives.
struct Features {
    map: Box<UridMap>,
    unmap: Box<UridUnmap>,
    schedule: Box<WorkerSchedule>,
    worker: Box<Worker>,
    _option_values: Box<[i32; 4]>,
    _rate_value: Box<f32>,
    options: Box<[OptionEntry; 6]>,
    _uris: Vec<CString>,
    list: Vec<Feature>,
    pointers: Vec<*const Feature>,
}

impl Features {
    fn new(max_frames: usize, rate: f64) -> Box<Self> {
        let urids = Urids::get();
        let int = urids.map(ATOM_INT);
        let max = max_frames.min(i32::MAX as usize) as i32;
        let option_values = Box::new([1, max, max, ATOM_BYTES as i32]);
        let rate_value = Box::new(rate as f32);
        let opt = |key: &str, ty: u32, value: *const c_void, size: u32| OptionEntry {
            context: 0, // LV2_OPTIONS_INSTANCE
            subject: 0,
            key: urids.map(key),
            size,
            type_: ty,
            value,
        };
        let v = option_values.as_ptr();
        let options = Box::new([
            opt(MIN_BLOCK, int, v as *const c_void, 4),
            opt(MAX_BLOCK, int, v.wrapping_add(1) as *const c_void, 4),
            opt(NOMINAL_BLOCK, int, v.wrapping_add(2) as *const c_void, 4),
            opt(SEQ_SIZE, int, v.wrapping_add(3) as *const c_void, 4),
            opt(
                SAMPLE_RATE,
                urids.map(ATOM_FLOAT),
                &*rate_value as *const f32 as *const c_void,
                4,
            ),
            OptionEntry {
                context: 0,
                subject: 0,
                key: 0,
                size: 0,
                type_: 0,
                value: ptr::null(),
            },
        ]);
        let mut worker = Box::new(Worker {
            instance: ptr::null_mut(),
            iface: ptr::null(),
            responses: Vec::with_capacity(ATOM_BYTES),
        });
        let mut f = Box::new(Self {
            map: Box::new(UridMap {
                handle: ptr::null_mut(),
                map: map_fn,
            }),
            unmap: Box::new(UridUnmap {
                handle: ptr::null_mut(),
                unmap: unmap_fn,
            }),
            schedule: Box::new(WorkerSchedule {
                handle: &mut *worker as *mut Worker as *mut c_void,
                schedule_work: schedule_fn,
            }),
            worker,
            _option_values: option_values,
            _rate_value: rate_value,
            options,
            _uris: Vec::new(),
            list: Vec::new(),
            pointers: Vec::new(),
        });
        let add = |f: &mut Features, uri: &str, data: *mut c_void| {
            let c = CString::new(uri).expect("a feature URI");
            f.list.push(Feature {
                uri: c.as_ptr(),
                data,
            });
            f._uris.push(c);
        };
        let map = &mut *f.map as *mut UridMap as *mut c_void;
        let unmap = &mut *f.unmap as *mut UridUnmap as *mut c_void;
        let options = f.options.as_ptr() as *mut c_void;
        let schedule = &mut *f.schedule as *mut WorkerSchedule as *mut c_void;
        add(&mut f, URID_MAP, map);
        add(&mut f, URID_UNMAP, unmap);
        add(&mut f, OPTIONS, options);
        add(&mut f, BOUNDED, ptr::null_mut());
        add(&mut f, WORKER_SCHEDULE, schedule);
        f.pointers = f.list.iter().map(|x| x as *const Feature).collect();
        f.pointers.push(ptr::null());
        f
    }
}

/// An instance and what it was made with.
struct Instance {
    descriptor: *const Descriptor,
    handle: *mut c_void,
    features: Box<Features>,
    rate: f64,
    max_frames: usize,
    worker: *const WorkerInterface,
    state: *const StateInterface,
}

impl Drop for Instance {
    fn drop(&mut self) {
        // SAFETY: the instance came from this descriptor and is destroyed once.
        unsafe { ((*self.descriptor).cleanup)(self.handle) };
    }
}

/// An LV2 plugin instance.
pub(crate) struct Lv2Plugin {
    info: Info,
    instance: Option<Instance>,
    active: bool,
    /// One float per port; control ports read and write theirs.
    controls: Box<[f32]>,
    /// Input copies of audio and CV, and silent buffers for unused ports.
    audio: Vec<Vec<f32>>,
    /// Atom sequences, as u64s for alignment.
    atoms: Vec<Vec<u64>>,
    atom_types: AtomTypes,
    main_in: Vec<usize>,
    side_in: Vec<usize>,
    main_out: Vec<usize>,
    midi_in: Option<usize>,
    events: Vec<Event>,
    latency_port: Option<usize>,
    _lib: Arc<libloading::Library>,
}

// SAFETY: the instance is only used from one thread at a time, as the
// HostedPlugin contract says.
unsafe impl Send for Lv2Plugin {}

pub(crate) fn load(description: &PluginDescription) -> Result<Lv2Plugin, HostError> {
    let info = read_bundle(&description.path)?
        .into_iter()
        .find(|i| i.description.id == description.id)
        .ok_or_else(|| {
            err(format!(
                "{}: no plugin {}",
                description.path.display(),
                description.id
            ))
        })?;
    let missing: Vec<&str> = info
        .required
        .iter()
        .map(String::as_str)
        .filter(|f| !SUPPORTED.contains(f))
        .collect();
    if !missing.is_empty() {
        return Err(err(format!(
            "{} needs features this host doesn't have: {}",
            info.description.name,
            missing.join(", ")
        )));
    }
    // SAFETY: loading a plugin library runs its initializers; that's what
    // hosting means.
    let lib = unsafe { libloading::Library::new(&info.binary) }
        .map_err(|e| err(format!("{}: {e}", info.binary.display())))?;
    let ports = &info.ports;
    let pick = |f: &dyn Fn(&PortInfo) -> bool| -> Vec<usize> {
        ports
            .iter()
            .filter(|p| f(p))
            .map(|p| p.index as usize)
            .collect()
    };
    let main_in = pick(&|p| p.kind == Kind::Audio && !p.output && !p.sidechain);
    let side_in = pick(&|p| p.kind == Kind::Audio && !p.output && p.sidechain);
    let main_out = pick(&|p| p.kind == Kind::Audio && p.output);
    let midi_in = ports
        .iter()
        .find(|p| p.kind == Kind::Atom && !p.output && p.midi)
        .map(|p| p.index as usize);
    let latency_port = ports
        .iter()
        .find(|p| p.kind == Kind::Control && p.output && p.latency)
        .map(|p| p.index as usize);
    let controls = ports.iter().map(|p| p.default).collect();
    let mut plugin = Lv2Plugin {
        audio: vec![Vec::new(); ports.len()],
        atoms: ports
            .iter()
            .map(|p| {
                if p.kind == Kind::Atom {
                    vec![0u64; ATOM_BYTES / 8]
                } else {
                    Vec::new()
                }
            })
            .collect(),
        atom_types: AtomTypes::new(),
        info,
        instance: None,
        active: false,
        controls,
        main_in,
        side_in,
        main_out,
        midi_in,
        events: Vec::with_capacity(1024),
        latency_port,
        _lib: Arc::new(lib),
    };
    plugin.instantiate(48_000.0, 4096)?;
    Ok(plugin)
}

impl Lv2Plugin {
    fn instantiate(&mut self, rate: f64, max_frames: usize) -> Result<(), HostError> {
        // keep the state across a new instance
        let state = match self.instance.is_some() {
            true => Some(self.save_state()?),
            false => None,
        };
        self.instance = None;
        let id =
            CString::new(self.info.description.id.clone()).map_err(|_| err("a bad plugin URI"))?;
        // SAFETY: lv2_descriptor is LV2's entry point.
        let entry: libloading::Symbol<unsafe extern "C" fn(u32) -> *const Descriptor> =
            unsafe { self._lib.get(b"lv2_descriptor\0") }
                .map_err(|e| err(format!("{}: {e}", self.info.binary.display())))?;
        let mut descriptor = ptr::null();
        for i in 0..10_000 {
            // SAFETY: the library's own entry point; returns null at the end.
            let d = unsafe { entry(i) };
            if d.is_null() {
                break;
            }
            // SAFETY: a descriptor's URI is a C string.
            if unsafe { CStr::from_ptr((*d).uri) } == id.as_c_str() {
                descriptor = d;
                break;
            }
        }
        if descriptor.is_null() {
            return Err(err(format!(
                "{}: the library has no {}",
                self.info.binary.display(),
                self.info.description.id
            )));
        }
        let features = Features::new(max_frames, rate);
        let mut bundle = self.info.description.path.to_string_lossy().into_owned();
        if !bundle.ends_with(std::path::MAIN_SEPARATOR) {
            bundle.push(std::path::MAIN_SEPARATOR);
        }
        let bundle = CString::new(bundle).map_err(|_| err("a bad bundle path"))?;
        // SAFETY: the descriptor's instantiate, with features that outlive it.
        let handle = unsafe {
            ((*descriptor).instantiate)(
                descriptor,
                rate,
                bundle.as_ptr(),
                features.pointers.as_ptr(),
            )
        };
        if handle.is_null() {
            return Err(err(format!(
                "{} wouldn't instantiate",
                self.info.description.name
            )));
        }
        let ext = |uri: &str| -> *const c_void {
            let c = CString::new(uri).expect("an extension URI");
            // SAFETY: the plugin's extension_data, if it has one.
            unsafe {
                (*descriptor)
                    .extension_data
                    .map_or(ptr::null(), |f| f(c.as_ptr()))
            }
        };
        let worker = ext(WORKER_INTERFACE) as *const WorkerInterface;
        let state_iface = ext(STATE_INTERFACE) as *const StateInterface;
        let mut instance = Instance {
            descriptor,
            handle,
            features,
            rate,
            max_frames,
            worker,
            state: state_iface,
        };
        instance.features.worker.instance = handle;
        instance.features.worker.iface = worker;
        self.instance = Some(instance);
        for p in &self.info.ports {
            let i = p.index as usize;
            match p.kind {
                Kind::Audio | Kind::Cv => self.audio[i] = vec![0.0; max_frames],
                _ => {}
            }
            if p.sample_rate {
                self.controls[i] = rate as f32;
            }
        }
        self.connect_fixed();
        if let Some(state) = state {
            self.load_state(&state)?;
        }
        Ok(())
    }

    /// Connects every port to its own buffer (outputs are reconnected to
    /// the caller's each block).
    fn connect_fixed(&mut self) {
        let Some(inst) = &self.instance else { return };
        for p in &self.info.ports {
            let i = p.index as usize;
            let data: *mut c_void = match p.kind {
                Kind::Control => &mut self.controls[i] as *mut f32 as *mut c_void,
                Kind::Audio | Kind::Cv => self.audio[i].as_mut_ptr() as *mut c_void,
                Kind::Atom => self.atoms[i].as_mut_ptr() as *mut c_void,
            };
            // SAFETY: buffers that live as long as the instance.
            unsafe { ((*inst.descriptor).connect_port)(inst.handle, p.index, data) };
        }
    }

    fn port(&self, id: u32) -> Option<&PortInfo> {
        self.info
            .ports
            .get(id as usize)
            .filter(|p| p.kind == Kind::Control && !p.output && !p.free_wheeling && !p.sample_rate)
    }

    fn to_normal(p: &PortInfo, v: f32) -> f64 {
        if p.enabled {
            return if v > 0.0 { 0.0 } else { 1.0 }; // bypass is "not enabled"
        }
        let t = if p.logarithmic {
            (v / p.min).ln() / (p.max / p.min).ln()
        } else {
            (v - p.min) / (p.max - p.min)
        };
        t.clamp(0.0, 1.0) as f64
    }

    fn from_normal(p: &PortInfo, n: f64) -> f32 {
        let n = n.clamp(0.0, 1.0) as f32;
        if p.enabled {
            return if n >= 0.5 { 0.0 } else { 1.0 };
        }
        if p.toggled {
            return if n >= 0.5 { p.max } else { p.min };
        }
        let v = if p.logarithmic {
            p.min * (p.max / p.min).powf(n)
        } else {
            p.min + n * (p.max - p.min)
        };
        if p.integer { v.round() } else { v }
    }

    fn write_atom_input(&mut self, port: usize, events: &[Event]) {
        let AtomTypes { sequence, midi, .. } = self.atom_types;
        let buf = &mut self.atoms[port];
        // SAFETY: u64s viewed as bytes, the buffer's own length.
        let bytes =
            unsafe { std::slice::from_raw_parts_mut(buf.as_mut_ptr() as *mut u8, buf.len() * 8) };
        let mut at = 16; // atom header + sequence body
        for e in events {
            if matches!(e.kind, EventKind::NoteEnd { .. }) {
                continue;
            }
            let (m, n) = e.kind.to_midi();
            if n == 0 || at + 16 + 8 > bytes.len() {
                continue;
            }
            bytes[at..at + 8].copy_from_slice(&(e.time as i64).to_le_bytes());
            bytes[at + 8..at + 12].copy_from_slice(&(n as u32).to_le_bytes());
            bytes[at + 12..at + 16].copy_from_slice(&midi.to_le_bytes());
            bytes[at + 16..at + 16 + n].copy_from_slice(&m[..n]);
            at += 16 + ((n + 7) & !7);
        }
        bytes[0..4].copy_from_slice(&((at - 8) as u32).to_le_bytes());
        bytes[4..8].copy_from_slice(&sequence.to_le_bytes());
        bytes[8..16].fill(0); // unit 0: frames
    }

    fn read_atom_output(&mut self, port: usize) {
        let midi = self.atom_types.midi;
        let buf = &self.atoms[port];
        // SAFETY: as in write_atom_input.
        let bytes = unsafe { std::slice::from_raw_parts(buf.as_ptr() as *const u8, buf.len() * 8) };
        let size = u32::from_le_bytes(bytes[0..4].try_into().expect("4 bytes")) as usize;
        let end = (8 + size).min(bytes.len());
        let mut at = 16;
        while at + 16 <= end {
            let time = i64::from_le_bytes(bytes[at..at + 8].try_into().expect("8 bytes"));
            let n =
                u32::from_le_bytes(bytes[at + 8..at + 12].try_into().expect("4 bytes")) as usize;
            let ty = u32::from_le_bytes(bytes[at + 12..at + 16].try_into().expect("4 bytes"));
            let body = at + 16;
            if body + n > end {
                break;
            }
            if ty == midi
                && let Some(kind) = EventKind::from_midi(&bytes[body..body + n])
                && self.events.len() < self.events.capacity()
            {
                self.events.push(Event::new(time.max(0) as u32, kind));
            }
            at = body + ((n + 7) & !7);
        }
    }

    /// Readies atom outputs: an empty chunk with room to write into.
    fn clear_atom_outputs(&mut self) {
        let chunk = self.atom_types.chunk;
        for p in &self.info.ports {
            if p.kind == Kind::Atom && p.output {
                let buf = &mut self.atoms[p.index as usize];
                // SAFETY: as in write_atom_input.
                let bytes =
                    unsafe { std::slice::from_raw_parts_mut(buf.as_mut_ptr() as *mut u8, 8) };
                bytes[0..4].copy_from_slice(&((ATOM_BYTES - 8) as u32).to_le_bytes());
                bytes[4..8].copy_from_slice(&chunk.to_le_bytes());
            }
        }
    }
}

const STATE_MAGIC: &[u8; 8] = b"ICHOSLV2";

impl HostedPlugin for Lv2Plugin {
    fn description(&self) -> &PluginDescription {
        &self.info.description
    }

    fn channels(&self) -> (usize, usize, usize) {
        (self.main_in.len(), self.side_in.len(), self.main_out.len())
    }

    fn params(&self) -> Vec<HostParam> {
        self.info
            .ports
            .iter()
            .filter(|p| self.port(p.index).is_some())
            .map(|p| HostParam {
                id: p.index,
                name: p.name.clone(),
                default: Self::to_normal(p, p.default),
                steps: if p.enabled || p.toggled {
                    1
                } else if p.integer {
                    (p.max - p.min).round().max(1.0) as u32
                } else {
                    0
                },
                automatable: true,
                bypass: p.enabled,
            })
            .collect()
    }

    fn param(&self, id: u32) -> Option<f64> {
        let p = self.port(id)?;
        Some(Self::to_normal(p, self.controls[id as usize]))
    }

    fn set_param(&mut self, id: u32, value: f64) {
        if let Some(p) = self.port(id) {
            let v = Self::from_normal(p, value);
            self.controls[id as usize] = v;
        }
    }

    fn param_text(&self, id: u32, value: f64) -> Option<String> {
        let p = self.port(id)?;
        let v = Self::from_normal(p, value);
        if p.enabled {
            return Some(if v > 0.0 { "Off" } else { "Bypassed" }.into());
        }
        if let Some((_, label)) = p.scale.iter().find(|(s, _)| (s - v).abs() < 1e-4) {
            return Some(label.clone());
        }
        Some(if p.toggled {
            if v > p.min { "On" } else { "Off" }.into()
        } else if p.integer {
            format!("{}", v as i64)
        } else if v.abs() >= 100.0 {
            format!("{v:.0}")
        } else {
            format!("{v:.2}")
        })
    }

    fn activate(&mut self, sample_rate: f64, max_frames: usize) -> Result<(), HostError> {
        self.deactivate();
        let max_frames = max_frames.max(1);
        let same = self
            .instance
            .as_ref()
            .is_some_and(|i| i.rate == sample_rate && i.max_frames >= max_frames);
        if !same {
            self.instantiate(sample_rate, max_frames)?;
        }
        let inst = self
            .instance
            .as_ref()
            .ok_or_else(|| err("not instantiated"))?;
        // SAFETY: the instance's activate, once, before run.
        if let Some(f) = unsafe { (*inst.descriptor).activate } {
            unsafe { f(inst.handle) };
        }
        self.active = true;
        Ok(())
    }

    fn deactivate(&mut self) {
        if !self.active {
            return;
        }
        self.active = false;
        if let Some(inst) = &self.instance {
            // SAFETY: paired with activate.
            if let Some(f) = unsafe { (*inst.descriptor).deactivate } {
                unsafe { f(inst.handle) };
            }
        }
    }

    fn latency(&self) -> u32 {
        self.latency_port
            .map_or(0, |i| self.controls[i].max(0.0) as u32)
    }

    fn process(
        &mut self,
        buffers: ProcessBuffers<'_, '_>,
        events: &[Event],
        _transport: Transport,
    ) -> Result<(), HostError> {
        let frames = buffers.frames;
        self.events.clear();
        let Some(inst) = &self.instance else {
            return Err(err("not instantiated"));
        };
        if !self.active {
            return Err(err("not active"));
        }
        if frames > inst.max_frames {
            return Err(err("a block longer than activate's max_frames"));
        }
        let (descriptor, handle, worker) = (inst.descriptor, inst.handle, inst.worker);
        for (k, &port) in self.main_in.iter().enumerate() {
            let dst = &mut self.audio[port][..frames];
            match buffers.inputs.get(k) {
                Some(src) => dst.copy_from_slice(&src[..frames]),
                None => dst.fill(0.0),
            }
        }
        for (k, &port) in self.side_in.iter().enumerate() {
            let dst = &mut self.audio[port][..frames];
            match buffers.sidechain.get(k) {
                Some(src) => dst.copy_from_slice(&src[..frames]),
                None => dst.fill(0.0),
            }
        }
        for p in 0..self.info.ports.len() {
            let info = &self.info.ports[p];
            if info.kind == Kind::Atom && !info.output {
                let evs = if Some(p) == self.midi_in { events } else { &[] };
                self.write_atom_input(p, evs);
            }
        }
        self.clear_atom_outputs();
        // outputs go straight to the caller's buffers; spare ones to ours
        for (k, &port) in self.main_out.iter().enumerate() {
            let data = match buffers.outputs.get_mut(k) {
                Some(out) => out.as_mut_ptr(),
                None => self.audio[port].as_mut_ptr(),
            };
            // SAFETY: connect_port is real-time safe; the buffer outlives run.
            unsafe { ((*descriptor).connect_port)(handle, port as u32, data as *mut c_void) };
        }
        // SAFETY: every port is connected, and frames fits the buffers.
        unsafe { ((*descriptor).run)(handle, frames as u32) };
        // reconnect outputs to our own buffers, so nothing dangles
        for &port in &self.main_out {
            // SAFETY: as above.
            unsafe {
                ((*descriptor).connect_port)(
                    handle,
                    port as u32,
                    self.audio[port].as_mut_ptr() as *mut c_void,
                )
            };
        }
        for out in buffers.outputs.iter_mut().skip(self.main_out.len()) {
            out[..frames].fill(0.0);
        }
        // hand back the worker's responses
        let inst = self.instance.as_mut().expect("checked above");
        if !worker.is_null() {
            let responses = &mut inst.features.worker.responses;
            let mut at = 0;
            while at + 4 <= responses.len() {
                let n =
                    u32::from_le_bytes(responses[at..at + 4].try_into().expect("4 bytes")) as usize;
                // SAFETY: the plugin's worker interface, with its own bytes.
                unsafe {
                    ((*worker).work_response)(
                        handle,
                        n as u32,
                        responses[at + 4..].as_ptr() as *const c_void,
                    )
                };
                at += 4 + n;
            }
            responses.clear();
            // SAFETY: as above.
            if let Some(end) = unsafe { (*worker).end_run } {
                unsafe { end(handle) };
            }
        }
        for p in 0..self.info.ports.len() {
            let info = &self.info.ports[p];
            if info.kind == Kind::Atom && info.output && info.midi {
                self.read_atom_output(p);
            }
        }
        Ok(())
    }

    fn output_events(&self) -> &[Event] {
        &self.events
    }

    fn take_param_changes(&mut self) -> Vec<ParamChange> {
        Vec::new()
    }

    fn save_state(&mut self) -> Result<Vec<u8>, HostError> {
        let mut out = STATE_MAGIC.to_vec();
        let put = |out: &mut Vec<u8>, b: &[u8]| {
            out.extend_from_slice(&(b.len() as u32).to_le_bytes());
            out.extend_from_slice(b);
        };
        let controls: Vec<&PortInfo> = self
            .info
            .ports
            .iter()
            .filter(|p| p.kind == Kind::Control && !p.output)
            .collect();
        out.extend_from_slice(&(controls.len() as u32).to_le_bytes());
        for p in controls {
            put(&mut out, p.symbol.as_bytes());
            out.extend_from_slice(&self.controls[p.index as usize].to_le_bytes());
        }
        let mut store = StateStore {
            entries: Vec::new(),
        };
        if let Some(inst) = &self.instance
            && !inst.state.is_null()
        {
            // SAFETY: the plugin's state interface, with our store.
            let status = unsafe {
                ((*inst.state).save)(
                    inst.handle,
                    store_fn,
                    &mut store as *mut StateStore as *mut c_void,
                    3,
                    inst.features.pointers.as_ptr(),
                )
            };
            if status != 0 {
                return Err(err(format!(
                    "{} couldn't save its state ({status})",
                    self.info.description.name
                )));
            }
        }
        let urids = Urids::get();
        out.extend_from_slice(&(store.entries.len() as u32).to_le_bytes());
        for (key, ty, flags, bytes) in &store.entries {
            put(
                &mut out,
                urids.unmap_string(*key).unwrap_or_default().as_bytes(),
            );
            put(
                &mut out,
                urids.unmap_string(*ty).unwrap_or_default().as_bytes(),
            );
            out.extend_from_slice(&flags.to_le_bytes());
            put(&mut out, bytes);
        }
        Ok(out)
    }

    fn load_state(&mut self, state: &[u8]) -> Result<(), HostError> {
        let bad = || err("not an LV2 state saved by Ichos");
        let mut at = 0usize;
        let mut take = |n: usize| -> Result<&[u8], HostError> {
            let s = state
                .get(at..at.checked_add(n).ok_or_else(bad)?)
                .ok_or_else(bad)?;
            at += n;
            Ok(s)
        };
        if take(8)? != STATE_MAGIC {
            return Err(bad());
        }
        let u32_ = |b: &[u8]| u32::from_le_bytes(b.try_into().expect("4 bytes"));
        let mut controls = Vec::new();
        for _ in 0..u32_(take(4)?) {
            let n = u32_(take(4)?) as usize;
            let symbol = String::from_utf8_lossy(take(n)?).into_owned();
            let v = f32::from_le_bytes(take(4)?.try_into().expect("4 bytes"));
            controls.push((symbol, v));
        }
        let urids = Urids::get();
        let mut store = StateStore {
            entries: Vec::new(),
        };
        for _ in 0..u32_(take(4)?) {
            let n = u32_(take(4)?) as usize;
            let key = urids.map(&String::from_utf8_lossy(take(n)?));
            let n = u32_(take(4)?) as usize;
            let ty = urids.map(&String::from_utf8_lossy(take(n)?));
            let flags = u32_(take(4)?);
            let n = u32_(take(4)?) as usize;
            store.entries.push((key, ty, flags, take(n)?.to_vec()));
        }
        for (symbol, v) in controls {
            if let Some(p) = self
                .info
                .ports
                .iter()
                .find(|p| p.symbol == symbol && p.kind == Kind::Control && !p.output)
            {
                self.controls[p.index as usize] = v;
            }
        }
        if let Some(inst) = &self.instance
            && !inst.state.is_null()
            && !store.entries.is_empty()
        {
            // SAFETY: the plugin's state interface, with our store.
            let status = unsafe {
                ((*inst.state).restore)(
                    inst.handle,
                    retrieve_fn,
                    &mut store as *mut StateStore as *mut c_void,
                    3,
                    inst.features.pointers.as_ptr(),
                )
            };
            if status != 0 {
                return Err(err(format!(
                    "{} couldn't restore its state ({status})",
                    self.info.description.name
                )));
            }
        }
        Ok(())
    }

    fn has_editor(&self) -> bool {
        false
    }

    fn open_editor(&mut self, _parent: ParentWindow) -> Result<(u32, u32), EditorError> {
        Err(EditorError("LV2 plugin UIs aren't hosted yet".into()))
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

impl Drop for Lv2Plugin {
    fn drop(&mut self) {
        self.deactivate();
        self.instance = None; // cleanup before the library goes
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn file_uris_round_trip() {
        for (path, uri, windows) in [
            (
                "/a b/c#d%e.lv2/manifest.ttl",
                "file:///a%20b/c%23d%25e.lv2/manifest.ttl",
                false,
            ),
            (r"C:\a b\c.lv2", "file:///C:/a%20b/c.lv2", true),
            (r"\\server\share\c.lv2", "file://server/share/c.lv2", true),
        ] {
            assert_eq!(path_to_uri(path, windows), uri);
            assert_eq!(uri_to_path(uri, windows).as_deref(), Some(path));
        }
        assert_eq!(path_to_uri(r"\\?\C:\a", true), "file:///C:/a");
        assert_eq!(uri_to_path("file://localhost/a", false).unwrap(), "/a");
    }

    #[test]
    fn controls_map_to_normalized_values() {
        let port = |log: bool, int: bool| PortInfo {
            index: 0,
            symbol: "x".into(),
            name: "X".into(),
            kind: Kind::Control,
            output: false,
            default: 1.0,
            min: 20.0,
            max: 20_000.0,
            toggled: false,
            integer: int,
            logarithmic: log,
            sidechain: false,
            latency: false,
            enabled: false,
            free_wheeling: false,
            sample_rate: false,
            midi: false,
            scale: Vec::new(),
        };
        let lin = port(false, false);
        assert!((Lv2Plugin::from_normal(&lin, 0.5) - 10_010.0).abs() < 0.01);
        let log = port(true, false);
        assert!((Lv2Plugin::from_normal(&log, 0.5) - 632.456).abs() < 0.01);
        assert!((Lv2Plugin::to_normal(&log, 632.456) - 0.5).abs() < 1e-5);
        let int = port(false, true);
        assert_eq!(Lv2Plugin::from_normal(&int, 0.123_4), 2486.0);
    }
}
