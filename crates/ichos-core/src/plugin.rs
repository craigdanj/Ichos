use crate::voices::VoiceInfo;
use crate::{
    Buffer, ChannelLayout, ControlPage, Editor, Event, EventOutput, NoteNames, Preset, Transport,
};
use ichos_params::Params;
use std::sync::Arc;

/// What a plugin does, which decides where DAWs offer it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum PluginKind {
    /// Makes sound from notes.
    Instrument,
    /// Changes incoming audio.
    Effect,
    /// Changes incoming notes and MIDI, with no audio: an arpeggiator, a
    /// chord generator, a transposer. When bypassed, its input events pass
    /// through unchanged.
    MidiEffect,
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
    /// Channels on an optional sidechain input bus. `0` for none.
    pub sidechain_channels: u32,
    /// Which speaker each main input channel is. [`ChannelLayout::Auto`]
    /// (the default) means mono, stereo or unnamed by count. Set it with
    /// [`PluginInfo::with_layouts`], which keeps the counts in step.
    pub input_layout: ChannelLayout,
    /// Which speaker each main output channel is.
    pub output_layout: ChannelLayout,
    /// Whether the plugin wants note and MIDI events.
    pub wants_midi: bool,
    /// Whether the plugin sends note and MIDI events (arpeggiators, sequencers).
    pub produces_midi: bool,
    /// Whether the plugin handles per-note [`crate::EventKind::NoteExpression`]
    /// events. VST3 hosts only send them to plugins that advertise them.
    pub note_expressions: bool,
}

impl PluginInfo {
    /// Defaults for everything except the identity fields. Use it with struct
    /// update syntax: `PluginInfo { name: "…", ..PluginInfo::effect() }`.
    pub const fn effect() -> Self {
        Self {
            name: "",
            vendor: "",
            id: "",
            version: "0.1.0",
            url: "",
            kind: PluginKind::Effect,
            input_channels: 2,
            output_channels: 2,
            sidechain_channels: 0,
            input_layout: ChannelLayout::Auto,
            output_layout: ChannelLayout::Auto,
            wants_midi: false,
            produces_midi: false,
            note_expressions: false,
        }
    }

    /// Like [`PluginInfo::effect`], for a MIDI effect: notes and MIDI in and
    /// out, no audio.
    pub const fn midi_effect() -> Self {
        Self {
            kind: PluginKind::MidiEffect,
            input_channels: 0,
            output_channels: 0,
            wants_midi: true,
            produces_midi: true,
            ..Self::effect()
        }
    }

    /// Sets the main input and output layouts, and their channel counts to
    /// match. Pass [`ChannelLayout::Auto`] to leave a side as it is; an
    /// instrument passes it for the input.
    ///
    /// # Panics
    /// At compile time, in a `const`, for an invalid layout (ambisonics
    /// above third order, or more than [`crate::MAX_CHANNELS`] channels).
    pub const fn with_layouts(mut self, input: ChannelLayout, output: ChannelLayout) -> Self {
        assert!(
            input.is_valid() && output.is_valid(),
            "invalid channel layout"
        );
        if let Some(n) = input.channels() {
            self.input_channels = n;
            self.input_layout = input;
        }
        if let Some(n) = output.channels() {
            self.output_channels = n;
            self.output_layout = output;
        }
        self
    }

    /// The main input's layout, with `Auto` resolved from the channel count.
    /// A layout whose count doesn't match `input_channels` counts as `Auto`.
    pub const fn input_layout(&self) -> ChannelLayout {
        checked(self.input_layout, self.input_channels)
    }

    /// The main output's layout, resolved as [`PluginInfo::input_layout`] is.
    pub const fn output_layout(&self) -> ChannelLayout {
        checked(self.output_layout, self.output_channels)
    }

    /// Like [`PluginInfo::effect`], for a stereo instrument that wants MIDI.
    pub const fn instrument() -> Self {
        Self {
            kind: PluginKind::Instrument,
            input_channels: 0,
            wants_midi: true,
            ..Self::effect()
        }
    }
}

const fn checked(layout: ChannelLayout, channels: u32) -> ChannelLayout {
    match layout.channels() {
        Some(n) if n == channels => layout,
        _ => ChannelLayout::Auto.resolve(channels),
    }
}

/// Settings for one processing session, passed to [`Plugin::prepare`].
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ProcessConfig {
    pub sample_rate: f64,
    /// The largest block [`Plugin::process`] will receive. Smaller blocks are common.
    pub max_block_frames: usize,
    pub input_channels: usize,
    pub output_channels: usize,
    /// `false` during offline (faster than real time) rendering. Hosts may
    /// switch later without preparing again: [`ProcessContext::realtime`] is
    /// always up to date.
    pub realtime: bool,
}

impl Default for ProcessConfig {
    /// 48 kHz, blocks of up to 512 frames, stereo in and out, real time:
    /// for tests, as `ProcessConfig { sample_rate: 44_100.0, ..Default::default() }`.
    fn default() -> Self {
        Self {
            sample_rate: 48_000.0,
            max_block_frames: 512,
            input_channels: 2,
            output_channels: 2,
            realtime: true,
        }
    }
}

/// Everything except the main audio that [`Plugin::process`] needs for one block.
///
/// The wrappers make these. To call `process` yourself (in a test, say), use
/// [`ProcessContext::new`]; fields may be added, so it can't be written out.
#[derive(Debug)]
#[non_exhaustive]
pub struct ProcessContext<'a> {
    /// Incoming events, sorted by [`Event::time`].
    pub events: &'a [Event],
    /// Events the plugin sends to the host. Push them in time order.
    pub output_events: &'a mut EventOutput,
    /// Sidechain input, one slice per channel. Empty when there's no sidechain
    /// or the host hasn't connected one.
    pub sidechain: &'a [&'a [f32]],
    pub transport: Transport,
    pub sample_rate: f64,
    /// `false` while the host renders offline (an export or a freeze), when
    /// there's no deadline: a chance to use a slower, better method.
    pub realtime: bool,
}

impl<'a> ProcessContext<'a> {
    /// A block with `events` in and `output_events` out, at `sample_rate`,
    /// with no sidechain and a stopped transport.
    pub fn new(events: &'a [Event], output_events: &'a mut EventOutput, sample_rate: f64) -> Self {
        Self {
            events,
            output_events,
            sidechain: &[],
            transport: Transport::default(),
            sample_rate,
            realtime: true,
        }
    }

    /// With the host's transport (tempo, position, playing).
    pub fn with_transport(mut self, transport: Transport) -> Self {
        self.transport = transport;
        self
    }

    /// As a block of an offline render.
    pub fn offline(mut self) -> Self {
        self.realtime = false;
        self
    }

    /// With sidechain input, one slice per channel.
    pub fn with_sidechain(mut self, sidechain: &'a [&'a [f32]]) -> Self {
        self.sidechain = sidechain;
        self
    }
}

/// What [`Plugin::process`] reports back to the host.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum ProcessStatus {
    /// Keep calling as normal.
    Normal,
    /// The output is silent and will stay silent until new input or events
    /// arrive. Hosts may skip processing.
    Sleep,
    /// Something went wrong. The wrapper outputs silence for this block.
    Error(&'static str),
}

/// How long a plugin keeps making sound after its input stops.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Tail {
    /// Output stops when input stops.
    #[default]
    None,
    /// Output continues for this many samples (a reverb tail, a delay's echoes).
    Samples(u32),
    /// Output may never stop by itself (an oscillator, an infinite-feedback delay).
    Infinite,
}

/// The string ID wrappers use for the host-visible bypass parameter they add
/// to every plugin. Plugins don't declare it themselves.
pub const BYPASS_ID: &str = "ichos.bypass";

/// An audio processor: an instrument, an effect, or the engine of a standalone app.
///
/// Implement it once and every Ichos wrapper can run it.
///
/// # Threads
///
/// Wrappers call [`Plugin::editor`] once, on the main thread, right after
/// `Default`. [`Plugin::prepare`] and [`Plugin::tail`] run on the main thread
/// while audio is stopped. [`Plugin::process`] and [`Plugin::reset`] run on
/// the audio thread. [`Plugin::latency_samples`] and [`Plugin::voice_info`]
/// run on either.
pub trait Plugin: Default + Send + 'static {
    const INFO: PluginInfo;
    type Params: Params;

    /// Runs [`process`](Plugin::process) at a multiple of the host's sample
    /// rate, for distortion and other processing that would otherwise alias.
    /// The wrapper upsamples the input, calls `process` (and `prepare`) at
    /// the higher rate, filters and downsamples the output, scales event
    /// times and transport positions to match, and reports the added latency
    /// to the host. [`latency_samples`](Plugin::latency_samples) and
    /// [`tail`](Plugin::tail) are at the plugin's (oversampled) rate.
    ///
    /// ```ignore
    /// const OVERSAMPLING: Oversampling = Oversampling::linear(4);
    /// ```
    ///
    /// Oversampled plugins process in `f32`, even in double-precision hosts.
    const OVERSAMPLING: crate::Oversampling = crate::Oversampling::NONE;

    /// The shared parameter object. Return the same `Arc` every time.
    fn params(&self) -> Arc<Self::Params>;

    /// Called before processing starts and whenever the sample rate or block
    /// size changes. Allocate buffers here. Return `false` if the
    /// configuration isn't supported.
    fn prepare(&mut self, config: &ProcessConfig) -> bool {
        let _ = config;
        true
    }

    /// Clears internal state (delay lines, envelopes, voices) without
    /// reallocating.
    fn reset(&mut self) {}

    /// Processes one block in place. Runs on the audio thread: see the
    /// real-time rules in the crate docs.
    ///
    /// Effects receive their input in `buffer`; instruments receive silence.
    fn process(
        &mut self,
        buffer: &mut Buffer<'_, '_>,
        context: &mut ProcessContext<'_>,
    ) -> ProcessStatus;

    /// Whether [`Plugin::process_f64`] is implemented. Hosts running in double
    /// precision (some VST3 and CLAP hosts can) then hand the plugin 64-bit
    /// audio end to end. Without it, double-precision hosts still work: the
    /// wrapper converts to and from `f32` around [`Plugin::process`].
    const DOUBLE_PRECISION: bool = false;

    /// Processes one block in double precision, when the host runs in it and
    /// [`Plugin::DOUBLE_PRECISION`] is `true`; otherwise never called. The
    /// same rules as [`Plugin::process`] apply. Sidechain input stays `f32`.
    fn process_f64(
        &mut self,
        buffer: &mut Buffer<'_, '_, f64>,
        context: &mut ProcessContext<'_>,
    ) -> ProcessStatus {
        let _ = (buffer, context);
        ProcessStatus::Error("process_f64 isn't implemented")
    }

    /// Creates the GUI, if the plugin has one. Called once; the returned
    /// editor may be opened and closed many times.
    fn editor(&mut self) -> Option<Box<dyn Editor>> {
        None
    }

    /// State that isn't a parameter (loaded samples or wavetables, MIDI-learn
    /// links, a preset name), saved with the parameters in the host's
    /// project. Called once, on the main thread, right after [`Plugin::editor`].
    fn state(&mut self) -> Option<Arc<dyn PluginState>> {
        None
    }

    /// Which parameters go together on a hardware controller's eight knobs.
    /// Put the most played ones on the first page. Without any, wrappers give
    /// every parameter a knob, in order. Called once, on the main thread,
    /// right after [`Plugin::state`]. CLAP only: no other format has it.
    fn control_pages(&self) -> Vec<ControlPage> {
        Vec::new()
    }

    /// What each key plays, for the DAW's piano roll: the drums of a kit, the
    /// chords of a chord generator. Return the same `Arc` every time, and
    /// change the names through it. Called once, on the main thread, right
    /// after [`Plugin::state`]. CLAP only so far.
    fn note_names(&self) -> Option<Arc<NoteNames>> {
        None
    }

    /// How many notes an instrument can play at once. With
    /// [`Voices`](crate::voices::Voices), return its
    /// [`info`](crate::voices::Voices::info).
    ///
    /// CLAP only: hosts that modulate each note separately (Bitwig Studio)
    /// match their own voices to it. Read after [`Plugin::editor`], and again
    /// after each block on the audio thread, so it may change with the
    /// settings but must be quick and allocate nothing.
    fn voice_info(&self) -> Option<VoiceInfo> {
        None
    }

    /// Processing delay in samples, so hosts can compensate for it.
    ///
    /// Read after each [`Plugin::prepare`], and after each block on the audio
    /// thread, so it must be quick and allocate nothing. When it changes
    /// while playing (a quality setting, say), the wrapper has the DAW line
    /// its tracks up again. Most DAWs stop and prepare the plugin for that,
    /// with a short gap in the sound, so don't let it change continuously.
    fn latency_samples(&self) -> u32 {
        0
    }

    /// How long output continues after input stops. Read after each [`Plugin::prepare`].
    fn tail(&self) -> Tail {
        Tail::None
    }

    /// Presets built into the plugin, often embedded with `include_str!` and
    /// read with [`Preset::parse`].
    ///
    /// Wrappers publish these, with the user's saved presets (from
    /// [`user_preset_dir`](crate::preset::user_preset_dir)), in each DAW's own
    /// preset browser: CLAP preset discovery (which clap-wrapper turns into AU
    /// factory presets) and a VST3 program list. Main thread; may be called
    /// without an instance, while the host indexes presets.
    fn factory_presets() -> Vec<Preset> {
        Vec::new()
    }
}

/// Extra plugin state, returned by [`Plugin::state`].
///
/// Both methods run on the main thread, possibly while audio is running, so
/// share data with the audio thread the same way the editor does (atomics,
/// queues, `Arc` swaps).
///
/// On load, wrappers restore the parameters first and then call
/// [`PluginState::load`], so it may override parameter values.
pub trait PluginState: Send + Sync + 'static {
    /// The current state as bytes.
    fn save(&self) -> Vec<u8>;

    /// Restores bytes from [`PluginState::save`], possibly from an older
    /// version of the plugin. Return `false` if they can't be used.
    fn load(&self, data: &[u8]) -> bool;
}
