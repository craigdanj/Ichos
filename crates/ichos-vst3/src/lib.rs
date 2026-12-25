//! Export an Ichos [`Plugin`](ichos_core::Plugin) as a VST3 plugin.
//!
//! ```ignore
//! ichos::vst3::export_vst3!(MySynth);
//! ```
//!
//! The plugin crate needs `crate-type = ["cdylib", "rlib"]`; `cargo ichos
//! bundle --format vst3` builds the `.vst3` bundle.
//!
//! The VST3 SDK is MIT-licensed since 3.8, and these bindings (the `vst3`
//! crate) are MIT/Apache, so plugins can ship under any licence.
//!
//! Design: one class acts as both processor and edit controller (a "single
//! component" plugin). MIDI CC, pitch bend and channel pressure reach VST3
//! plugins only as parameters, so they're mapped (IMidiMapping) to hidden
//! parameters and turned back into events before `process`. Plugins with
//! `PluginInfo::note_expressions` set advertise VST3 note expressions
//! (INoteExpressionController).

#![allow(unsafe_code)] // This crate is the COM boundary.
#![allow(non_snake_case)]
// VST3 method names.
// The SDK's enum type aliases differ between platforms, so casts that are
// no-ops on one target are needed on another.
#![allow(clippy::unnecessary_cast)]

mod component;
mod expression;
mod factory;
mod ids;
mod main_thread;
mod programs;
mod util;
mod view;

#[doc(hidden)]
pub use factory::get_plugin_factory;
#[doc(hidden)]
pub use vst3 as sys;

/// Exports `$plugin` as this library's VST3 entry points.
#[macro_export]
macro_rules! export_vst3 {
    ($plugin:ty) => {
        #[allow(unsafe_code, non_snake_case)]
        #[unsafe(no_mangle)]
        pub extern "system" fn GetPluginFactory() -> *mut $crate::sys::Steinberg::IPluginFactory {
            $crate::get_plugin_factory::<$plugin>()
        }

        #[cfg(target_os = "windows")]
        #[allow(unsafe_code, non_snake_case)]
        #[unsafe(no_mangle)]
        pub extern "system" fn InitDll() -> bool {
            true
        }

        #[cfg(target_os = "windows")]
        #[allow(unsafe_code, non_snake_case)]
        #[unsafe(no_mangle)]
        pub extern "system" fn ExitDll() -> bool {
            true
        }

        #[cfg(target_os = "macos")]
        #[allow(unsafe_code, non_snake_case)]
        #[unsafe(no_mangle)]
        pub extern "system" fn bundleEntry(_: *mut ::std::ffi::c_void) -> bool {
            true
        }

        #[cfg(target_os = "macos")]
        #[allow(unsafe_code, non_snake_case)]
        #[unsafe(no_mangle)]
        pub extern "system" fn bundleExit() -> bool {
            true
        }

        #[cfg(target_os = "linux")]
        #[allow(unsafe_code, non_snake_case)]
        #[unsafe(no_mangle)]
        pub extern "system" fn ModuleEntry(_: *mut ::std::ffi::c_void) -> bool {
            true
        }

        #[cfg(target_os = "linux")]
        #[allow(unsafe_code, non_snake_case)]
        #[unsafe(no_mangle)]
        pub extern "system" fn ModuleExit() -> bool {
            true
        }
    };
}

/// The class ID hosts use to find this plugin in saved projects, derived from
/// [`ichos_core::PluginInfo::id`]. Stable as long as the ID doesn't change.
pub fn class_id(plugin_id: &str) -> [u8; 16] {
    // Two FNV-1a 64-bit hashes with different offsets.
    let fnv = |seed: u64| {
        let mut h = seed;
        for b in plugin_id.bytes() {
            h ^= b as u64;
            h = h.wrapping_mul(0x0000_0100_0000_01b3);
        }
        h
    };
    let (a, b) = (fnv(0xcbf2_9ce4_8422_2325), fnv(0x6c62_272e_07bb_0142));
    let mut id = [0u8; 16];
    id[..8].copy_from_slice(&a.to_be_bytes());
    id[8..].copy_from_slice(&b.to_be_bytes());
    id
}

#[cfg(test)]
mod tests {
    #[test]
    fn class_ids_are_stable_and_distinct() {
        assert_eq!(
            super::class_id("dev.ichos.a"),
            super::class_id("dev.ichos.a")
        );
        assert_ne!(
            super::class_id("dev.ichos.a"),
            super::class_id("dev.ichos.b")
        );
    }
}
