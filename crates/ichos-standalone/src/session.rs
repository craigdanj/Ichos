//! A running plugin whose audio device and MIDI inputs can change while the
//! app runs, for apps that draw their own device menus.

use crate::devices::{self, Render};
use crate::engine::{Engine, Taps};
use crate::{MAX_BLOCK_FRAMES, SavedState, StandaloneError, fail};
use cpal::traits::{DeviceTrait, StreamTrait};
use cpal::{FromSample, SizedSample, Stream};
use ichos_core::wrapper::ParamTable;
use ichos_core::{EventKind, EventSender, Plugin, event_queue};
use midir::{MidiInput, MidiInputConnection};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

/// Sample rate of [`Session::start_preview`].
pub const PREVIEW_SAMPLE_RATE: f64 = 48_000.0;
/// Frames per block of [`Session::start_preview`].
const PREVIEW_BLOCK: usize = 256;

/// Where the session's audio is going.
#[derive(Debug, Clone, PartialEq)]
pub enum SessionState {
    Stopped,
    /// Playing through an audio device.
    Live {
        device: String,
        sample_rate: f64,
    },
    /// Processing in real time with the output discarded, so meters, scopes
    /// and voices keep moving when no device is available.
    Preview {
        sample_rate: f64,
    },
}

/// Owns a plugin and plays it through a device or in preview.
///
/// ```no_run
/// # use ichos_core::*;
/// # #[derive(Default)] struct MySynth;
/// # impl Plugin for MySynth {
/// #     const INFO: PluginInfo = PluginInfo { name: "x", vendor: "x", id: "x", ..PluginInfo::instrument() };
/// #     type Params = ichos_params::NoParams;
/// #     fn params(&self) -> std::sync::Arc<Self::Params> { Default::default() }
/// #     fn process(&mut self, _: &mut Buffer, _: &mut ProcessContext) -> ProcessStatus { ProcessStatus::Normal }
/// # }
/// use ichos_standalone::Session;
/// let mut session = Session::new(MySynth::default());
/// if let Err(e) = session.start(None) {
///     eprintln!("{e}; previewing instead");
///     session.start_preview();
/// }
/// let _ = session.connect_midi(&Session::<MySynth>::midi_inputs());
/// ```
pub struct Session<P: Plugin> {
    /// The engine while nothing is playing it.
    parked: Arc<Mutex<Option<Engine<P>>>>,
    output: Option<Stream>,
    input: Option<Stream>,
    preview: Option<Preview>,
    state: SessionState,
    notes: EventSender,
    midi_sender: Arc<Mutex<EventSender>>,
    midi: Vec<(String, MidiInputConnection<()>)>,
    failed: Arc<AtomicBool>,
    table: Arc<ParamTable>,
    custom: Option<Arc<dyn ichos_core::PluginState>>,
}

impl<P: Plugin> std::fmt::Debug for Session<P> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Session")
            .field("state", &self.state)
            .field("midi", &self.midi.iter().map(|m| &m.0).collect::<Vec<_>>())
            .finish()
    }
}

impl<P: Plugin> Session<P> {
    /// Takes ownership of `plugin`. Nothing plays until [`Session::start`] or
    /// [`Session::start_preview`].
    pub fn new(mut plugin: P) -> Self {
        let (notes, notes_rx) = event_queue(1024);
        let (midi, midi_rx) = event_queue(4096);
        let config = ichos_core::ProcessConfig {
            sample_rate: PREVIEW_SAMPLE_RATE,
            max_block_frames: MAX_BLOCK_FRAMES,
            input_channels: P::INFO.input_channels as usize,
            output_channels: P::INFO.output_channels as usize,
            realtime: true,
        };
        let table = Arc::new(ParamTable::new(plugin.params()));
        let custom = plugin.state();
        let engine = Engine::with_table(
            plugin,
            table.clone(),
            config,
            vec![notes_rx, midi_rx],
            None,
            Taps::default(),
            // prepared with the engine, below
            ichos_core::wrapper::OversampledRunner::new(),
        );
        let failed = engine.failed_flag();
        Self {
            parked: Arc::new(Mutex::new(Some(engine))),
            output: None,
            input: None,
            preview: None,
            state: SessionState::Stopped,
            notes,
            midi_sender: Arc::new(Mutex::new(midi)),
            midi: Vec::new(),
            failed,
            table,
            custom,
        }
    }

    /// The plugin's settings (parameters, MIDI learn links and its own
    /// state), kept in `path` between launches. Restore before
    /// [`Session::start`]; save whenever suits, or [autosave](SavedState::autosave).
    pub fn saved_state(&self, path: impl Into<std::path::PathBuf>) -> SavedState {
        SavedState::new(path, self.table.clone(), self.custom.clone())
    }

    /// Output device names, the system default first.
    pub fn output_devices() -> Vec<String> {
        devices::output_names(&cpal::default_host())
    }

    /// MIDI input port names.
    pub fn midi_inputs() -> Vec<String> {
        MidiInput::new("ichos-probe")
            .map(|m| {
                m.ports()
                    .iter()
                    .filter_map(|p| m.port_name(p).ok())
                    .collect()
            })
            .unwrap_or_default()
    }

    pub fn state(&self) -> &SessionState {
        &self.state
    }

    /// Sends events from the app (an on-screen keyboard) to the plugin. The
    /// sender keeps working across [`Session::start`] calls.
    pub fn events(&mut self) -> &mut EventSender {
        &mut self.notes
    }

    /// Whether the plugin panicked while processing (it is then silenced).
    pub fn failed(&self) -> bool {
        self.failed.load(Ordering::Relaxed)
    }

    /// Runs `f` on the plugin while nothing is playing. Returns `None` while
    /// a device or preview is running.
    pub fn with_plugin<R>(&mut self, f: impl FnOnce(&mut P) -> R) -> Option<R> {
        let mut parked = self.parked.lock().unwrap_or_else(|e| e.into_inner());
        parked.as_mut().map(|e| f(e.plugin_mut()))
    }

    /// Plays through the output device whose name contains `device` (case
    /// insensitive), or the system default. Stops whatever was playing first.
    /// Effects also open the default input at the same rate.
    pub fn start(&mut self, device: Option<&str>) -> Result<(), StandaloneError> {
        self.stop();
        let host = cpal::default_host();
        let output = devices::output_device(&host, device)?;
        let supported = output
            .default_output_config()
            .map_err(|e| fail(format!("{output}: {e}")))?;
        let config = supported.config();
        let sample_rate = config.sample_rate;
        let mut engine = self.take_engine()?;
        if !engine.prepare(sample_rate as f64) {
            self.park(engine);
            return Err(fail(format!(
                "{} doesn't support {sample_rate} Hz",
                P::INFO.name
            )));
        }
        let wants_input = P::INFO.input_channels > 0 || P::INFO.sidechain_channels > 0;
        let input = wants_input
            .then(|| devices::open_input(&host, None, sample_rate))
            .and_then(Result::ok);
        let (input_stream, input_audio) = match input {
            Some(i) => (Some(i.stream), Some(i.audio)),
            None => (None, None),
        };
        engine.set_input(input_audio);
        let returning = Returning {
            engine: Some(engine),
            home: self.parked.clone(),
        };
        let stream = match devices::build_output_stream(
            &output,
            &config,
            supported.sample_format(),
            returning,
        ) {
            Ok(s) => s,
            Err(e) => {
                // the failed build dropped `returning`, which parked the engine
                return Err(e);
            }
        };
        if let Err(e) = stream.play() {
            drop(stream);
            return Err(fail(format!("couldn't start audio: {e}")));
        }
        self.output = Some(stream);
        self.input = input_stream;
        self.state = SessionState::Live {
            device: output.to_string(),
            sample_rate: sample_rate as f64,
        };
        Ok(())
    }

    /// Runs the plugin in real time at [`PREVIEW_SAMPLE_RATE`] on a background
    /// thread and discards the audio. Stops whatever was playing first.
    pub fn start_preview(&mut self) {
        self.stop();
        let Ok(mut engine) = self.take_engine() else {
            return;
        };
        engine.prepare(PREVIEW_SAMPLE_RATE);
        engine.set_input(None);
        let stop = Arc::new(AtomicBool::new(false));
        let thread = {
            let stop = stop.clone();
            let mut returning = Returning {
                engine: Some(engine),
                home: self.parked.clone(),
            };
            std::thread::Builder::new()
                .name("ichos-preview".into())
                .spawn(move || {
                    let channels = (P::INFO.output_channels as usize).max(1);
                    let mut buffer = vec![0.0f32; PREVIEW_BLOCK * channels];
                    let block = Duration::from_secs_f64(PREVIEW_BLOCK as f64 / PREVIEW_SAMPLE_RATE);
                    let mut next = Instant::now();
                    while !stop.load(Ordering::Relaxed) {
                        returning.render(&mut buffer, channels);
                        next += block;
                        let now = Instant::now();
                        if next > now {
                            std::thread::sleep(next - now);
                        } else {
                            next = now;
                        }
                    }
                })
                .ok()
        };
        self.preview = Some(Preview { stop, thread });
        self.state = SessionState::Preview {
            sample_rate: PREVIEW_SAMPLE_RATE,
        };
    }

    /// Stops audio. The plugin keeps its state and can be started again.
    pub fn stop(&mut self) {
        self.output = None; // drops the callback, which parks the engine
        self.input = None;
        self.preview = None;
        self.state = SessionState::Stopped;
    }

    /// Connects these MIDI input ports (by exact name) and disconnects all
    /// others. Returns the ports that couldn't be opened.
    pub fn connect_midi(&mut self, ports: &[String]) -> Vec<(String, String)> {
        self.midi.retain(|(name, _)| ports.contains(name));
        let mut errors = Vec::new();
        for name in ports {
            if self.midi.iter().any(|(n, _)| n == name) {
                continue;
            }
            match self.open_midi(name) {
                Ok(c) => self.midi.push((name.clone(), c)),
                Err(e) => errors.push((name.clone(), e)),
            }
        }
        errors
    }

    /// Names of the connected MIDI inputs.
    pub fn connected_midi(&self) -> Vec<String> {
        self.midi.iter().map(|(n, _)| n.clone()).collect()
    }

    fn open_midi(&self, name: &str) -> Result<MidiInputConnection<()>, String> {
        let input = MidiInput::new(P::INFO.name).map_err(|e| e.to_string())?;
        let port = input
            .ports()
            .into_iter()
            .find(|p| input.port_name(p).ok().as_deref() == Some(name))
            .ok_or_else(|| format!("no MIDI input named {name:?}"))?;
        let sender = self.midi_sender.clone();
        input
            .connect(
                &port,
                &format!("{} in", P::INFO.name),
                move |_, bytes, _| {
                    if let Some(event) = EventKind::from_midi(bytes) {
                        // MIDI threads share this lock; the audio thread never takes it
                        if let Ok(mut s) = sender.lock() {
                            s.send(event);
                        }
                    }
                },
                (),
            )
            .map_err(|e| e.to_string())
    }

    fn park(&self, engine: Engine<P>) {
        *self.parked.lock().unwrap_or_else(|e| e.into_inner()) = Some(engine);
    }

    /// The engine, once the last stream or preview has handed it back.
    fn take_engine(&self) -> Result<Engine<P>, StandaloneError> {
        // Audio backends drop the callback when the stream is dropped, but
        // allow a moment for one that finishes on its own thread.
        for _ in 0..200 {
            if let Some(e) = self.parked.lock().unwrap_or_else(|e| e.into_inner()).take() {
                return Ok(e);
            }
            std::thread::sleep(Duration::from_millis(5));
        }
        Err(fail("the audio engine is still in use"))
    }
}

impl<P: Plugin> Drop for Session<P> {
    fn drop(&mut self) {
        self.stop();
    }
}

/// Holds the engine on the audio thread and parks it again when dropped.
struct Returning<P: Plugin> {
    engine: Option<Engine<P>>,
    home: Arc<Mutex<Option<Engine<P>>>>,
}

impl<P: Plugin> Render for Returning<P> {
    fn render<T: SizedSample + FromSample<f32>>(&mut self, out: &mut [T], channels: usize) {
        if let Some(e) = self.engine.as_mut() {
            e.render(out, channels);
        }
    }
}

impl<P: Plugin> Drop for Returning<P> {
    fn drop(&mut self) {
        if let Some(engine) = self.engine.take() {
            *self.home.lock().unwrap_or_else(|e| e.into_inner()) = Some(engine);
        }
    }
}

struct Preview {
    stop: Arc<AtomicBool>,
    thread: Option<JoinHandle<()>>,
}

impl Drop for Preview {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ichos_core::{Buffer, PluginInfo, ProcessContext, ProcessStatus};
    use ichos_params::NoParams;
    use std::sync::atomic::AtomicUsize;

    #[derive(Default)]
    struct Counter {
        notes: Arc<AtomicUsize>,
        blocks: Arc<AtomicUsize>,
        rate: f64,
    }

    impl Plugin for Counter {
        const INFO: PluginInfo = PluginInfo {
            name: "Counter",
            vendor: "Ichos",
            id: "dev.ichos.counter",
            ..PluginInfo::instrument()
        };
        type Params = NoParams;
        fn params(&self) -> Arc<NoParams> {
            Arc::new(NoParams)
        }
        fn prepare(&mut self, config: &ichos_core::ProcessConfig) -> bool {
            self.rate = config.sample_rate;
            true
        }
        fn process(
            &mut self,
            _: &mut Buffer<'_, '_>,
            ctx: &mut ProcessContext<'_>,
        ) -> ProcessStatus {
            self.blocks.fetch_add(1, Ordering::Relaxed);
            self.notes.fetch_add(ctx.events.len(), Ordering::Relaxed);
            ProcessStatus::Normal
        }
    }

    #[test]
    fn preview_runs_and_returns_the_plugin() {
        let plugin = Counter::default();
        let (notes, blocks) = (plugin.notes.clone(), plugin.blocks.clone());
        let mut session = Session::new(plugin);
        session.start_preview();
        assert!(matches!(session.state(), SessionState::Preview { .. }));
        assert_eq!(session.with_plugin(|_| ()), None, "busy while playing");
        session.events().send(EventKind::NoteOn {
            channel: 0,
            key: 60,
            velocity: 1.0,
            note_id: -1,
        });
        std::thread::sleep(Duration::from_millis(60));
        session.stop();
        assert!(blocks.load(Ordering::Relaxed) > 2);
        assert_eq!(notes.load(Ordering::Relaxed), 1);
        assert_eq!(session.with_plugin(|p| p.rate), Some(PREVIEW_SAMPLE_RATE));
        // and again
        session.start_preview();
        session.stop();
        assert!(session.with_plugin(|_| ()).is_some());
    }
}
