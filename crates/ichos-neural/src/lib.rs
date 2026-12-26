//! Neural amp models: captures of real amps, pedals and whole rigs, made by
//! training a small network on a recording of the gear. This plays `.nam`
//! files, the format of the free [Neural Amp Modeler] and of the thousands of
//! captures people share for it.
//!
//! [`NeuralAmp`] is what a plugin uses: it runs a capture at any sample rate
//! and evens out levels. [`AmpModel`] is the bare network.
//!
//! ```no_run
//! use ichos_neural::{AmpModel, NeuralAmp};
//!
//! // off the audio thread: reads a file and allocates
//! let model = AmpModel::read("plexi.nam".as_ref())?;
//! let mut amp = NeuralAmp::new(model, 44_100.0);
//!
//! // in process
//! # let mut mono = vec![0.0; 512];
//! amp.process(&mut mono);
//! # Ok::<(), ichos_neural::ModelError>(())
//! ```
//!
//! Captures are of gear with one input, so a stereo plugin mixes down to mono,
//! or plays through two clones, at twice the cost. Most are of an amp without
//! its speaker: follow them with a cabinet
//! ([`ichos_dsp::fx::CabinetStage`]).
//!
//! It reads WaveNet models, both the first generation's and the second's with
//! its two sizes in a file, and LSTM, ConvNet and Linear ones. Models that use
//! the format's rarer options (FiLM, a network for the condition, one after the
//! stack) give an error that says so.
//!
//! [Neural Amp Modeler]: https://www.neuralampmodeler.com

mod activation;
mod amp;
mod network;
mod read;

pub use amp::NeuralAmp;

use network::{Network, State};
use std::path::{Path, PathBuf};
use std::sync::Arc;

/// Why a model can't be loaded.
#[derive(Debug)]
#[non_exhaustive]
pub enum ModelError {
    Io {
        path: PathBuf,
        error: std::io::Error,
    },
    /// Not a model, or a broken one.
    Malformed(String),
    /// A model that needs something this doesn't do.
    Unsupported(String),
}

impl std::fmt::Display for ModelError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Io { path, error } => write!(f, "{}: {error}", path.display()),
            Self::Malformed(m) => write!(f, "not a working amp model: {m}"),
            Self::Unsupported(m) => write!(f, "this amp model can't be played: {m}"),
        }
    }
}

impl std::error::Error for ModelError {}

pub type Result<T> = std::result::Result<T, ModelError>;

/// What a file says about itself. Many leave most of it out.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct ModelInfo {
    pub name: Option<String>,
    pub modeled_by: Option<String>,
    pub gear_make: Option<String>,
    pub gear_model: Option<String>,
    /// How loud it plays a typical guitar, in dB.
    pub loudness_db: Option<f32>,
    /// The level in dBu that full scale stood for when it was recorded, going
    /// in and coming out.
    pub input_level_dbu: Option<f32>,
    pub output_level_dbu: Option<f32>,
    /// The rate it was trained at and runs at; 48 kHz if the file doesn't say.
    pub sample_rate: f64,
}

/// A network ready to play, with its memory of the sound so far. Clones share
/// the network and have a memory each: one per channel.
#[derive(Clone)]
pub struct AmpModel {
    info: Arc<ModelInfo>,
    network: Arc<Network>,
    state: State,
    /// The state it settles into with nothing playing.
    rest: Arc<State>,
}

impl std::fmt::Debug for AmpModel {
    /// Without its thousands of numbers.
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("AmpModel")
            .field("info", &self.info)
            .finish_non_exhaustive()
    }
}

impl AmpModel {
    /// Reads a `.nam` file. Allocates and runs the network for a moment: call
    /// it off the audio thread, on a `Loader`'s for a file the user picks.
    pub fn read(path: &Path) -> Result<Self> {
        Self::read_sized(path, 1.0)
    }

    /// Like [`read`](Self::read), choosing among the sizes of a file that has
    /// more than one: 1 is the full model, less a lighter one that takes less
    /// CPU.
    pub fn read_sized(path: &Path, size: f32) -> Result<Self> {
        ichos_core::audio_thread::check("loaded an amp model");
        let text = std::fs::read_to_string(path).map_err(|error| ModelError::Io {
            path: path.to_path_buf(),
            error,
        })?;
        Self::from_json(&text, size)
    }

    /// Reads a model from the text of a `.nam` file.
    pub fn from_json(text: &str, size: f32) -> Result<Self> {
        let (mut info, network) = read::model(text, size)?;
        if info.name.as_deref() == Some("") {
            info.name = None;
        }
        let mut state = network.state();
        // the networks aren't at rest at 0: let the start-up thump pass
        let mut silence = [0.0; network::BLOCK];
        let settle = network.memory(info.sample_rate);
        for _ in 0..settle.div_ceil(silence.len()) {
            silence.fill(0.0);
            network.process(&mut state, &mut silence);
        }
        if silence.iter().any(|x| !x.is_finite()) {
            return Err(ModelError::Malformed("it doesn't give a sound".into()));
        }
        Ok(Self {
            info: Arc::new(info),
            network: Arc::new(network),
            rest: Arc::new(state.clone()),
            state,
        })
    }

    pub fn info(&self) -> &ModelInfo {
        &self.info
    }

    /// Plays `audio`, at the model's own rate, through the gear, in place.
    /// Real-time safe, and without delay.
    pub fn process(&mut self, audio: &mut [f32]) {
        for block in audio.chunks_mut(network::BLOCK) {
            self.network.process(&mut self.state, block);
        }
    }

    /// Forgets the sound so far. Real-time safe.
    pub fn reset(&mut self) {
        self.state.clone_from(&self.rest);
    }
}
