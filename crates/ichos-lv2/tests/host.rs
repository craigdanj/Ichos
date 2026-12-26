//! Drives the LV2 wrapper the way a host does: URID map, atom MIDI in and out.

#![allow(unsafe_code)]

use ichos_core::{Buffer, EventKind, Plugin, PluginInfo, ProcessContext, ProcessStatus};
use ichos_params::{FloatParam, FloatRange};
use std::cell::RefCell;
use std::ffi::{CStr, CString, c_char, c_void};
use std::sync::Arc;

#[derive(ichos_derive::Params)]
#[params(crate = "ichos_params")]
struct P {
    level: FloatParam,
}

/// Outputs `level` (100 more in an export), adds 1.0 where a note starts,
/// echoes CCs to MIDI out.
struct Probe(Arc<P>);

impl Default for Probe {
    fn default() -> Self {
        Self(Arc::new(P {
            level: FloatParam::new(
                "level",
                "Level",
                0.0,
                FloatRange::Linear {
                    min: 0.0,
                    max: 10.0,
                },
            ),
        }))
    }
}

impl Plugin for Probe {
    const INFO: PluginInfo = PluginInfo {
        name: "Probe",
        vendor: "Ichos",
        id: "dev.ichos.test.lv2probe",
        produces_midi: true,
        ..PluginInfo::instrument()
    };
    type Params = P;
    fn params(&self) -> Arc<P> {
        self.0.clone()
    }
    fn process(
        &mut self,
        buffer: &mut Buffer<'_, '_>,
        ctx: &mut ProcessContext<'_>,
    ) -> ProcessStatus {
        let offline = if ctx.realtime { 0.0 } else { 100.0 };
        let level = self.0.level.value() + offline;
        for c in buffer.channels_mut() {
            c.fill(level);
        }
        for e in ctx.events {
            match e.kind {
                EventKind::NoteOn { .. } => buffer.channel_mut(0)[e.time as usize] += 1.0,
                EventKind::ControlChange { .. } => {
                    ctx.output_events.push(*e);
                }
                _ => {}
            }
        }
        ProcessStatus::Normal
    }
}

ichos_lv2::export_lv2!(Probe);

// Mirrors of the C structs (the crate's own are private).
#[repr(C)]
struct Feature {
    uri: *const c_char,
    data: *mut c_void,
}
#[repr(C)]
struct UridMap {
    handle: *mut c_void,
    map: unsafe extern "C" fn(*mut c_void, *const c_char) -> u32,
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

thread_local! {
    static URIS: RefCell<Vec<String>> = const { RefCell::new(Vec::new()) };
}

unsafe extern "C" fn map(_: *mut c_void, uri: *const c_char) -> u32 {
    let uri = unsafe { CStr::from_ptr(uri) }
        .to_string_lossy()
        .into_owned();
    URIS.with(|u| {
        let mut u = u.borrow_mut();
        let id = u.iter().position(|x| *x == uri).unwrap_or_else(|| {
            u.push(uri);
            u.len() - 1
        });
        id as u32 + 1
    })
}

fn urid(uri: &str) -> u32 {
    let c = CString::new(uri).unwrap();
    unsafe { map(std::ptr::null_mut(), c.as_ptr()) }
}

/// Builds an atom sequence (8-byte aligned) holding MIDI messages.
fn sequence(capacity: usize, events: &[(i64, &[u8])]) -> Vec<u64> {
    let mut bytes = Vec::new();
    bytes.extend_from_slice(&0u32.to_le_bytes()); // size, patched below
    bytes.extend_from_slice(&urid("http://lv2plug.in/ns/ext/atom#Sequence").to_le_bytes());
    bytes.extend_from_slice(&0u32.to_le_bytes()); // unit
    bytes.extend_from_slice(&0u32.to_le_bytes()); // pad
    for (time, data) in events {
        bytes.extend_from_slice(&time.to_le_bytes());
        bytes.extend_from_slice(&(data.len() as u32).to_le_bytes());
        bytes.extend_from_slice(&urid("http://lv2plug.in/ns/ext/midi#MidiEvent").to_le_bytes());
        bytes.extend_from_slice(data);
        while bytes.len() % 8 != 0 {
            bytes.push(0);
        }
    }
    let size = (bytes.len() - 8) as u32;
    bytes[..4].copy_from_slice(&size.to_le_bytes());
    let mut words = vec![0u64; capacity / 8];
    unsafe {
        std::ptr::copy_nonoverlapping(bytes.as_ptr(), words.as_mut_ptr() as *mut u8, bytes.len())
    };
    words
}

#[test]
fn ttl_and_midi_round_trip() {
    // Metadata: two parts, the plugin is an instrument with the ports we expect.
    let raw = unsafe { ichos_lv2_ttl(c"libprobe.so".as_ptr()) };
    let text = unsafe { CStr::from_ptr(raw) }
        .to_string_lossy()
        .into_owned();
    assert!(text.contains("lv2:binary <libprobe.so>"));
    let plugin_ttl = unsafe { CStr::from_ptr(raw.add(text.len() + 1)) }
        .to_string_lossy()
        .into_owned();
    assert!(plugin_ttl.contains("lv2:InstrumentPlugin"));
    assert!(plugin_ttl.contains("lv2:designation lv2:enabled"));
    assert!(plugin_ttl.contains("lv2:reportsLatency"));
    assert!(plugin_ttl.contains("lv2:requiredFeature urid:map"));
    let index = "lv2:index 7 ;\n        lv2:symbol \"free_wheel\"";
    assert!(plugin_ttl.contains(index), "{plugin_ttl}");
    assert!(plugin_ttl.contains("lv2:designation lv2:freeWheeling"));

    unsafe {
        let d = &*(lv2_descriptor(0) as *const Descriptor);
        assert!(lv2_descriptor(1).is_null());
        assert_eq!(
            CStr::from_ptr(d.uri).to_str().unwrap(),
            "urn:ichos:dev.ichos.test.lv2probe"
        );

        // Without urid:map a MIDI plugin must refuse to instantiate.
        let none: [*const Feature; 1] = [std::ptr::null()];
        assert!((d.instantiate)(d, 48_000.0, c"".as_ptr(), none.as_ptr()).is_null());

        let mut urid_map = UridMap {
            handle: std::ptr::null_mut(),
            map,
        };
        let feature = Feature {
            uri: c"http://lv2plug.in/ns/ext/urid#map".as_ptr(),
            data: (&mut urid_map as *mut UridMap).cast(),
        };
        let features: [*const Feature; 2] = [&feature, std::ptr::null()];
        let h = (d.instantiate)(d, 48_000.0, c"".as_ptr(), features.as_ptr());
        assert!(!h.is_null());

        // Ports: out L, out R, MIDI in, MIDI out, level, enabled, latency.
        let (mut left, mut right) = ([9.0f32; 16], [9.0f32; 16]);
        let mut midi_in = sequence(256, &[(4, &[0x90, 60, 100]), (9, &[0xB0, 74, 127])]);
        let mut midi_out = vec![0u64; 32];
        (midi_out.as_mut_ptr() as *mut u32).write(256 - 8); // capacity, as hosts do
        let (mut level, mut enabled, mut latency) = (2.0f32, 1.0f32, -1.0f32);
        let _ = &mut enabled;
        let ports: [*mut c_void; 7] = [
            left.as_mut_ptr().cast(),
            right.as_mut_ptr().cast(),
            midi_in.as_mut_ptr().cast(),
            midi_out.as_mut_ptr().cast(),
            (&mut level as *mut f32).cast(),
            (&mut enabled as *mut f32).cast(),
            (&mut latency as *mut f32).cast(),
        ];
        for (i, p) in ports.iter().enumerate() {
            (d.connect_port)(h, i as u32, *p);
        }
        (d.activate.unwrap())(h);
        (d.run)(h, 16);

        let mut expected = [2.0f32; 16];
        assert_eq!(right, expected);
        expected[4] += 1.0;
        assert_eq!(left, expected);
        assert_eq!(latency, 0.0);

        // MIDI out: one CC event at frame 9.
        let out = std::slice::from_raw_parts(midi_out.as_ptr() as *const u8, 256);
        let size = u32::from_le_bytes(out[0..4].try_into().unwrap());
        assert_eq!(size, 8 + 16 + 8); // body header + one event header + padded 3 bytes
        let frames = i64::from_le_bytes(out[16..24].try_into().unwrap());
        assert_eq!(frames, 9);
        assert_eq!(&out[32..35], &[0xB0, 74, 127]);

        // An export, then live again: the host changes the port value. Before
        // it was connected, the plugin took it to be live.
        let mut free_wheel = 1.0f32;
        let free_wheel: *mut f32 = &mut free_wheel;
        (d.connect_port)(h, 7, free_wheel.cast());
        (d.run)(h, 16);
        assert_eq!(right, [102.0; 16]);
        free_wheel.write(0.0);
        (d.run)(h, 16);
        assert_eq!(right, [2.0; 16]);

        // Disabling (lv2:enabled = 0) bypasses: an instrument goes silent.
        ports[5].cast::<f32>().write(0.0); // the host changes the port value
        midi_in = sequence(256, &[]);
        (d.connect_port)(h, 2, midi_in.as_mut_ptr().cast());
        (d.run)(h, 16);
        assert_eq!(left, [0.0; 16]);

        (d.cleanup)(h);
    }
}
