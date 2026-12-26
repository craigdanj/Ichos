//! Multi-sample instruments: pianos, drums, anything recorded note by note.
//!
//! - [`sfz`]: read an SFZ instrument's regions, with `#define`/`#include`,
//!   header inheritance, controller defaults, keyswitches, round robins,
//!   release triggers and modulation curves.
//! - [`sf2`]: load and play SoundFonts, with their loops, envelopes and
//!   filters.
//! - [`library`]: a prepared instrument on disk (an `instrument.json` naming
//!   FLAC files) and in memory: 16-bit samples, a key × velocity map, loaded
//!   on several threads and shared by every plugin instance in the process.
//! - [`sample`]: playing a sample at any pitch, with 4-point interpolation.
//! - [`player`]: a polyphonic player for a bank of samples: key and
//!   velocity regions, round robins, one-shot or gated notes, and voice
//!   stealing with a short crossfade. Suits drums as well as gated instruments.
//! - [`prep`]: turning source recordings into a library: trimming silence
//!   and inaudible tails, thinning velocity layers, matching levels.
//!
//! The usual shape: a tool (or a first-run step) runs [`prep::build`] once on
//! the downloaded recordings; the plugin calls [`library::load`] on its
//! loader thread and plays [`SampleData::frame`] in `process`.
//!
//! ```no_run
//! use ichos_sampler::{library, prep, sfz};
//! use std::path::Path;
//!
//! // once: SFZ regions -> a prepared library
//! let regions = sfz::read(Path::new("Grand/Grand.sfz"))?;
//! let zones = regions.into_iter().map(prep::SourceZone::from).collect();
//! prep::build("grand", zones, Path::new("libs/grand"), &prep::BuildSettings::default(), &|_, _| {})?;
//!
//! // in the plugin, off the audio thread
//! let lib = library::load(Path::new("libs/grand"), &library::Progress::default())?;
//! if let Some(z) = lib.map.get(60, 100) {
//!     let zone = &lib.zones[z];
//!     let sample = &lib.samples[zone.sample as usize];
//!     let step = ichos_sampler::playback_step(zone.root, 60.0, sample.sample_rate(), 48_000.0);
//!     let (left, right) = sample.frame(0.0);
//!     # let _ = (step, left, right);
//! }
//! # Ok::<(), ichos_sampler::SamplerError>(())
//! ```

pub mod library;
pub mod map;
pub mod player;
pub mod prep;
pub mod sample;
pub mod sf2;
pub mod sfz;

pub use library::{Library, Manifest, Progress, Zone, ZoneSpec};
pub use map::KeyMap;
pub use sample::{SampleData, catmull_rom, playback_step};

use std::path::{Path, PathBuf};

/// Errors from reading instruments or preparing libraries.
#[derive(Debug)]
#[non_exhaustive]
pub enum SamplerError {
    /// A file couldn't be read, written or moved.
    Io {
        path: PathBuf,
        error: std::io::Error,
    },
    /// An audio file couldn't be decoded or encoded.
    Audio {
        path: PathBuf,
        error: ichos_io::IoError,
    },
    /// An SFZ file, manifest or library isn't usable.
    Format { path: PathBuf, message: String },
}

impl SamplerError {
    pub(crate) fn io(path: &Path, error: std::io::Error) -> Self {
        Self::Io {
            path: path.to_path_buf(),
            error,
        }
    }

    pub(crate) fn audio(path: &Path, error: ichos_io::IoError) -> Self {
        Self::Audio {
            path: path.to_path_buf(),
            error,
        }
    }

    pub(crate) fn format(path: &Path, message: impl Into<String>) -> Self {
        Self::Format {
            path: path.to_path_buf(),
            message: message.into(),
        }
    }
}

impl std::fmt::Display for SamplerError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Io { path, error } => write!(f, "{}: {error}", path.display()),
            Self::Audio { path, error } => write!(f, "{}: {error}", path.display()),
            Self::Format { path, message } => write!(f, "{}: {message}", path.display()),
        }
    }
}

impl std::error::Error for SamplerError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Io { error, .. } => Some(error),
            Self::Audio { error, .. } => Some(error),
            Self::Format { .. } => None,
        }
    }
}

pub type Result<T> = std::result::Result<T, SamplerError>;
