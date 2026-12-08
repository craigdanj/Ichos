use crate::sys::*;
use crate::ttl::{Layout, plugin_uri};
use ichos_core::wrapper::{ParamTable, Shell, WrapperParams};
use ichos_core::{Event, EventKind, Plugin, Transport};
use std::ffi::{CStr, CString, c_char, c_void};
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::{Arc, OnceLock};

struct Urids {
    sequence: u32,
    midi: u32,
    frame_time: u32,
}

struct Instance<P: Plugin> {
    shell: Shell<P>,
    table: Arc<ParamTable>,
    _params: Arc<WrapperParams<P::Params>>,
    layout: Layout,
    ports: Vec<*mut c_void>,
    /// Last value seen on each control port, to detect changes.
    last: Vec<f32>,
    urids: Option<Urids>,
    position: i64,
    midi_capacity: u32,
}

/// The descriptor for `P`. One plugin per library.
pub fn descriptor<P: Plugin>(index: u32) -> *const c_void {
    static DESCRIPTOR: OnceLock<usize> = OnceLock::new();
    if index != 0 {
        return std::ptr::null();
    }
    let ptr = *DESCRIPTOR.get_or_init(|| {
        let uri = CString::new(plugin_uri::<P>()).unwrap_or_default();
        let descriptor = Box::new(LV2_Descriptor {
            uri: uri.into_raw(),
            instantiate: instantiate::<P>,
            connect_port: connect_port::<P>,
            activate: Some(activate::<P>),
            run: run::<P>,
            deactivate: None,
            cleanup: cleanup::<P>,
            extension_data: None,
        });
        Box::into_raw(descriptor) as usize
    });
    ptr as *const c_void
}

unsafe fn feature<T>(features: *const *const LV2_Feature, uri: &str) -> Option<*const T> {
    if features.is_null() {
        return None;
    }
    let mut i = 0;
    loop {
        let f = unsafe { *features.add(i) };
        if f.is_null() {
            return None;
        }
        let f = unsafe { &*f };
        if !f.uri.is_null() && unsafe { CStr::from_ptr(f.uri) }.to_bytes() == uri.as_bytes() {
            return Some(f.data as *const T);
        }
        i += 1;
    }
}

unsafe fn map(map: &LV2_URID_Map, uri: &str) -> u32 {
    let uri = CString::new(uri).unwrap_or_default();
    unsafe { (map.map)(map.handle, uri.as_ptr()) }
}

unsafe extern "C" fn instantiate<P: Plugin>(
    _: *const LV2_Descriptor,
    sample_rate: f64,
    _bundle: *const c_char,
    features: *const *const LV2_Feature,
) -> LV2_Handle {
    let result = catch_unwind(AssertUnwindSafe(|| {
        let urids = unsafe { feature::<LV2_URID_Map>(features, URID_MAP) }
            .filter(|m| !m.is_null())
            .map(|m| {
                let m = unsafe { &*m };
                unsafe {
                    Urids {
                        sequence: map(m, ATOM_SEQUENCE),
                        midi: map(m, MIDI_EVENT),
                        frame_time: map(m, ATOM_FRAME_TIME),
                    }
                }
            });
        if (P::INFO.wants_midi || P::INFO.produces_midi) && urids.is_none() {
            return std::ptr::null_mut(); // urid:map is a required feature
        }
        let plugin = P::default();
        let (table, params) = ParamTable::for_plugin(plugin.params());
        let table = Arc::new(table);
        let layout = Layout::new::<P>(table.len());
        let mut shell = Shell::new(plugin, table.clone());
        // LV2 has no maximum block size without the options extension; 8192
        // covers every host we know, and bigger blocks are split.
        if !shell.prepare(sample_rate, 8192, true) {
            return std::ptr::null_mut();
        }
        // NaN never equals a port value, so every control is applied on the first run
        // (a host restoring a session may start with non-default values).
        let last = vec![f32::NAN; table.len()];
        let ports = vec![std::ptr::null_mut(); layout.port_count() as usize];
        let instance = Box::new(Instance {
            shell,
            table,
            _params: params,
            layout,
            ports,
            last,
            urids,
            position: 0,
            midi_capacity: 0,
        });
        Box::into_raw(instance) as LV2_Handle
    }));
    result.unwrap_or(std::ptr::null_mut())
}

unsafe extern "C" fn connect_port<P: Plugin>(handle: LV2_Handle, port: u32, data: *mut c_void) {
    if handle.is_null() {
        return;
    }
    let this = unsafe { &mut *(handle as *mut Instance<P>) };
    if let Some(slot) = this.ports.get_mut(port as usize) {
        *slot = data;
    }
}

unsafe extern "C" fn activate<P: Plugin>(handle: LV2_Handle) {
    if handle.is_null() {
        return;
    }
    let this = unsafe { &mut *(handle as *mut Instance<P>) };
    this.shell.reset();
    this.position = 0;
}

unsafe extern "C" fn cleanup<P: Plugin>(handle: LV2_Handle) {
    if !handle.is_null() {
        let instance = unsafe { Box::from_raw(handle as *mut Instance<P>) };
        let _ = catch_unwind(AssertUnwindSafe(move || drop(instance)));
    }
}

unsafe extern "C" fn run<P: Plugin>(handle: LV2_Handle, sample_count: u32) {
    if handle.is_null() {
        return;
    }
    let this = unsafe { &mut *(handle as *mut Instance<P>) };
    let _ = catch_unwind(AssertUnwindSafe(|| {
        let mut done = 0usize;
        let total = sample_count as usize;
        // Read MIDI and control changes once; deliver them in the first chunk
        // (control ports are block-rate in LV2 anyway).
        let mut first = true;
        while done < total || (total == 0 && first) {
            let frames = this.shell.begin(total - done);
            unsafe { this.run_chunk(done, frames, first) };
            first = false;
            if frames == 0 {
                break;
            }
            done += frames;
        }
        this.write_latency();
    }));
}

impl<P: Plugin> Instance<P> {
    fn port<T>(&self, index: u32) -> *mut T {
        self.ports
            .get(index as usize)
            .copied()
            .unwrap_or(std::ptr::null_mut())
            .cast()
    }

    unsafe fn run_chunk(&mut self, offset: usize, frames: usize, first: bool) {
        if first {
            self.read_controls();
            unsafe { self.read_midi(offset + frames) };
            self.prepare_midi_out();
        }
        let layout = self.layout.clone();
        for (c, port) in layout.audio_in.clone().enumerate() {
            let ptr = self.port::<f32>(port);
            if !ptr.is_null() {
                let src = unsafe { std::slice::from_raw_parts(ptr.add(offset), frames) };
                if let Some(dst) = self.shell.input_mut(c) {
                    dst.copy_from_slice(src);
                }
            }
        }
        for (c, port) in layout.sidechain.clone().enumerate() {
            let ptr = self.port::<f32>(port);
            if !ptr.is_null() {
                let src = unsafe { std::slice::from_raw_parts(ptr.add(offset), frames) };
                if let Some(dst) = self.shell.sidechain_mut(c) {
                    dst.copy_from_slice(src);
                }
            }
        }
        let transport = Transport {
            position_samples: Some(self.position),
            ..Transport::default()
        };
        self.shell.run(transport);
        for (c, port) in layout.audio_out.clone().enumerate() {
            let ptr = self.port::<f32>(port);
            if !ptr.is_null() {
                let dst = unsafe { std::slice::from_raw_parts_mut(ptr.add(offset), frames) };
                let src = self.shell.output(c);
                let n = src.len().min(frames);
                dst[..n].copy_from_slice(&src[..n]);
                dst[n..].fill(0.0);
            }
        }
        unsafe { self.write_midi(offset) };
        self.position += frames as i64;
    }

    /// Control ports carry plain values; pass changes to the shell.
    fn read_controls(&mut self) {
        for i in 0..self.table.len() {
            let ptr = self.port::<f32>(self.layout.params.start + i as u32);
            if ptr.is_null() {
                continue;
            }
            let value = unsafe { *ptr };
            if !value.is_finite() || value == self.last[i] {
                continue;
            }
            self.last[i] = value;
            let Some(param) = self.table.get(i) else {
                continue;
            };
            let normalized = if self.table.is_bypass(param.hash()) {
                // lv2:enabled: 1 means running, so bypass is the opposite.
                if value >= 0.5 { 0.0 } else { 1.0 }
            } else {
                param.normalized_of(value)
            };
            self.shell.push_param(0, param.hash(), normalized);
        }
    }

    unsafe fn read_midi(&mut self, frames: usize) {
        let (Some(port), Some(urids)) = (self.layout.midi_in, self.urids.as_ref()) else {
            return;
        };
        let seq = self.port::<LV2_Atom_Sequence>(port);
        if seq.is_null() {
            return;
        }
        let seq_ref = unsafe { &*seq };
        if seq_ref.atom.type_ != urids.sequence {
            return;
        }
        let body = unsafe { (seq as *const u8).add(std::mem::size_of::<LV2_Atom>()) };
        let end = unsafe { body.add(seq_ref.atom.size as usize) };
        let mut ev = unsafe { body.add(std::mem::size_of::<LV2_Atom_Sequence_Body>()) };
        let header = std::mem::size_of::<LV2_Atom_Event>();
        while unsafe { ev.add(header) } <= end {
            let event = unsafe { std::ptr::read_unaligned(ev as *const LV2_Atom_Event) };
            let data = unsafe { ev.add(header) };
            if unsafe { data.add(event.body.size as usize) } > end {
                break;
            }
            let frame_units = seq_ref.body.unit == 0 || seq_ref.body.unit == urids.frame_time;
            if event.body.type_ == urids.midi && frame_units {
                let bytes = unsafe { std::slice::from_raw_parts(data, event.body.size as usize) };
                if let Some(kind) = EventKind::from_midi(bytes) {
                    let time = (event.frames.max(0) as usize).min(frames.saturating_sub(1)) as u32;
                    self.shell.push_event(Event::new(time, kind));
                }
            }
            ev = unsafe { ev.add(header + pad(event.body.size) as usize) };
        }
    }

    /// The host sets the output sequence's size to its capacity; we start it empty.
    fn prepare_midi_out(&mut self) {
        let (Some(port), Some(urids)) = (self.layout.midi_out, self.urids.as_ref()) else {
            return;
        };
        let seq = self.port::<LV2_Atom_Sequence>(port);
        if seq.is_null() {
            return;
        }
        let capacity = unsafe { (*seq).atom.size };
        self.midi_capacity = capacity;
        unsafe {
            (*seq).atom = LV2_Atom {
                size: std::mem::size_of::<LV2_Atom_Sequence_Body>() as u32,
                type_: urids.sequence,
            };
            (*seq).body = LV2_Atom_Sequence_Body { unit: 0, pad: 0 };
        }
    }

    unsafe fn write_midi(&mut self, offset: usize) {
        let (Some(port), Some(urids)) = (self.layout.midi_out, self.urids.as_ref()) else {
            return;
        };
        let seq = self.port::<LV2_Atom_Sequence>(port);
        if seq.is_null() {
            return;
        }
        let header = std::mem::size_of::<LV2_Atom_Event>() as u32;
        for e in self.shell.output_events() {
            let (bytes, len) = e.kind.to_midi();
            if len == 0 {
                continue; // no MIDI 1.0 form (note expressions)
            }
            let size = unsafe { (*seq).atom.size };
            let needed = header + pad(len as u32);
            if size + needed > self.midi_capacity {
                break;
            }
            unsafe {
                let at = (seq as *mut u8).add(std::mem::size_of::<LV2_Atom>() + size as usize);
                let event = LV2_Atom_Event {
                    frames: (offset + e.time as usize) as i64,
                    body: LV2_Atom {
                        size: len as u32,
                        type_: urids.midi,
                    },
                };
                std::ptr::write_unaligned(at as *mut LV2_Atom_Event, event);
                std::ptr::copy_nonoverlapping(bytes.as_ptr(), at.add(header as usize), len);
                (*seq).atom.size = size + needed;
            }
        }
    }

    fn write_latency(&self) {
        let ptr = self.port::<f32>(self.layout.latency);
        if !ptr.is_null() {
            unsafe { *ptr = self.shell.latency() as f32 };
        }
    }
}
