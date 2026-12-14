//! MTS-ESP: following a tuning master that retunes every plugin in a
//! project at once.
//!
//! MTS-ESP (ODDSound's open protocol) has one plugin or app in a project
//! act as the *master*, publishing a tuning, and any number of *clients*
//! follow it, live. [`MtsClient`] is a client. It talks to the shared
//! `libMTS` library the user installs with any MTS-ESP master, loaded at
//! run time, so a plugin built with it needs nothing extra at build time and
//! still runs where MTS-ESP isn't installed (as if no master were there).
//!
//! The master's tables live in shared memory and reading them takes no lock,
//! so [`MtsClient::update`] is real-time safe. Call it once per block and
//! hand the result to [`Voices::set_tuning`](crate::voices::Voices::set_tuning),
//! which retunes held notes when the master changes:
//!
//! ```no_run
//! use ichos_core::{mts::MtsClient, tuning::Tuning};
//!
//! // in the plugin's constructor (not on the audio thread)
//! let mts = MtsClient::connect();
//! let mut tuning = Tuning::equal();
//! // in process(), each block
//! if mts.update(&mut tuning, None) {
//!     // voices.set_tuning(&tuning);
//! }
//! ```

#![allow(unsafe_code)] // calling into the shared libMTS library

use crate::tuning::Tuning;
use std::ffi::{CStr, c_char};
use std::path::{Path, PathBuf};

type VoidFn = unsafe extern "C" fn();
type BoolFn = unsafe extern "C" fn() -> bool;
type FilterFn = unsafe extern "C" fn(c_char, c_char) -> bool;
type TableFn = unsafe extern "C" fn() -> *const f64;
type ChannelTableFn = unsafe extern "C" fn(c_char) -> *const f64;
type ChannelBoolFn = unsafe extern "C" fn(c_char) -> bool;
type NameFn = unsafe extern "C" fn() -> *const c_char;

/// The libMTS entry points a client uses.
#[derive(Clone, Copy)]
struct Api {
    deregister: VoidFn,
    has_master: BoolFn,
    should_filter: FilterFn,
    should_filter_channel: Option<FilterFn>,
    table: TableFn,
    channel_table: Option<ChannelTableFn>,
    use_channel_table: Option<ChannelBoolFn>,
    scale_name: Option<NameFn>,
}

/// Where MTS-ESP masters install `libMTS` on this system.
pub fn library_path() -> PathBuf {
    if cfg!(target_os = "windows") {
        let base = std::env::var_os("CommonProgramFiles").map_or_else(
            || PathBuf::from(r"C:\Program Files\Common Files"),
            PathBuf::from,
        );
        base.join("MTS-ESP").join("LIBMTS.dll")
    } else if cfg!(target_os = "macos") {
        PathBuf::from("/Library/Application Support/MTS-ESP/libMTS.dylib")
    } else {
        PathBuf::from("/usr/local/lib/libMTS.so")
    }
}

/// Why [`MtsClient::connect_to`] couldn't load a `libMTS`: it's missing, or
/// isn't a library with MTS-ESP's functions.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MtsError(pub String);

impl std::fmt::Display for MtsError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "couldn't load libMTS: {}", self.0)
    }
}

impl std::error::Error for MtsError {}

/// A connection to MTS-ESP (see the [module docs](self)). Registers as a
/// client when made and deregisters when dropped.
pub struct MtsClient {
    api: Option<Api>,
    // after `api`, so the library outlives the calls it hands out
    _library: Option<libloading::Library>,
}

impl std::fmt::Debug for MtsClient {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("MtsClient")
            .field("installed", &self.is_installed())
            .field("has_master", &self.has_master())
            .finish()
    }
}

impl MtsClient {
    /// Connects through the installed `libMTS` ([`library_path`]). Where
    /// MTS-ESP isn't installed this still succeeds, as a client that never
    /// has a master. Loads a library: call it off the audio thread.
    pub fn connect() -> Self {
        Self::connect_to(&library_path()).unwrap_or(Self {
            api: None,
            _library: None,
        })
    }

    /// Connects through the `libMTS` at `path`.
    pub fn connect_to(path: &Path) -> Result<Self, MtsError> {
        Self::open(path).map_err(|e| MtsError(e.to_string()))
    }

    fn open(path: &Path) -> Result<Self, libloading::Error> {
        // SAFETY: libMTS is a plain C library whose initialisers only set up
        // its shared-memory link; the symbols are read with their C types.
        unsafe {
            let library = libloading::Library::new(path)?;
            let register = *library.get::<VoidFn>(b"MTS_RegisterClient\0")?;
            let api = Api {
                deregister: *library.get::<VoidFn>(b"MTS_DeregisterClient\0")?,
                has_master: *library.get::<BoolFn>(b"MTS_HasMaster\0")?,
                should_filter: *library.get::<FilterFn>(b"MTS_ShouldFilterNote\0")?,
                should_filter_channel: library
                    .get::<FilterFn>(b"MTS_ShouldFilterNoteMultiChannel\0")
                    .ok()
                    .map(|f| *f),
                table: *library.get::<TableFn>(b"MTS_GetTuningTable\0")?,
                channel_table: library
                    .get::<ChannelTableFn>(b"MTS_GetMultiChannelTuningTable\0")
                    .ok()
                    .map(|f| *f),
                use_channel_table: library
                    .get::<ChannelBoolFn>(b"MTS_UseMultiChannelTuning\0")
                    .ok()
                    .map(|f| *f),
                scale_name: library
                    .get::<NameFn>(b"MTS_GetScaleName\0")
                    .ok()
                    .map(|f| *f),
            };
            register();
            Ok(Self {
                api: Some(api),
                _library: Some(library),
            })
        }
    }

    /// Whether `libMTS` was found and loaded.
    pub fn is_installed(&self) -> bool {
        self.api.is_some()
    }

    /// Whether a master is publishing a tuning now. Real-time safe.
    pub fn has_master(&self) -> bool {
        // SAFETY: a libMTS entry point with its C signature, no arguments
        self.api.is_some_and(|api| unsafe { (api.has_master)() })
    }

    /// Fills `tuning` with the master's tuning: the frequency of every key,
    /// and keys the master says to ignore made silent. With `channel`
    /// (`0..16`), the master's table for that MIDI channel where it keeps
    /// one per channel. Returns `false`, leaving `tuning` as it was, when
    /// there's no master. Real-time safe: no locks, no allocation.
    pub fn update(&self, tuning: &mut Tuning, channel: Option<u8>) -> bool {
        let Some(api) = self.api else {
            return false;
        };
        // SAFETY: libMTS entry points called with their C signatures; the
        // tables they return are 128 doubles that stay valid while the
        // library is loaded (they live in its shared memory).
        unsafe {
            if !(api.has_master)() {
                return false;
            }
            let channel = channel.map(|c| (c & 15) as c_char);
            let table = match (channel, api.use_channel_table, api.channel_table) {
                (Some(c), Some(use_it), Some(get)) if use_it(c) => get(c),
                _ => (api.table)(),
            };
            if table.is_null() {
                return false;
            }
            let hz = &*(table as *const [f64; 128]);
            *tuning = Tuning::from_frequencies(hz);
            for key in 0..128u8 {
                let filtered = match (channel, api.should_filter_channel) {
                    (Some(c), Some(f)) => f(key as c_char, c),
                    _ => (api.should_filter)(key as c_char, 0),
                };
                if filtered {
                    tuning.set_pitch(key, None);
                }
            }
        }
        true
    }

    /// The name of the master's scale, if it gives one. Allocates: call it
    /// from the editor, not the audio thread.
    pub fn scale_name(&self) -> Option<String> {
        let get = self.api?.scale_name?;
        if !self.has_master() {
            return None;
        }
        // SAFETY: returns a NUL-terminated string owned by libMTS (or null)
        unsafe {
            let p = get();
            (!p.is_null())
                .then(|| CStr::from_ptr(p).to_string_lossy().into_owned())
                .filter(|s| !s.is_empty())
        }
    }
}

impl Drop for MtsClient {
    fn drop(&mut self) {
        if let Some(api) = self.api {
            // SAFETY: the matching call to MTS_RegisterClient was made in
            // `connect_to`; the library is still loaded
            unsafe { (api.deregister)() }
        }
    }
}
