use crate::{Buffer, Editor, Event, Transport};
use ichos_params::Params;
use std::sync::Arc;

/// Whether a plugin makes sound from notes or changes incoming audio.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PluginKind {
    Instrument,
    Effect,
}

/// Static description of a plugin. Hosts read this before creating it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PluginInfo {
    pub name: &'static str,
    pub vendor: &'static str,
    /// Reverse-domain ID, for example `"com.example.poly-synth"`.
    /// Never change it after release: hosts use it to find the plugin in saved projects.
    pub id: &'static str,
    pub version: &'static str,
    pub url: &'static str,
    pub kind: PluginKind,
    /// Channels on the main input bus. `0` for most instruments.
    pub input_channels: u32,
    /// Channels on the main output bus.
    pub output_channels: u32,
    /// Whether the plugin wants note and MIDI events.
    pub wants_midi: bool,
}

/// Settings for one processing session, passed to [`Plugin::prepare`].
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ProcessConfig {
    pub sample_rate: f64,
    /// The largest block [`Plugin::process`] will receive. Smaller blocks are common.
    pub max_block_frames: usize,
    pub input_channels: usize,
    pub output_channels: usize,
    /// `false` during offline (faster than real time) rendering.
    pub realtime: bool,
}

/// Everything except the audio that [`Plugin::process`] needs for one block.
#[derive(Debug, Clone, Copy)]
pub struct ProcessContext<'a> {
    /// Incoming events, sorted by [`Event::time`].
    pub events: &'a [Event],
    pub transport: Transport,
    pub sample_rate: f64,
}

/// What [`Plugin::process`] reports back to the host.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ProcessStatus {
    /// Keep calling as normal.
    Normal,
    /// The output is silent and will stay silent until new input or events
    /// arrive. Hosts may skip processing.
    Sleep,
    /// Something went wrong. The wrapper outputs silence for this block.
    Error(&'static str),
}

/// An audio processor: an instrument, an effect, or the engine of a standalone app.
///
/// Implement it once and every Ichos wrapper can run it.
pub trait Plugin: Default + Send + 'static {
    const INFO: PluginInfo;
    type Params: Params;

    /// The shared parameter object. Return the same `Arc` every time.
    fn params(&self) -> Arc<Self::Params>;

    /// Called before processing starts and whenever the sample rate or block
    /// size changes. Allocate buffers here. Not on the audio thread.
    /// Return `false` if the configuration isn't supported.
    fn prepare(&mut self, config: &ProcessConfig) -> bool {
        let _ = config;
        true
    }

    /// Clears internal state (delay lines, envelopes, voices) without
    /// reallocating. May be called on the audio thread.
    fn reset(&mut self) {}

    /// Processes one block in place. Runs on the audio thread: see the
    /// real-time rules in the crate docs.
    fn process(
        &mut self,
        buffer: &mut Buffer<'_, '_>,
        context: &ProcessContext<'_>,
    ) -> ProcessStatus;

    /// Creates the GUI, if the plugin has one. Called on the main thread,
    /// possibly more than once (hosts close and reopen editors).
    fn editor(&mut self) -> Option<Box<dyn Editor>> {
        None
    }

    /// Processing delay in samples, so hosts can compensate for it.
    fn latency_samples(&self) -> u32 {
        0
    }
}
