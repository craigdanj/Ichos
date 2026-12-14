//! LV2 state (parameters, MIDI learn, plugin state), presets in the TTL, and
//! the UI sending edits to the host, driven the way a host does.

#![allow(unsafe_code)]

use ichos_core::wrapper::{ParamTable, save_state};
use ichos_core::{
    Buffer, CcMapping, Editor, EditorError, EditorWindow, GuiHost, ParentWindow, Plugin,
    PluginInfo, PluginState, Preset, ProcessContext, ProcessStatus,
};
use ichos_params::{FloatParam, FloatRange, Param};
use std::cell::RefCell;
use std::ffi::{CStr, CString, c_char, c_void};
use std::sync::{Arc, Mutex};

#[derive(ichos_derive::Params)]
#[params(crate = "ichos_params")]
struct P {
    level: FloatParam,
}

/// The plugin's own state: some bytes.
#[derive(Default)]
struct Bytes(Mutex<Vec<u8>>);
impl PluginState for Bytes {
    fn save(&self) -> Vec<u8> {
        self.0.lock().unwrap().clone()
    }
    fn load(&self, data: &[u8]) -> bool {
        *self.0.lock().unwrap() = data.to_vec();
        true
    }
}

/// The last plugin's state and the host its editor was given.
static STATE: Mutex<Option<Arc<Bytes>>> = Mutex::new(None);
/// The host the editor was given, and the parameters.
type Opened = (Arc<dyn GuiHost>, Arc<P>);
static EDITOR: Mutex<Option<Opened>> = Mutex::new(None);
/// Every new plugin sets the statics above, so the tests take turns.
static SERIAL: Mutex<()> = Mutex::new(());

/// Outputs `level`.
struct Keeper(Arc<P>, Arc<Bytes>);

impl Default for Keeper {
    fn default() -> Self {
        let range = FloatRange::Linear {
            min: 0.0,
            max: 10.0,
        };
        Self(
            Arc::new(P {
                level: FloatParam::new("level", "Level", 0.0, range),
            }),
            Arc::default(),
        )
    }
}

struct FakeEditor(Arc<P>);
struct FakeWindow;
impl EditorWindow for FakeWindow {
    fn size(&self) -> (u32, u32) {
        (320, 200)
    }
}
impl Editor for FakeEditor {
    fn size(&self) -> (u32, u32) {
        (320, 200)
    }
    fn run_window(&mut self, _: &str, _: Arc<dyn GuiHost>) -> Result<(), EditorError> {
        Err(EditorError("no".into()))
    }
    fn attach(
        &mut self,
        _: ParentWindow,
        host: Arc<dyn GuiHost>,
        _: f64,
    ) -> Result<Box<dyn EditorWindow>, EditorError> {
        *EDITOR.lock().unwrap() = Some((host, self.0.clone()));
        Ok(Box::new(FakeWindow))
    }
}

impl Plugin for Keeper {
    const INFO: PluginInfo = PluginInfo {
        name: "Keeper",
        vendor: "Ichos",
        id: "dev.ichos.test.lv2keeper",
        ..PluginInfo::instrument()
    };
    type Params = P;
    fn params(&self) -> Arc<P> {
        self.0.clone()
    }
    fn process(
        &mut self,
        buffer: &mut Buffer<'_, '_>,
        _: &mut ProcessContext<'_>,
    ) -> ProcessStatus {
        let level = self.0.level.value();
        for c in buffer.channels_mut() {
            c.fill(level);
        }
        ProcessStatus::Normal
    }
    fn state(&mut self) -> Option<Arc<dyn PluginState>> {
        *STATE.lock().unwrap() = Some(self.1.clone());
        Some(self.1.clone())
    }
    fn editor(&mut self) -> Option<Box<dyn Editor>> {
        Some(Box::new(FakeEditor(self.0.clone())))
    }
    fn factory_presets() -> Vec<Preset> {
        vec![
            Preset::parse(
                "ichos-preset 1\nname = Loud \"one\"\nstate = AQI=\nichos-state 1\nlevel = 8\n",
            )
            .unwrap(),
            Preset::parse("ichos-preset 1\nname = Quiet\nichos-state 1\nlevel = 0.5\n").unwrap(),
        ]
    }
}

ichos_lv2::export_lv2!(Keeper);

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
type Store = unsafe extern "C" fn(*mut c_void, u32, *const c_void, usize, u32, u32) -> u32;
type Retrieve =
    unsafe extern "C" fn(*mut c_void, u32, *mut usize, *mut u32, *mut u32) -> *const c_void;
#[repr(C)]
struct StateInterface {
    save: unsafe extern "C" fn(*mut c_void, Store, *mut c_void, u32, *const *const Feature) -> u32,
    restore:
        unsafe extern "C" fn(*mut c_void, Retrieve, *mut c_void, u32, *const *const Feature) -> u32,
}
type Write = unsafe extern "C" fn(*mut c_void, u32, u32, u32, *const c_void);
#[repr(C)]
struct UiDescriptor {
    uri: *const c_char,
    instantiate: unsafe extern "C" fn(
        *const UiDescriptor,
        *const c_char,
        *const c_char,
        Write,
        *mut c_void,
        *mut *mut c_void,
        *const *const Feature,
    ) -> *mut c_void,
    cleanup: unsafe extern "C" fn(*mut c_void),
    port_event: Option<unsafe extern "C" fn(*mut c_void, u32, u32, u32, *const c_void)>,
    extension_data: Option<unsafe extern "C" fn(*const c_char) -> *const c_void>,
}
#[repr(C)]
struct Touch {
    handle: *mut c_void,
    touch: unsafe extern "C" fn(*mut c_void, u32, bool),
}
#[repr(C)]
struct Resize {
    handle: *mut c_void,
    resize: unsafe extern "C" fn(*mut c_void, i32, i32) -> i32,
}
#[repr(C)]
struct Idle {
    idle: unsafe extern "C" fn(*mut c_void) -> i32,
}

thread_local! {
    static URIS: RefCell<Vec<String>> = const { RefCell::new(Vec::new()) };
    /// What the host was told: state stored, port writes, touches, resizes.
    static STORED: RefCell<Vec<(u32, Vec<u8>)>> = const { RefCell::new(Vec::new()) };
    static TOLD: RefCell<Vec<String>> = const { RefCell::new(Vec::new()) };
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

unsafe extern "C" fn store(
    _: *mut c_void,
    key: u32,
    value: *const c_void,
    size: usize,
    type_: u32,
    _: u32,
) -> u32 {
    assert_eq!(type_, urid("http://lv2plug.in/ns/ext/atom#Chunk"));
    let bytes = unsafe { std::slice::from_raw_parts(value.cast::<u8>(), size) }.to_vec();
    STORED.with(|s| s.borrow_mut().push((key, bytes)));
    0
}

/// Hands back whatever `STORED` holds for `key`.
unsafe extern "C" fn retrieve(
    _: *mut c_void,
    key: u32,
    size: *mut usize,
    type_: *mut u32,
    _: *mut u32,
) -> *const c_void {
    STORED.with(|s| match s.borrow().iter().find(|(k, _)| *k == key) {
        Some((_, bytes)) => {
            unsafe {
                *size = bytes.len();
                *type_ = urid("http://lv2plug.in/ns/ext/atom#Chunk");
            }
            bytes.as_ptr().cast()
        }
        None => std::ptr::null(),
    })
}

unsafe extern "C" fn write(
    _: *mut c_void,
    port: u32,
    size: u32,
    protocol: u32,
    buffer: *const c_void,
) {
    assert_eq!((size, protocol), (4, 0));
    let v = unsafe { *buffer.cast::<f32>() };
    TOLD.with(|t| t.borrow_mut().push(format!("port {port} = {v}")));
}
unsafe extern "C" fn touch(_: *mut c_void, port: u32, grabbed: bool) {
    TOLD.with(|t| t.borrow_mut().push(format!("touch {port} {grabbed}")));
}
unsafe extern "C" fn resize(_: *mut c_void, w: i32, h: i32) -> i32 {
    TOLD.with(|t| t.borrow_mut().push(format!("resize {w}x{h}")));
    0
}

/// A MIDI sequence holding one CC message at frame 0.
fn cc_sequence(cc: u8, value: u8) -> Vec<u64> {
    let mut b = Vec::new();
    b.extend_from_slice(&(8u32 + 16 + 8).to_le_bytes());
    b.extend_from_slice(&urid("http://lv2plug.in/ns/ext/atom#Sequence").to_le_bytes());
    b.extend_from_slice(&[0; 8]);
    b.extend_from_slice(&0i64.to_le_bytes());
    b.extend_from_slice(&3u32.to_le_bytes());
    b.extend_from_slice(&urid("http://lv2plug.in/ns/ext/midi#MidiEvent").to_le_bytes());
    b.extend_from_slice(&[0xB0, cc, value, 0, 0, 0, 0, 0]);
    let mut words = vec![0u64; 32];
    unsafe { std::ptr::copy_nonoverlapping(b.as_ptr(), words.as_mut_ptr().cast::<u8>(), b.len()) };
    words
}

#[test]
fn ttl_lists_the_ui_state_and_presets() {
    let _turn = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    let raw = unsafe { ichos_lv2_ttl(c"libkeeper.so".as_ptr()) };
    let manifest = unsafe { CStr::from_ptr(raw) }
        .to_string_lossy()
        .into_owned();
    let plugin = unsafe { CStr::from_ptr(raw.add(manifest.len() + 1)) }
        .to_string_lossy()
        .into_owned();
    let uri = "urn:ichos:dev.ichos.test.lv2keeper";
    assert!(
        manifest.contains(&format!("<{uri}#preset-0>\n    a pset:Preset")),
        "{manifest}"
    );
    assert!(manifest.contains(&format!("<{uri}#preset-1>")));
    assert!(plugin.contains("lv2:extensionData state:interface"));
    assert!(plugin.contains(&format!("ui:ui <{uri}#ui>")));
    assert!(plugin.contains("ui:binary <libkeeper.so>"));
    assert!(plugin.contains("<http://lv2plug.in/ns/ext/instance-access>"));
    assert!(plugin.contains(r#"rdfs:label "Loud \"one\"""#), "{plugin}");
    assert!(
        plugin.contains(r#"[ lv2:symbol "level" ; pset:value 8.0 ]"#),
        "{plugin}"
    );
    assert!(plugin.contains(r#"[ lv2:symbol "level" ; pset:value 0.5 ]"#));
    // the bypass port of a preset is "enabled"
    assert!(plugin.contains(r#"pset:value 1.0 ]"#));
    assert!(
        plugin.contains(r#"<urn:ichos:preset-state> "AQI="^^xsd:base64Binary"#),
        "{plugin}"
    );
}

#[test]
fn state_saves_midi_learn_and_restores_it_and_preset_state() {
    let _turn = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    unsafe {
        let d = &*(lv2_descriptor(0) as *const Descriptor);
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
        let custom = STATE.lock().unwrap().clone().unwrap();
        let state =
            &*((d.extension_data.unwrap())(c"http://lv2plug.in/ns/ext/state#interface".as_ptr())
                as *const StateInterface);

        // a session saved with CC 74 linked to Level
        let saved = Keeper::default();
        let (table, _params) = ParamTable::for_plugin(saved.params());
        table
            .midi_map()
            .map(CcMapping::new(0, 74, saved.0.level.hash()));
        STORED.with(|s| {
            s.borrow_mut()
                .push((urid("urn:ichos:state"), save_state(&table, None)))
        });
        assert_eq!(
            (state.restore)(h, retrieve, std::ptr::null_mut(), 0, features.as_ptr()),
            0
        );

        // ports: out L, out R, MIDI in, level, enabled, latency; CC 74 at full moves Level
        let (mut left, mut right) = ([0.0f32; 16], [0.0f32; 16]);
        let mut midi = cc_sequence(74, 127);
        let (mut level, mut enabled, mut latency) = (0.0f32, 1.0f32, 0.0f32);
        let ports: [*mut c_void; 6] = [
            left.as_mut_ptr().cast(),
            right.as_mut_ptr().cast(),
            midi.as_mut_ptr().cast(),
            (&mut level as *mut f32).cast(),
            (&mut enabled as *mut f32).cast(),
            (&mut latency as *mut f32).cast(),
        ];
        for (i, p) in ports.iter().enumerate() {
            (d.connect_port)(h, i as u32, *p);
        }
        (d.activate.unwrap())(h);
        (d.run)(h, 16);
        assert_eq!(left[15], 10.0, "the restored link moved Level");

        // saving again keeps the link
        STORED.with(|s| s.borrow_mut().clear());
        assert_eq!(
            (state.save)(h, store, std::ptr::null_mut(), 0, features.as_ptr()),
            0
        );
        let bytes = STORED.with(|s| s.borrow()[0].1.clone());
        assert!(
            bytes.windows(10).any(|w| w == b"ichos-midi"),
            "MIDI links saved"
        );

        // a preset's own state goes to the plugin and leaves the links alone
        STORED.with(|s| *s.borrow_mut() = vec![(urid("urn:ichos:preset-state"), vec![1, 2])]);
        assert_eq!(
            (state.restore)(h, retrieve, std::ptr::null_mut(), 0, features.as_ptr()),
            0
        );
        assert_eq!(*custom.0.lock().unwrap(), [1, 2]);
        STORED.with(|s| s.borrow_mut().clear());
        assert_eq!(
            (state.save)(h, store, std::ptr::null_mut(), 0, features.as_ptr()),
            0
        );
        let bytes = STORED.with(|s| s.borrow()[0].1.clone());
        assert!(bytes.windows(10).any(|w| w == b"ichos-midi"), "links kept");

        (d.cleanup)(h);
    }
}

#[test]
fn the_ui_sends_edits_to_the_host_as_port_values() {
    let _turn = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    unsafe {
        let d = &*(lv2_descriptor(0) as *const Descriptor);
        let mut urid_map = UridMap {
            handle: std::ptr::null_mut(),
            map,
        };
        let map_feature = Feature {
            uri: c"http://lv2plug.in/ns/ext/urid#map".as_ptr(),
            data: (&mut urid_map as *mut UridMap).cast(),
        };
        let features: [*const Feature; 2] = [&map_feature, std::ptr::null()];
        let h = (d.instantiate)(d, 48_000.0, c"".as_ptr(), features.as_ptr());
        assert!(!h.is_null());

        let ui_d = &*(lv2ui_descriptor(0) as *const UiDescriptor);
        assert!(lv2ui_descriptor(1).is_null());
        assert_eq!(
            CStr::from_ptr(ui_d.uri).to_str().unwrap(),
            "urn:ichos:dev.ichos.test.lv2keeper#ui"
        );
        let mut parent = 0u64;
        let mut t = Touch {
            handle: std::ptr::null_mut(),
            touch,
        };
        let mut r = Resize {
            handle: std::ptr::null_mut(),
            resize,
        };
        let ui_features = [
            Feature {
                uri: c"http://lv2plug.in/ns/ext/instance-access".as_ptr(),
                data: h,
            },
            Feature {
                uri: c"http://lv2plug.in/ns/extensions/ui#parent".as_ptr(),
                data: (&mut parent as *mut u64).cast(),
            },
            Feature {
                uri: c"http://lv2plug.in/ns/extensions/ui#touch".as_ptr(),
                data: (&mut t as *mut Touch).cast(),
            },
            Feature {
                uri: c"http://lv2plug.in/ns/extensions/ui#resize".as_ptr(),
                data: (&mut r as *mut Resize).cast(),
            },
        ];
        let list: Vec<*const Feature> = ui_features
            .iter()
            .map(|f| f as *const Feature)
            .chain([std::ptr::null()])
            .collect();
        let plugin_uri = c"urn:ichos:dev.ichos.test.lv2keeper";

        // another plugin's URI, or no instance-access: no UI
        let mut widget = std::ptr::null_mut();
        assert!(
            (ui_d.instantiate)(
                ui_d,
                c"urn:other".as_ptr(),
                c"".as_ptr(),
                write,
                std::ptr::null_mut(),
                &mut widget,
                list.as_ptr()
            )
            .is_null()
        );
        let no_access: Vec<*const Feature> = list[1..].to_vec();
        assert!(
            (ui_d.instantiate)(
                ui_d,
                plugin_uri.as_ptr(),
                c"".as_ptr(),
                write,
                std::ptr::null_mut(),
                &mut widget,
                no_access.as_ptr()
            )
            .is_null()
        );

        let ui = (ui_d.instantiate)(
            ui_d,
            plugin_uri.as_ptr(),
            c"".as_ptr(),
            write,
            std::ptr::null_mut(),
            &mut widget,
            list.as_ptr(),
        );
        assert!(!ui.is_null());
        assert!(!widget.is_null());
        let (host, params) = EDITOR.lock().unwrap().clone().unwrap();
        assert!(host.midi_map().is_some(), "MIDI learn offered");

        // a drag on Level: port 3 (after out L, out R, MIDI in)
        host.begin_edit(&params.level);
        host.set_param(&params.level, 0.25);
        host.end_edit(&params.level);
        let idle = &*((ui_d.extension_data.unwrap())(
            c"http://lv2plug.in/ns/extensions/ui#idleInterface".as_ptr(),
        ) as *const Idle);
        assert_eq!((idle.idle)(ui), 0);
        assert_eq!(params.level.plain(), 2.5);
        let told = TOLD.with(|t| t.borrow().clone());
        assert_eq!(
            told,
            [
                "resize 320x200",
                "touch 3 true",
                "port 3 = 2.5",
                "touch 3 false"
            ]
        );
        (ui_d.cleanup)(ui);
        (d.cleanup)(h);
    }
}
