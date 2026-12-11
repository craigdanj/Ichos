//! # Ichos
//!
//! A Rust framework for audio applications and plugins. Write one [`Plugin`]
//! and run it as a desktop app today, and as a CLAP, VST3, AU or LV2 plugin as
//! those wrappers land.
//!
//! Start with the [`prelude`] and the `poly-synth` example in the repository.
//!
//! | Module | Contents |
//! |---|---|
//! | crate root | [`Plugin`], buffers, events, transport ([`ichos_core`]) |
//! | [`params`] | Thread-safe parameters and preset state |
//! | [`dsp`] | Oscillators, filters, envelopes, smoothing, FFT, oversampling, convolution, chorus, phaser, reverb |
//! | `gui` | egui editors and widgets (feature `egui`) |
//! | `standalone` | Desktop app runner (feature `standalone`) |
//! | `clap` | CLAP plugin export (feature `clap`) |
//! | `vst3` | VST3 plugin export (feature `vst3`) |
//! | `lv2` | LV2 plugin export (feature `lv2`) |
//! | `host` | Load and run CLAP/VST3 plugins (feature `host`) |
//! | `io` | Audio files, resampling, recording, playback (feature `io`) |

pub use ichos_core::*;

/// Debug builds check `process` for allocations and frees: see [`audio_thread`].
#[cfg(all(feature = "audio-thread-guard", debug_assertions))]
#[global_allocator]
static AUDIO_THREAD_GUARD: audio_thread::GuardedAllocator = audio_thread::GuardedAllocator::system();
pub use ichos_dsp as dsp;
pub use ichos_params as params;

#[cfg(feature = "egui")]
pub use ichos_egui as gui;

#[cfg(feature = "standalone")]
pub use ichos_standalone as standalone;

#[cfg(feature = "clap")]
pub use ichos_clap as clap;

#[cfg(feature = "io")]
pub use ichos_io as io;

#[cfg(feature = "vst3")]
pub use ichos_vst3 as vst3;

#[cfg(feature = "lv2")]
pub use ichos_lv2 as lv2;

#[cfg(feature = "host")]
pub use ichos_host as host;

/// Everything a typical plugin needs: `use ichos::prelude::*;`
pub mod prelude {
    pub use crate::params::{
        BoolParam, EnumParam, FloatParam, FloatRange, IntParam, Param, ParamEnum, Params,
    };
    pub use crate::{
        Buffer, Editor, Event, EventKind, EventOutput, NoteExpression, Plugin, PluginInfo,
        PluginKind, ProcessConfig, ProcessContext, ProcessStatus, Tail, Transport,
    };
    pub use std::sync::Arc;
}
