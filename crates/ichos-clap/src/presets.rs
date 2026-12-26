//! Presets in the host's own browser: the preset-discovery factory (which
//! lists them) and the `preset-load` extension (which loads one).
//!
//! Factory presets live "in the plugin" (`CLAP_PRESET_DISCOVERY_LOCATION_PLUGIN`)
//! with the preset name as the load key; user presets are `.ichospreset` files
//! in [`user_preset_dir`], which the host crawls itself. clap-wrapper publishes
//! the same list as AU factory presets.

use crate::instance::{Instance, with};
use clap_sys::ext::preset_load::{
    CLAP_EXT_PRESET_LOAD, CLAP_EXT_PRESET_LOAD_COMPAT, clap_host_preset_load,
};
use clap_sys::factory::preset_discovery::*;
use clap_sys::plugin::clap_plugin;
use clap_sys::universal_plugin_id::clap_universal_plugin_id;
use clap_sys::version::CLAP_VERSION;
use ichos_core::preset::{PRESET_EXTENSION, PresetKey, PresetSource, user_preset_dir};
use ichos_core::wrapper::{apply_preset, read_preset_file};
use ichos_core::{Plugin, Preset};
use std::any::Any;
use std::ffi::{CStr, CString, c_char, c_void};
use std::path::Path;
use std::sync::OnceLock;

fn cstring(s: &str) -> CString {
    CString::new(s.replace('\0', "")).unwrap_or_default()
}

/// `location` as a path, for `CLAP_PRESET_DISCOVERY_LOCATION_FILE`.
unsafe fn path_of<'a>(location: *const c_char) -> Option<&'a Path> {
    if location.is_null() {
        return None;
    }
    unsafe { CStr::from_ptr(location) }
        .to_str()
        .ok()
        .map(Path::new)
}

// ---- discovery factory ----

static DISCOVERY: OnceLock<Box<dyn Any + Send + Sync>> = OnceLock::new();

pub(crate) fn discovery_factory<P: Plugin>() -> Option<&'static DiscoveryFactory<P>> {
    DISCOVERY
        .get_or_init(|| Box::new(DiscoveryFactory::<P>::new()))
        .downcast_ref::<DiscoveryFactory<P>>()
}

/// `#[repr(C)]` with the CLAP struct first, so a pointer to this is a valid
/// `clap_preset_discovery_factory*`.
#[repr(C)]
pub(crate) struct DiscoveryFactory<P: Plugin> {
    clap: clap_preset_discovery_factory,
    descriptor: clap_preset_discovery_provider_descriptor,
    /// Provider ID, name, vendor, then the plugin ID.
    strings: Vec<CString>,
    _marker: std::marker::PhantomData<fn() -> P>,
}

// SAFETY: the descriptor points into `strings`, never mutated after construction.
unsafe impl<P: Plugin> Send for DiscoveryFactory<P> {}
unsafe impl<P: Plugin> Sync for DiscoveryFactory<P> {}

impl<P: Plugin> DiscoveryFactory<P> {
    fn new() -> Self {
        let info = P::INFO;
        let strings = vec![
            cstring(&format!("{}.presets", info.id)),
            cstring(&format!("{} presets", info.name)),
            cstring(info.vendor),
            cstring(info.id),
        ];
        Self {
            clap: clap_preset_discovery_factory {
                count: Some(Self::count),
                get_descriptor: Some(Self::descriptor),
                create: Some(Self::create),
            },
            descriptor: clap_preset_discovery_provider_descriptor {
                clap_version: CLAP_VERSION,
                id: strings[0].as_ptr(),
                name: strings[1].as_ptr(),
                vendor: strings[2].as_ptr(),
            },
            strings,
            _marker: std::marker::PhantomData,
        }
    }

    unsafe extern "C" fn count(_: *const clap_preset_discovery_factory) -> u32 {
        1
    }

    unsafe extern "C" fn descriptor(
        _: *const clap_preset_discovery_factory,
        index: u32,
    ) -> *const clap_preset_discovery_provider_descriptor {
        match (index, discovery_factory::<P>()) {
            (0, Some(f)) => &f.descriptor,
            _ => std::ptr::null(),
        }
    }

    unsafe extern "C" fn create(
        _: *const clap_preset_discovery_factory,
        indexer: *const clap_preset_discovery_indexer,
        provider_id: *const c_char,
    ) -> *const clap_preset_discovery_provider {
        let Some(f) = discovery_factory::<P>() else {
            return std::ptr::null();
        };
        if indexer.is_null()
            || provider_id.is_null()
            || unsafe { CStr::from_ptr(provider_id) } != f.strings[0].as_c_str()
        {
            return std::ptr::null();
        }
        std::panic::catch_unwind(|| Provider::<P>::create(f, indexer)).unwrap_or(std::ptr::null())
    }
}

// ---- provider ----

/// One indexing session. `#[repr(C)]` with the CLAP struct first.
#[repr(C)]
struct Provider<P: Plugin> {
    clap: clap_preset_discovery_provider,
    indexer: *const clap_preset_discovery_indexer,
    factory: &'static DiscoveryFactory<P>,
    presets: Vec<Preset>,
}

impl<P: Plugin> Provider<P> {
    fn create(
        factory: &'static DiscoveryFactory<P>,
        indexer: *const clap_preset_discovery_indexer,
    ) -> *const clap_preset_discovery_provider {
        let provider = Box::new(Self {
            clap: clap_preset_discovery_provider {
                desc: &factory.descriptor,
                provider_data: std::ptr::null_mut(),
                init: Some(Self::init),
                destroy: Some(Self::destroy),
                get_metadata: Some(Self::get_metadata),
                get_extension: Some(Self::get_extension),
            },
            indexer,
            factory,
            presets: Vec::new(),
        });
        let raw = Box::into_raw(provider);
        unsafe { (*raw).clap.provider_data = raw.cast() };
        raw as *const clap_preset_discovery_provider
    }

    /// Runs `f` with the provider, or returns `default` on null or panic.
    fn with<R>(
        provider: *const clap_preset_discovery_provider,
        default: R,
        f: impl FnOnce(&mut Self) -> R,
    ) -> R {
        if provider.is_null() {
            return default;
        }
        // SAFETY: the host passes back the pointer `create` returned, and calls
        // a provider from one thread at a time.
        let this = unsafe { &mut *(provider as *mut Self) };
        std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| f(this))).unwrap_or(default)
    }

    unsafe extern "C" fn init(provider: *const clap_preset_discovery_provider) -> bool {
        Self::with(provider, false, |this| {
            this.presets = P::factory_presets();
            let indexer = unsafe { &*this.indexer };
            let name = cstring(&format!("{} preset", P::INFO.name));
            let extension = cstring(PRESET_EXTENSION);
            let filetype = clap_preset_discovery_filetype {
                name: name.as_ptr(),
                description: c"".as_ptr(),
                file_extension: extension.as_ptr(),
            };
            if let Some(declare) = indexer.declare_filetype {
                unsafe { declare(this.indexer, &filetype) };
            }
            let Some(declare) = indexer.declare_location else {
                return true;
            };
            if !this.presets.is_empty() {
                let name = cstring(&format!("{} factory presets", P::INFO.name));
                let location = clap_preset_discovery_location {
                    flags: CLAP_PRESET_DISCOVERY_IS_FACTORY_CONTENT,
                    name: name.as_ptr(),
                    kind: CLAP_PRESET_DISCOVERY_LOCATION_PLUGIN,
                    location: std::ptr::null(),
                };
                unsafe { declare(this.indexer, &location) };
            }
            // The user folder only once something has been saved into it.
            let user = user_preset_dir(&P::INFO).filter(|d| d.is_dir());
            if let Some(dir) = user.as_ref().and_then(|d| d.to_str()) {
                let name = cstring(&format!("{} user presets", P::INFO.name));
                let dir = cstring(dir);
                let location = clap_preset_discovery_location {
                    flags: CLAP_PRESET_DISCOVERY_IS_USER_CONTENT,
                    name: name.as_ptr(),
                    kind: CLAP_PRESET_DISCOVERY_LOCATION_FILE,
                    location: dir.as_ptr(),
                };
                unsafe { declare(this.indexer, &location) };
            }
            true
        })
    }

    unsafe extern "C" fn destroy(provider: *const clap_preset_discovery_provider) {
        if provider.is_null() {
            return;
        }
        // SAFETY: created by Box::into_raw in `create`; destroyed once.
        let this = unsafe { Box::from_raw(provider as *mut Self) };
        let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(move || drop(this)));
    }

    unsafe extern "C" fn get_metadata(
        provider: *const clap_preset_discovery_provider,
        kind: clap_preset_discovery_location_kind,
        location: *const c_char,
        receiver: *const clap_preset_discovery_metadata_receiver,
    ) -> bool {
        if receiver.is_null() {
            return false;
        }
        Self::with(provider, false, |this| {
            let plugin_id = this.factory.strings[3].as_ptr();
            if kind == CLAP_PRESET_DISCOVERY_LOCATION_PLUGIN {
                for preset in &this.presets {
                    let flags = CLAP_PRESET_DISCOVERY_IS_FACTORY_CONTENT;
                    if !unsafe { describe(receiver, plugin_id, preset, Some(&preset.name), flags) }
                    {
                        break;
                    }
                }
                return true;
            }
            let Some(path) = (unsafe { path_of(location) }) else {
                return false;
            };
            match read_preset_file(path) {
                Ok(preset) => {
                    let flags = CLAP_PRESET_DISCOVERY_IS_USER_CONTENT;
                    unsafe { describe(receiver, plugin_id, &preset, None, flags) };
                    true
                }
                Err(e) => {
                    let r = unsafe { &*receiver };
                    if let Some(on_error) = r.on_error {
                        let msg = cstring(&e.to_string());
                        unsafe { on_error(receiver, 0, msg.as_ptr()) };
                    }
                    false
                }
            }
        })
    }

    unsafe extern "C" fn get_extension(
        _: *const clap_preset_discovery_provider,
        _: *const c_char,
    ) -> *const c_void {
        std::ptr::null()
    }
}

/// Sends one preset's metadata. Returns whether the host wants more.
unsafe fn describe(
    receiver: *const clap_preset_discovery_metadata_receiver,
    plugin_id: *const c_char,
    preset: &Preset,
    load_key: Option<&str>,
    flags: u32,
) -> bool {
    let r = unsafe { &*receiver };
    let name = cstring(&preset.name);
    let key = load_key.map(cstring);
    let begin = r.begin_preset.is_some_and(|begin| unsafe {
        begin(
            receiver,
            name.as_ptr(),
            key.as_ref().map_or(std::ptr::null(), |k| k.as_ptr()),
        )
    });
    if !begin {
        return false;
    }
    let id = clap_universal_plugin_id {
        abi: c"clap".as_ptr(),
        id: plugin_id,
    };
    unsafe {
        if let Some(f) = r.add_plugin_id {
            f(receiver, &id);
        }
        if let Some(f) = r.set_flags {
            f(receiver, flags);
        }
        let text = |f: Option<
            unsafe extern "C" fn(*const clap_preset_discovery_metadata_receiver, *const c_char),
        >,
                    s: &str| {
            if let (Some(f), false) = (f, s.is_empty()) {
                let s = cstring(s);
                f(receiver, s.as_ptr());
            }
        };
        text(r.add_creator, &preset.author);
        text(r.set_description, &preset.comment);
        text(r.add_feature, &preset.category);
        for tag in &preset.tags {
            text(r.add_feature, tag);
        }
    }
    true
}

// ---- preset-load ----

/// The host's `preset-load` extension, if it has one.
unsafe fn host_preset_load<P: Plugin>(this: &Instance<P>) -> *const clap_host_preset_load {
    let ext: *const clap_host_preset_load =
        unsafe { this.host_extension(CLAP_EXT_PRESET_LOAD) }.get();
    if ext.is_null() {
        unsafe { this.host_extension(CLAP_EXT_PRESET_LOAD_COMPAT) }.get()
    } else {
        ext
    }
}

pub(crate) unsafe extern "C" fn from_location<P: Plugin>(
    plugin: *const clap_plugin,
    kind: clap_preset_discovery_location_kind,
    location: *const c_char,
    load_key: *const c_char,
) -> bool {
    with::<P, _>(plugin, false, |this| {
        let Some(table) = this.table() else {
            return false;
        };
        let mut path = None;
        let preset = if kind == CLAP_PRESET_DISCOVERY_LOCATION_PLUGIN {
            let key = (!load_key.is_null()).then(|| {
                unsafe { CStr::from_ptr(load_key) }
                    .to_string_lossy()
                    .into_owned()
            });
            P::factory_presets()
                .into_iter()
                .find(|p| Some(&p.name) == key.as_ref())
                .ok_or_else(|| "no factory preset by that name".to_string())
        } else {
            path = unsafe { path_of(location) }.map(Path::to_path_buf);
            match &path {
                Some(path) => read_preset_file(path).map_err(|e| e.to_string()),
                None => Err("no preset file given".into()),
            }
        };
        let result = preset.and_then(|p| {
            apply_preset(table, this.custom_state(), &p).map_err(|e| e.to_string())?;
            // so the editor's preset bar shows it
            let source = if path.is_some() {
                PresetSource::User
            } else {
                PresetSource::Factory
            };
            table.preset_sync().set_current(Some(PresetKey {
                source,
                name: p.name,
                path,
            }));
            Ok(())
        });
        this.rescan_param_values();
        let host = unsafe { host_preset_load(this) };
        if !host.is_null() {
            let host = unsafe { &*host };
            match &result {
                Ok(()) => {
                    if let Some(loaded) = host.loaded {
                        unsafe { loaded(this.host.get(), kind, location, load_key) };
                    }
                }
                Err(e) => {
                    if let Some(on_error) = host.on_error {
                        let msg = cstring(e);
                        unsafe {
                            on_error(this.host.get(), kind, location, load_key, 0, msg.as_ptr())
                        };
                    }
                }
            }
        }
        result.is_ok()
    })
}
