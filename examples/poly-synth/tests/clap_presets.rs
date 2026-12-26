//! Drives the CLAP preset-discovery factory and preset-load extension the way
//! a host (or clap-wrapper, for AU) does.

// calling the plugin's C ABI
#![allow(unsafe_code)]

use ichos::clap::sys::ext::params::*;
use ichos::clap::sys::ext::preset_load::{CLAP_EXT_PRESET_LOAD, clap_plugin_preset_load};
use ichos::clap::sys::ext::state::{CLAP_EXT_STATE, clap_plugin_state};
use ichos::clap::sys::factory::plugin_factory::{CLAP_PLUGIN_FACTORY_ID, clap_plugin_factory};
use ichos::clap::sys::factory::preset_discovery::*;
use ichos::clap::sys::host::clap_host;
use ichos::clap::sys::stream::clap_ostream;
use ichos::clap::sys::universal_plugin_id::clap_universal_plugin_id;
use ichos::clap::sys::version::CLAP_VERSION;
use ichos::params::parse_state;
use poly_synth::{clap_entry, factory_presets};
use std::ffi::{CStr, CString, c_char, c_void};
use std::sync::Mutex;

fn text(p: *const c_char) -> Option<String> {
    (!p.is_null()).then(|| unsafe { CStr::from_ptr(p) }.to_string_lossy().into_owned())
}

// ---- a minimal indexer ----

#[derive(Default)]
struct Indexed {
    extensions: Vec<String>,
    /// (flags, kind, location)
    locations: Vec<(u32, u32, Option<String>)>,
}

unsafe extern "C" fn declare_filetype(
    indexer: *const clap_preset_discovery_indexer,
    filetype: *const clap_preset_discovery_filetype,
) -> bool {
    let data = unsafe { &*((*indexer).indexer_data as *const Mutex<Indexed>) };
    data.lock()
        .unwrap()
        .extensions
        .push(text(unsafe { (*filetype).file_extension }).unwrap());
    true
}

unsafe extern "C" fn declare_location(
    indexer: *const clap_preset_discovery_indexer,
    location: *const clap_preset_discovery_location,
) -> bool {
    let data = unsafe { &*((*indexer).indexer_data as *const Mutex<Indexed>) };
    let l = unsafe { &*location };
    data.lock()
        .unwrap()
        .locations
        .push((l.flags, l.kind, text(l.location)));
    true
}

unsafe extern "C" fn indexer_extension(
    _: *const clap_preset_discovery_indexer,
    _: *const c_char,
) -> *const c_void {
    std::ptr::null()
}

// ---- a minimal metadata receiver ----

#[derive(Debug, Default, Clone, PartialEq)]
struct Found {
    name: String,
    load_key: Option<String>,
    plugin_ids: Vec<(String, String)>,
    flags: u32,
    features: Vec<String>,
}

fn found(r: *const clap_preset_discovery_metadata_receiver) -> &'static Mutex<Vec<Found>> {
    unsafe { &*((*r).receiver_data as *const Mutex<Vec<Found>>) }
}

unsafe extern "C" fn on_error(
    _: *const clap_preset_discovery_metadata_receiver,
    _: i32,
    msg: *const c_char,
) {
    panic!("metadata error: {:?}", text(msg));
}

unsafe extern "C" fn begin_preset(
    r: *const clap_preset_discovery_metadata_receiver,
    name: *const c_char,
    load_key: *const c_char,
) -> bool {
    found(r).lock().unwrap().push(Found {
        name: text(name).unwrap(),
        load_key: text(load_key),
        ..Found::default()
    });
    true
}

unsafe extern "C" fn add_plugin_id(
    r: *const clap_preset_discovery_metadata_receiver,
    id: *const clap_universal_plugin_id,
) {
    let id = unsafe { &*id };
    let pair = (text(id.abi).unwrap(), text(id.id).unwrap());
    found(r)
        .lock()
        .unwrap()
        .last_mut()
        .unwrap()
        .plugin_ids
        .push(pair);
}

unsafe extern "C" fn set_flags(r: *const clap_preset_discovery_metadata_receiver, flags: u32) {
    found(r).lock().unwrap().last_mut().unwrap().flags = flags;
}

unsafe extern "C" fn add_feature(
    r: *const clap_preset_discovery_metadata_receiver,
    f: *const c_char,
) {
    found(r)
        .lock()
        .unwrap()
        .last_mut()
        .unwrap()
        .features
        .push(text(f).unwrap());
}

unsafe extern "C" fn ignore_text(
    _: *const clap_preset_discovery_metadata_receiver,
    _: *const c_char,
) {
}

fn receiver(data: &Mutex<Vec<Found>>) -> clap_preset_discovery_metadata_receiver {
    clap_preset_discovery_metadata_receiver {
        receiver_data: data as *const _ as *mut c_void,
        on_error: Some(on_error),
        begin_preset: Some(begin_preset),
        add_plugin_id: Some(add_plugin_id),
        set_soundpack_id: Some(ignore_text),
        set_flags: Some(set_flags),
        add_creator: Some(ignore_text),
        set_description: Some(ignore_text),
        set_timestamps: None,
        add_feature: Some(add_feature),
        add_extra_info: None,
    }
}

// ---- a minimal host ----

unsafe extern "C" fn host_extension(_: *const clap_host, _: *const c_char) -> *const c_void {
    std::ptr::null()
}
unsafe extern "C" fn host_request(_: *const clap_host) {}

unsafe extern "C" fn write_stream(
    stream: *const clap_ostream,
    buffer: *const c_void,
    size: u64,
) -> i64 {
    let out = unsafe { &*((*stream).ctx as *const Mutex<Vec<u8>>) };
    let bytes = unsafe { std::slice::from_raw_parts(buffer.cast::<u8>(), size as usize) };
    out.lock().unwrap().extend_from_slice(bytes);
    size as i64
}

#[test]
fn presets_are_discoverable_and_loadable_by_the_host() {
    // A private home, so the user preset folder is ours. (The only test in
    // this binary that reads the environment.)
    let home = std::env::temp_dir().join(format!("ichos-clap-presets-{}", std::process::id()));
    unsafe {
        std::env::set_var("HOME", &home);
        std::env::set_var("APPDATA", &home);
        std::env::set_var("XDG_DATA_HOME", &home);
    }
    let user_dir =
        ichos::preset::user_preset_dir(&<poly_synth::PolySynth as ichos::Plugin>::INFO).unwrap();
    std::fs::create_dir_all(&user_dir).unwrap();
    let user_file = user_dir.join("Mine.ichospreset");
    std::fs::write(
        &user_file,
        "ichos-preset 1\nname = Mine\nichos-state 1\ncutoff = 500\n",
    )
    .unwrap();

    let entry = &clap_entry;
    assert!(unsafe { entry.init.unwrap()(c"".as_ptr()) });
    let get_factory = entry.get_factory.unwrap();

    // ---- discovery ----
    let factory = unsafe { get_factory(CLAP_PRESET_DISCOVERY_FACTORY_ID.as_ptr()) }
        .cast::<clap_preset_discovery_factory>();
    assert!(!factory.is_null());
    let f = unsafe { &*factory };
    assert_eq!(unsafe { f.count.unwrap()(factory) }, 1);
    let desc = unsafe { &*f.get_descriptor.unwrap()(factory, 0) };
    assert_eq!(text(desc.id).unwrap(), "dev.ichos.poly-synth.presets");

    let indexed = Mutex::new(Indexed::default());
    let indexer = clap_preset_discovery_indexer {
        clap_version: CLAP_VERSION,
        name: c"test".as_ptr(),
        vendor: c"".as_ptr(),
        url: c"".as_ptr(),
        version: c"".as_ptr(),
        indexer_data: &indexed as *const _ as *mut c_void,
        declare_filetype: Some(declare_filetype),
        declare_location: Some(declare_location),
        declare_soundpack: None,
        get_extension: Some(indexer_extension),
    };
    let provider = unsafe { f.create.unwrap()(factory, &indexer, desc.id) };
    assert!(!provider.is_null());
    let p = unsafe { &*provider };
    assert!(unsafe { p.init.unwrap()(provider) });
    {
        let indexed = indexed.lock().unwrap();
        assert_eq!(indexed.extensions, ["ichospreset"]);
        assert_eq!(
            indexed.locations,
            [
                (
                    CLAP_PRESET_DISCOVERY_IS_FACTORY_CONTENT,
                    CLAP_PRESET_DISCOVERY_LOCATION_PLUGIN,
                    None
                ),
                (
                    CLAP_PRESET_DISCOVERY_IS_USER_CONTENT,
                    CLAP_PRESET_DISCOVERY_LOCATION_FILE,
                    Some(user_dir.to_string_lossy().into_owned())
                ),
            ]
        );
    }

    let presets = Mutex::new(Vec::new());
    let r = receiver(&presets);
    assert!(unsafe {
        p.get_metadata.unwrap()(
            provider,
            CLAP_PRESET_DISCOVERY_LOCATION_PLUGIN,
            std::ptr::null(),
            &r,
        )
    });
    let factory_found = presets.lock().unwrap().clone();
    let names: Vec<_> = factory_presets().into_iter().map(|p| p.name).collect();
    assert_eq!(
        factory_found
            .iter()
            .map(|f| f.name.clone())
            .collect::<Vec<_>>(),
        names
    );
    for f in &factory_found {
        assert_eq!(f.load_key.as_ref(), Some(&f.name));
        assert_eq!(
            f.plugin_ids,
            [("clap".to_string(), "dev.ichos.poly-synth".to_string())]
        );
        assert_eq!(f.flags, CLAP_PRESET_DISCOVERY_IS_FACTORY_CONTENT);
    }
    assert_eq!(factory_found[0].features, ["Leads", "bright", "mono"]);

    presets.lock().unwrap().clear();
    let path = CString::new(user_file.to_string_lossy().as_bytes()).unwrap();
    assert!(unsafe {
        p.get_metadata.unwrap()(
            provider,
            CLAP_PRESET_DISCOVERY_LOCATION_FILE,
            path.as_ptr(),
            &r,
        )
    });
    let user_found = presets.lock().unwrap().clone();
    assert_eq!(user_found.len(), 1);
    assert_eq!(
        (user_found[0].name.as_str(), user_found[0].load_key.as_ref()),
        ("Mine", None)
    );
    assert_eq!(user_found[0].flags, CLAP_PRESET_DISCOVERY_IS_USER_CONTENT);
    unsafe { p.destroy.unwrap()(provider) };

    // ---- loading ----
    let plugins =
        unsafe { get_factory(CLAP_PLUGIN_FACTORY_ID.as_ptr()) }.cast::<clap_plugin_factory>();
    let host = clap_host {
        clap_version: CLAP_VERSION,
        host_data: std::ptr::null_mut(),
        name: c"test".as_ptr(),
        vendor: c"".as_ptr(),
        url: c"".as_ptr(),
        version: c"".as_ptr(),
        get_extension: Some(host_extension),
        request_restart: Some(host_request),
        request_process: Some(host_request),
        request_callback: Some(host_request),
    };
    let plugin = unsafe {
        (*plugins).create_plugin.unwrap()(plugins, &host, c"dev.ichos.poly-synth".as_ptr())
    };
    assert!(!plugin.is_null());
    let pl = unsafe { &*plugin };
    assert!(unsafe { pl.init.unwrap()(plugin) });
    let load = unsafe { pl.get_extension.unwrap()(plugin, CLAP_EXT_PRESET_LOAD.as_ptr()) }
        .cast::<clap_plugin_preset_load>();
    let state = unsafe { pl.get_extension.unwrap()(plugin, CLAP_EXT_STATE.as_ptr()) }
        .cast::<clap_plugin_state>();
    assert!(!load.is_null() && !state.is_null());
    let from_location = unsafe { (*load).from_location.unwrap() };
    let saved = || {
        let out = Mutex::new(Vec::new());
        let stream = clap_ostream {
            ctx: &out as *const _ as *mut c_void,
            write: Some(write_stream),
        };
        assert!(unsafe { (*state).save.unwrap()(plugin, &stream) });
        params_text(out.into_inner().unwrap())
    };
    let value = |text: &str, id: &str| {
        parse_state(text)
            .unwrap()
            .into_iter()
            .find(|(k, _)| *k == id)
            .map(|(_, v)| v)
    };

    for preset in factory_presets() {
        let key = CString::new(preset.name.clone()).unwrap();
        assert!(unsafe {
            from_location(
                plugin,
                CLAP_PRESET_DISCOVERY_LOCATION_PLUGIN,
                std::ptr::null(),
                key.as_ptr(),
            )
        });
        let now = saved();
        for (id, v) in parse_state(&preset.params).unwrap() {
            let got = value(&now, id).unwrap();
            assert!(
                (got - v).abs() <= v.abs() * 1e-4 + 1e-4,
                "{}: {id} = {got}, want {v}",
                preset.name
            );
        }
    }
    assert!(unsafe {
        from_location(
            plugin,
            CLAP_PRESET_DISCOVERY_LOCATION_FILE,
            path.as_ptr(),
            std::ptr::null(),
        )
    });
    assert!((value(&saved(), "cutoff").unwrap() - 500.0).abs() < 0.1);
    assert!(!unsafe {
        from_location(
            plugin,
            CLAP_PRESET_DISCOVERY_LOCATION_PLUGIN,
            std::ptr::null(),
            c"No Such Preset".as_ptr(),
        )
    });
    assert!(!unsafe {
        from_location(
            plugin,
            CLAP_PRESET_DISCOVERY_LOCATION_FILE,
            c"/nope.ichospreset".as_ptr(),
            std::ptr::null(),
        )
    });

    // modulatable parameters advertise per-note modulation; others don't
    let params = unsafe { pl.get_extension.unwrap()(plugin, CLAP_EXT_PARAMS.as_ptr()) }
        .cast::<clap_plugin_params>();
    let count = unsafe { (*params).count.unwrap()(plugin) };
    let mut flags = std::collections::HashMap::new();
    for i in 0..count {
        let mut info: clap_param_info = unsafe { std::mem::zeroed() };
        assert!(unsafe { (*params).get_info.unwrap()(plugin, i, &mut info) });
        let name = unsafe { CStr::from_ptr(info.name.as_ptr()) }
            .to_string_lossy()
            .into_owned();
        flags.insert(name, info.flags);
    }
    let per_note = CLAP_PARAM_IS_MODULATABLE | CLAP_PARAM_IS_MODULATABLE_PER_NOTE_ID;
    assert_eq!(flags["Cutoff"] & per_note, per_note);
    assert_eq!(flags["Attack"] & CLAP_PARAM_IS_MODULATABLE, 0);

    unsafe { pl.destroy.unwrap()(plugin) };
    std::fs::remove_dir_all(home).unwrap();
}

/// The parameter text in saved state: all of it, or its part of the
/// `ICHS` container a plugin with its own state (the modulation matrix)
/// saves (version 2: length, text; version 3: flags, then length, text).
fn params_text(bytes: Vec<u8>) -> String {
    if !bytes.starts_with(b"ICHS") {
        return String::from_utf8(bytes).unwrap();
    }
    let word = |at: usize| u32::from_le_bytes(bytes[at..at + 4].try_into().unwrap()) as usize;
    let start = if word(4) >= 3 { 12 } else { 8 };
    let len = word(start);
    String::from_utf8(bytes[start + 4..start + 4 + len].to_vec()).unwrap()
}
