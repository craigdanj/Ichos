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
//! | `vello` | Vello editors: GPU vector graphics (feature `vello`) |
//! | `standalone` | Desktop app runner (feature `standalone`) |
//! | `clap` | CLAP plugin export (feature `clap`) |
//! | `vst3` | VST3 plugin export (feature `vst3`) |
//! | `lv2` | LV2 plugin export (feature `lv2`) |
//! | `host` | Load and run CLAP/VST3 plugins (feature `host`) |
//! | `io` | Audio files (WAV, AIFF, FLAC, MP3), resampling, recording, playback (feature `io`) |
//! | `release` | License keys and notices of new versions (feature `release`) |
//! | `sampler` | Multi-sample instruments: SFZ, sample libraries, interpolated playback, sample prep (feature `sampler`) |
//! | `link` | Tempo and beat in step with Ableton Link apps (feature `link`) |
//! | `neural` | Neural amp models: play through `.nam` captures (feature `neural`) |

pub use ichos_core::*;

/// Debug builds check `process` for allocations and frees: see [`audio_thread`].
#[cfg(all(feature = "audio-thread-guard", debug_assertions))]
#[global_allocator]
static AUDIO_THREAD_GUARD: audio_thread::GuardedAllocator =
    audio_thread::GuardedAllocator::system();
pub use ichos_dsp as dsp;
pub use ichos_params as params;

#[cfg(feature = "egui")]
pub use ichos_egui as gui;

#[cfg(feature = "vello")]
pub use ichos_vello as vello;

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

#[cfg(feature = "sampler")]
pub use ichos_sampler as sampler;

#[cfg(feature = "link")]
pub use ichos_link as link;
#[cfg(feature = "neural")]
pub use ichos_neural as neural;
#[cfg(feature = "release")]
pub use ichos_release as release;

/// Everything a typical plugin needs: `use ichos::prelude::*;`
pub mod prelude {
    pub use crate::params::{
        BoolParam, EnumParam, FloatParam, FloatRange, IntParam, Param, ParamEnum, Params,
    };
    /// Note lengths (`1/8.`, `1/16T`) for tempo-synced delays, LFOs and
    /// arpeggiators; `EnumParam<NoteValue>` makes a sync-rate parameter.
    pub use crate::tempo::{Feel, NoteValue};
    pub use crate::{
        Buffer, ControlPage, Editor, Event, EventKind, EventOutput, NoteExpression, NoteName,
        NoteNames, Oversampling, Plugin, PluginInfo, PluginKind, ProcessConfig, ProcessContext,
        ProcessStatus, Tail, Transport,
    };
    pub use std::sync::Arc;
}

/// The guide's code examples, compiled and run as doctests so they keep up
/// with the API. (The guide lives in `guide/`, outside this crate, so this is
/// only built by `cargo test` in the repository.)
#[cfg(all(doctest, feature = "standalone", feature = "egui"))]
mod guide {
    #[doc = include_str!("../../../guide/src/first-plugin.md")]
    mod first_plugin {}
    #[doc = include_str!("../../../guide/src/parameters.md")]
    mod parameters {}
    #[doc = include_str!("../../../guide/src/processing.md")]
    mod processing {}
    #[doc = include_str!("../../../guide/src/editors.md")]
    mod editors {}
    #[cfg(feature = "vello")]
    #[doc = include_str!("../../../guide/src/vello-editors.md")]
    mod vello_editors {}
    #[doc = include_str!("../../../guide/src/instruments.md")]
    mod instruments {}
    #[doc = include_str!("../../../guide/src/physical-modelling.md")]
    mod physical_modelling {}
    #[cfg(feature = "host")]
    #[doc = include_str!("../../../guide/src/hosting.md")]
    mod hosting {}
    #[cfg(feature = "sampler")]
    #[doc = include_str!("../../../guide/src/sampled-instruments.md")]
    mod sampled_instruments {}
}
