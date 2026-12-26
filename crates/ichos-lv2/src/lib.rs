//! Export an Ichos [`Plugin`](ichos_core::Plugin) as an LV2 plugin (Linux hosts
//! such as Ardour, Reaper, Carla and Bitwig).
//!
//! ```ignore
//! ichos::lv2::export_lv2!(MySynth);
//! ```
//!
//! An LV2 plugin is a folder with the binary and Turtle (`.ttl`) metadata.
//! The binary exports `ichos_lv2_ttl`, which returns that metadata, so `cargo
//! ichos bundle --format lv2` can write the `.ttl` files from the build itself.
//!
//! Ports: audio in, sidechain (`lv2:isSideChain`), audio out, an atom MIDI port
//! in and/or out, one control port per parameter (plain units; the bypass
//! parameter is the standard `lv2:enabled` port), a latency port, and
//! `lv2:freeWheeling`, by which the host says it's rendering offline.
//!
//! Also:
//! - **State** (`state:interface`): parameters, MIDI learn links and the
//!   plugin's own [`PluginState`](ichos_core::PluginState) are saved with the
//!   host's session.
//! - **Presets**: [`Plugin::factory_presets`](ichos_core::Plugin::factory_presets)
//!   appear in the host's preset menu (`pset:Preset`).
//! - **UI**: the plugin's editor, embedded in the host's window (`ui:X11UI`,
//!   `ui:CocoaUI` or `ui:WindowsUI`). It needs `instance-access`, so it runs
//!   in the host's process, as hosts do by default.

#![allow(unsafe_code)] // C ABI boundary.

mod instance;
mod sys;
mod ttl;
mod ui;

#[doc(hidden)]
pub use instance::descriptor;
pub use ttl::{plugin_uri, ttl};
#[doc(hidden)]
pub use ui::ui_descriptor;

/// Exports `$plugin` as this library's LV2 entry points.
#[macro_export]
macro_rules! export_lv2 {
    ($plugin:ty) => {
        #[allow(unsafe_code)]
        #[unsafe(no_mangle)]
        pub extern "C" fn lv2_descriptor(index: u32) -> *const ::std::ffi::c_void {
            $crate::descriptor::<$plugin>(index)
        }

        #[allow(unsafe_code)]
        #[unsafe(no_mangle)]
        pub extern "C" fn lv2ui_descriptor(index: u32) -> *const ::std::ffi::c_void {
            $crate::ui_descriptor::<$plugin>(index)
        }

        /// Returns `manifest.ttl` and `<name>.ttl`, each NUL-terminated, one
        /// after the other. `binary` is the shared library's file name. The
        /// memory is never freed; the bundler calls this once.
        ///
        /// # Safety
        /// `binary` must be null or a valid C string.
        #[allow(unsafe_code)]
        #[unsafe(no_mangle)]
        pub unsafe extern "C" fn ichos_lv2_ttl(
            binary: *const ::std::ffi::c_char,
        ) -> *mut ::std::ffi::c_char {
            let binary = if binary.is_null() {
                String::new()
            } else {
                unsafe { ::std::ffi::CStr::from_ptr(binary) }
                    .to_string_lossy()
                    .into_owned()
            };
            let (manifest, plugin) = $crate::ttl::<$plugin>(&binary);
            let mut text = manifest.into_bytes();
            text.push(0);
            text.extend_from_slice(plugin.as_bytes());
            text.push(0);
            Box::into_raw(text.into_boxed_slice()).cast()
        }
    };
}
