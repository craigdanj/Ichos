//! Runs an Ichos [`Plugin`] as a desktop app: opens the audio output (and input,
//! for effects), connects every MIDI input, and shows the plugin's editor.
//!
//! ```no_run
//! # use ichos_core::*;
//! # #[derive(Default)] struct MySynth;
//! # impl Plugin for MySynth {
//! #     const INFO: PluginInfo = PluginInfo { name: "x", vendor: "x", id: "x", ..PluginInfo::instrument() };
//! #     type Params = ichos_params::NoParams;
//! #     fn params(&self) -> std::sync::Arc<Self::Params> { Default::default() }
//! #     fn process(&mut self, _: &mut Buffer, _: &mut ProcessContext) -> ProcessStatus { ProcessStatus::Normal }
//! # }
//! fn main() {
//!     if let Err(e) = ichos_standalone::run::<MySynth>() {
//!         eprintln!("{e}");
//!         std::process::exit(1);
//!     }
//! }
//! ```
//!
//! Command-line flags: `--list-devices`, `--output <name>`, `--input <name>`,
//! `--buffer <frames>`, `--no-midi`, `--record <file>`, `--state <file>`,
//! `--fresh`, `--no-state`, `--help`.
//!
//! The plugin's settings (parameters, MIDI learn links and its own
//! [`PluginState`](ichos_core::PluginState), such as a loaded file's path) are
//! restored at launch and saved on quit, and every 10 seconds while running,
//! in [`default_state_path`] unless `--state` names another file.
//!
//! With `ICHOS_DEV` set (by `cargo ichos dev`), closing the app's standard
//! input makes it save and quit.
//!
//! Apps with their own window and device menus use a [`Session`] instead: it
//! owns the plugin, switches output devices and MIDI inputs while running,
//! and falls back to a preview mode when there's no audio device.

mod devices;
mod engine;
mod midi;
mod options;
mod saved;
mod session;

pub use options::{Options, StateFile};
pub use saved::{Autosave, SavedState, default_state_path};
pub use session::{PREVIEW_SAMPLE_RATE, Session, SessionState};

use cpal::traits::{DeviceTrait, StreamTrait};
use ichos_core::wrapper::ParamTable;
use ichos_core::{Plugin, ProcessConfig};
use std::sync::atomic::Ordering;
use std::sync::{Arc, Mutex};
use std::time::Duration;

/// How often the standalone app saves the plugin's settings while running.
const AUTOSAVE_EVERY: Duration = Duration::from_secs(10);

/// Largest block passed to [`Plugin::process`]. Device callbacks larger than
/// this are split into several blocks.
pub const MAX_BLOCK_FRAMES: usize = 1024;

/// Why the standalone app couldn't start or stopped.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StandaloneError(pub String);

impl std::fmt::Display for StandaloneError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for StandaloneError {}

pub(crate) fn fail(message: impl Into<String>) -> StandaloneError {
    StandaloneError(message.into())
}

/// Creates the plugin with `Default`, reads options from the command line and runs it.
pub fn run<P: Plugin>() -> Result<(), StandaloneError> {
    let options = match Options::from_args(std::env::args().skip(1)) {
        Ok(Some(options)) => options,
        Ok(None) => return Ok(()), // --help
        Err(e) => return Err(e),
    };
    run_with(P::default(), options)
}

/// Runs an existing plugin instance with explicit options. Blocks until the
/// window closes (or Enter is pressed, for plugins without an editor).
pub fn run_with<P: Plugin>(mut plugin: P, options: Options) -> Result<(), StandaloneError> {
    ichos_core::wrapper::report_crashes(P::INFO, "app");
    let host = cpal::default_host();
    if options.list_devices {
        devices::print_devices(&host);
        let outputs = midi::output_names(P::INFO.name);
        if !outputs.is_empty() {
            println!("MIDI outputs:");
            for name in outputs {
                println!("  {name}");
            }
        }
        return Ok(());
    }

    let output = devices::output_device(&host, options.output_device.as_deref())?;
    let supported = output
        .default_output_config()
        .map_err(|e| fail(format!("{output}: {e}")))?;
    let mut stream_config = supported.config();
    if let Some(frames) = options.buffer_frames {
        stream_config.buffer_size = cpal::BufferSize::Fixed(frames);
    }
    let sample_rate = stream_config.sample_rate;

    // settings from the last launch, restored before `prepare` so anything
    // the plugin loads from them starts at the device's sample rate
    let table = Arc::new(ParamTable::new(plugin.params()));
    let path = match &options.state {
        StateFile::Default => default_state_path(&P::INFO),
        StateFile::At(path) => Some(path.clone()),
        StateFile::Off => None,
    };
    let saved = path.map(|path| Arc::new(SavedState::new(path, table.clone(), plugin.state())));
    if let (Some(saved), false) = (&saved, options.fresh) {
        match saved.restore() {
            Ok(true) => println!("restored settings from {}", saved.path().display()),
            Ok(false) => {}
            Err(e) => eprintln!(
                "warning: couldn't restore {}: {e}; starting from the defaults",
                saved.path().display()
            ),
        }
    }

    let process_config = ProcessConfig {
        sample_rate: sample_rate as f64,
        max_block_frames: MAX_BLOCK_FRAMES,
        input_channels: P::INFO.input_channels as usize,
        output_channels: P::INFO.output_channels as usize,
        realtime: true,
    };
    let mut runner = ichos_core::wrapper::OversampledRunner::new();
    if !plugin.prepare(&runner.prepare::<P>(&process_config)) {
        return Err(fail(format!(
            "{} doesn't support {process_config:?}",
            P::INFO.name
        )));
    }
    plugin.reset();
    let editor = plugin.editor();

    let (_midi_connections, midi_receivers) = if P::INFO.wants_midi && options.midi {
        midi::connect_all(P::INFO.name)
    } else {
        (Vec::new(), Vec::new())
    };

    let wants_input = P::INFO.input_channels > 0
        || P::INFO.sidechain_channels > 0
        || options.record_input.is_some();
    let input = if wants_input {
        match devices::open_input(&host, options.input_device.as_deref(), sample_rate) {
            Ok(input) => Some(input),
            Err(e) => {
                eprintln!("warning: no audio input ({e}); processing silence");
                None
            }
        }
    } else {
        None
    };
    let (_input_stream, input_audio) = match input {
        Some(i) => (Some(i.stream), Some(i.audio)),
        None => (None, None),
    };

    let mut taps = engine::Taps::default();
    let mut recordings = Vec::new();
    if let Some(path) = &options.record {
        let mut config =
            ichos_io::RecorderConfig::new(path, sample_rate, P::INFO.output_channels.max(1) as u16);
        config.format = options.record_format;
        let (tap, recording) = ichos_io::start_recording(config)
            .map_err(|e| fail(format!("{}: {e}", path.display())))?;
        taps.output = Some(tap);
        recordings.push(recording);
    }
    if let (Some(path), Some(audio)) = (&options.record_input, &input_audio) {
        let mut config =
            ichos_io::RecorderConfig::new(path, sample_rate, audio.channels.max(1) as u16);
        config.format = options.record_format;
        let (tap, recording) = ichos_io::start_recording(config)
            .map_err(|e| fail(format!("{}: {e}", path.display())))?;
        taps.input = Some(tap);
        recordings.push(recording);
    }

    let mut engine = engine::Engine::with_table(
        plugin,
        table,
        process_config,
        midi_receivers,
        input_audio,
        taps,
        runner,
    );
    if options.link {
        engine.set_link(Arc::new(ichos_link::Link::new(120.0)));
        println!("in step with Ableton Link apps on this network");
    }
    let _midi_out = if P::INFO.produces_midi && options.midi {
        match midi::open_output(P::INFO.name, options.midi_output.as_deref()) {
            Ok((out, sender)) => {
                engine.set_midi_output(sender);
                Some(out)
            }
            Err(e) => {
                eprintln!("warning: no MIDI output: {e}");
                None
            }
        }
    } else {
        None
    };
    let autosave = saved.as_ref().map(|s| s.autosave(AUTOSAVE_EVERY));
    let closing = Arc::new(Mutex::new(Some(Closing {
        autosave,
        saved,
        recordings,
    })));
    if editor.is_some() && std::env::var_os("ICHOS_DEV").is_some() {
        quit_with_input(closing.clone());
    }
    let failed = engine.failed_flag();
    let load = engine.process_load();
    let host = Arc::new(AppHost {
        midi_map: P::INFO.wants_midi.then(|| engine.midi_map()),
        load: load.clone(),
    });
    let stream =
        devices::build_output_stream(&output, &stream_config, supported.sample_format(), engine)?;
    stream
        .play()
        .map_err(|e| fail(format!("couldn't start audio: {e}")))?;

    println!(
        "{} running on \"{output}\": {sample_rate} Hz, {} channel(s)",
        P::INFO.name,
        stream_config.channels
    );

    let result = match editor {
        Some(mut editor) => editor
            .run_window(P::INFO.name, host)
            .map_err(|e| fail(e.to_string())),
        None => {
            println!("No editor. Press Enter to quit.");
            let mut line = String::new();
            let _ = std::io::stdin().read_line(&mut line);
            Ok(())
        }
    };

    drop(stream);
    report_failure(&failed);
    let stats = load.stats();
    if stats.blocks > 0 {
        println!("{stats}");
    }
    let violations = ichos_core::audio_thread::total_violations();
    if violations > 0 {
        eprintln!(
            "warning: process() allocated, freed or blocked {violations} time(s) on the audio thread (see the reports above)"
        );
    }
    finish(&closing);
    result
}

/// What's left to write when the app quits.
struct Closing {
    autosave: Option<Autosave>,
    saved: Option<Arc<SavedState>>,
    recordings: Vec<ichos_io::Recording>,
}

/// Saves the settings and ends the recordings, once: if another thread is at
/// it, waits for that.
fn finish(closing: &Mutex<Option<Closing>>) {
    let mut closing = closing.lock().unwrap_or_else(|e| e.into_inner());
    let Some(closing) = closing.take() else {
        return;
    };
    if let (Some(autosave), Some(saved)) = (closing.autosave, &closing.saved) {
        if let Err(e) = autosave.finish() {
            eprintln!(
                "warning: couldn't save settings to {}: {e}",
                saved.path().display()
            );
        }
    }
    for recording in closing.recordings {
        match recording.stop() {
            Ok(s) if s.dropped_frames > 0 => eprintln!(
                "recorded {} frames to {} ({} frames lost: the disk couldn't keep up)",
                s.frames,
                s.path.display(),
                s.dropped_frames
            ),
            Ok(s) => println!("recorded {} frames to {}", s.frames, s.path.display()),
            Err(e) => eprintln!("error finishing a recording: {e}"),
        }
    }
}

/// Quits the app when its standard input closes: how `cargo ichos dev` makes
/// way for a new version, and what happens when that program ends.
fn quit_with_input(closing: Arc<Mutex<Option<Closing>>>) {
    std::thread::spawn(move || {
        let _ = std::io::copy(&mut std::io::stdin(), &mut std::io::sink());
        finish(&closing);
        std::process::exit(0);
    });
}

fn report_failure(failed: &Arc<std::sync::atomic::AtomicBool>) {
    if failed.load(Ordering::Relaxed) {
        eprintln!("warning: the plugin panicked during processing and was silenced");
    }
}

/// The editor's host in the standalone app: edits set parameters directly,
/// and MIDI learn reaches the engine's controller links.
struct AppHost {
    midi_map: Option<Arc<ichos_core::MidiMap>>,
    load: Arc<ichos_core::ProcessLoad>,
}

impl ichos_core::GuiHost for AppHost {
    fn begin_edit(&self, _: &dyn ichos_params::Param) {}
    fn set_param(&self, param: &dyn ichos_params::Param, normalized: f32) {
        param.set_normalized(normalized);
    }
    fn end_edit(&self, _: &dyn ichos_params::Param) {}
    fn midi_map(&self) -> Option<&ichos_core::MidiMap> {
        self.midi_map.as_deref()
    }
    fn process_load(&self) -> Option<&ichos_core::ProcessLoad> {
        Some(&self.load)
    }
    fn is_standalone(&self) -> bool {
        true
    }
}
