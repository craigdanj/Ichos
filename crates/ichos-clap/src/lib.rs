//! Export an Ichos [`Plugin`] as a CLAP plugin.
//!
//! In the plugin crate's `Cargo.toml`:
//!
//! ```toml
//! [lib]
//! crate-type = ["cdylib", "lib"]
//! ```
//!
//! and in `lib.rs`:
//!
//! ```ignore
//! ichos::clap::export_clap!(MySynth);
//! ```
//!
//! Then `cargo ichos bundle --format clap` produces `MySynth.clap`.
//!
//! What's supported: audio ports (main in/out + sidechain), note ports (CLAP
//! notes and MIDI in, MIDI out), parameters with sample-accurate automation
//! and GUI gestures, a bypass parameter, state, latency (which may change), tail, offline rendering, knob pages for
//! hardware controllers, names for keys, voice counts, marks
//! for mapped and automated knobs, presets in the
//! host's browser (preset discovery and preset-load), and (with an editor) the
//! GUI extension.

#![allow(unsafe_code)] // This crate is the C ABI boundary; every entry point is guarded.

mod events;
mod gui;
mod indication;
mod instance;
mod notes;
mod params;
mod presets;
mod remote;
mod state;
mod surround;
mod util;
mod voices;

#[doc(hidden)]
pub use clap_sys as sys;

use clap_sys::entry::clap_plugin_entry;
use clap_sys::factory::plugin_factory::{CLAP_PLUGIN_FACTORY_ID, clap_plugin_factory};
use clap_sys::host::clap_host;
use clap_sys::plugin::{clap_plugin, clap_plugin_descriptor};
use clap_sys::version::CLAP_VERSION;
use ichos_core::{Plugin, PluginKind};
use std::any::Any;
use std::ffi::{CStr, CString, c_char, c_void};
use std::sync::OnceLock;

/// Exports `$plugin` as this library's CLAP entry point.
#[macro_export]
macro_rules! export_clap {
    ($plugin:ty) => {
        #[allow(non_upper_case_globals, unsafe_code)]
        #[unsafe(no_mangle)]
        pub static clap_entry: $crate::sys::entry::clap_plugin_entry = $crate::entry::<$plugin>();
    };
}

/// The CLAP entry for `P`. Use [`export_clap!`] rather than calling this.
#[doc(hidden)]
pub const fn entry<P: Plugin>() -> clap_plugin_entry {
    clap_plugin_entry {
        clap_version: CLAP_VERSION,
        init: Some(entry_init),
        deinit: Some(entry_deinit),
        get_factory: Some(get_factory::<P>),
    }
}

unsafe extern "C" fn entry_init(_path: *const c_char) -> bool {
    true
}

unsafe extern "C" fn entry_deinit() {}

/// One plugin per library, so one factory per process. Keyed by type so a
/// mismatch can't produce a wrongly typed factory.
static FACTORY: OnceLock<Box<dyn Any + Send + Sync>> = OnceLock::new();

unsafe extern "C" fn get_factory<P: Plugin>(factory_id: *const c_char) -> *const c_void {
    use clap_sys::factory::preset_discovery::{
        CLAP_PRESET_DISCOVERY_FACTORY_ID, CLAP_PRESET_DISCOVERY_FACTORY_ID_COMPAT,
    };
    if factory_id.is_null() {
        return std::ptr::null();
    }
    let id = unsafe { CStr::from_ptr(factory_id) };
    if id == CLAP_PLUGIN_FACTORY_ID {
        factory::<P>().map_or(std::ptr::null(), |f| (f as *const Factory<P>).cast())
    } else if id == CLAP_PRESET_DISCOVERY_FACTORY_ID
        || id == CLAP_PRESET_DISCOVERY_FACTORY_ID_COMPAT
    {
        presets::discovery_factory::<P>().map_or(std::ptr::null(), |f| {
            (f as *const presets::DiscoveryFactory<P>).cast()
        })
    } else {
        std::ptr::null()
    }
}

fn factory<P: Plugin>() -> Option<&'static Factory<P>> {
    FACTORY
        .get_or_init(|| Box::new(Factory::<P>::new()))
        .downcast_ref::<Factory<P>>()
}

/// The factory and the descriptor it hands out. `#[repr(C)]` with the CLAP
/// struct first, so a pointer to this is a valid `clap_plugin_factory*`.
#[repr(C)]
pub(crate) struct Factory<P: Plugin> {
    clap: clap_plugin_factory,
    descriptor: clap_plugin_descriptor,
    // Owned strings the descriptor points into.
    _strings: Vec<CString>,
    _features: Vec<*const c_char>,
    _marker: std::marker::PhantomData<fn() -> P>,
}

// SAFETY: the raw pointers point into `_strings` / `_features`, which are never
// mutated after construction.
unsafe impl<P: Plugin> Send for Factory<P> {}
unsafe impl<P: Plugin> Sync for Factory<P> {}

impl<P: Plugin> Factory<P> {
    fn new() -> Self {
        let info = P::INFO;
        let cstring = |s: &str| CString::new(s.replace('\0', "")).unwrap_or_default();
        let strings: Vec<CString> = [info.id, info.name, info.vendor, info.url, info.version, ""]
            .iter()
            .map(|s| cstring(s))
            .collect();
        let features: &[&CStr] = match info.kind {
            PluginKind::Instrument => &[c"instrument", c"synthesizer", c"stereo"],
            PluginKind::Effect => &[c"audio-effect", c"stereo"],
            PluginKind::MidiEffect => &[c"note-effect"],
            _ => &[c"audio-effect", c"stereo"],
        };
        let mut feature_ptrs: Vec<*const c_char> = features.iter().map(|f| f.as_ptr()).collect();
        feature_ptrs.push(std::ptr::null());
        let p = |i: usize| strings[i].as_ptr();
        let descriptor = clap_plugin_descriptor {
            clap_version: CLAP_VERSION,
            id: p(0),
            name: p(1),
            vendor: p(2),
            url: p(3),
            manual_url: p(5),
            support_url: p(5),
            version: p(4),
            description: p(5),
            features: feature_ptrs.as_ptr(),
        };
        Self {
            clap: clap_plugin_factory {
                get_plugin_count: Some(Self::count),
                get_plugin_descriptor: Some(Self::descriptor),
                create_plugin: Some(Self::create),
            },
            descriptor,
            _strings: strings,
            _features: feature_ptrs,
            _marker: std::marker::PhantomData,
        }
    }

    unsafe extern "C" fn count(_: *const clap_plugin_factory) -> u32 {
        1
    }

    unsafe extern "C" fn descriptor(
        _: *const clap_plugin_factory,
        index: u32,
    ) -> *const clap_plugin_descriptor {
        match (index, factory::<P>()) {
            (0, Some(f)) => &f.descriptor,
            _ => std::ptr::null(),
        }
    }

    unsafe extern "C" fn create(
        _: *const clap_plugin_factory,
        host: *const clap_host,
        plugin_id: *const c_char,
    ) -> *const clap_plugin {
        let Some(f) = factory::<P>() else {
            return std::ptr::null();
        };
        if host.is_null()
            || plugin_id.is_null()
            || unsafe { CStr::from_ptr(plugin_id) } != f._strings[0].as_c_str()
        {
            return std::ptr::null();
        }
        instance::Instance::<P>::create(host, &f.descriptor)
    }
}
