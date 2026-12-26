//! Audio files, sample-rate conversion, disk recording and file playback.
//!
//! - [`read_file`] / [`AudioData`]: load WAV (8/16/24/32-bit PCM, 32/64-bit
//!   float, extensible), AIFF / AIFF-C (PCM or float), FLAC or MP3 into planar
//!   `f32`.
//! - [`WavWriter`] and [`write_file`]: write 16/24-bit PCM (with TPDF dither
//!   for 16-bit) or 32-bit float WAV, or FLAC.
//! - [`resample`]: offline windowed-sinc sample-rate conversion.
//! - [`start_recording`]: record from the audio thread to disk. The audio side
//!   only copies into a ring buffer; a background thread does the writing.
//! - [`FilePlayer`]: real-time-safe playback of a loaded file.
//! - [`SoundTest`]: fails a test when code changes how something sounds.
//! - [`midi_file`]: read and write Standard MIDI Files.

mod aiff;
mod data;
#[cfg(feature = "flac")]
mod flac;
pub mod midi_file;
mod mp3;
mod player;
mod recorder;
mod reference;
mod resample;
mod wav;

pub use data::{AudioData, FileFormat, read_file, read_impulse_response, write_file};
pub use player::FilePlayer;
pub use recorder::{RecordInput, RecorderConfig, Recording, RecordingSummary, start_recording};
pub use reference::{SoundChanged, SoundTest};
pub use resample::resample;
pub use wav::{SampleFormat, WavReader, WavSpec, WavWriter};

/// Errors from reading or writing audio files.
#[derive(Debug)]
#[non_exhaustive]
pub enum IoError {
    Io(std::io::Error),
    /// The file isn't in a format we understand.
    Unsupported(String),
    /// The file claims to be a format but its contents are broken.
    Malformed(String),
}

impl std::fmt::Display for IoError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Io(e) => write!(f, "{e}"),
            Self::Unsupported(m) => write!(f, "unsupported audio file: {m}"),
            Self::Malformed(m) => write!(f, "malformed audio file: {m}"),
        }
    }
}

impl std::error::Error for IoError {}

impl From<std::io::Error> for IoError {
    fn from(e: std::io::Error) -> Self {
        Self::Io(e)
    }
}

pub type Result<T> = std::result::Result<T, IoError>;
