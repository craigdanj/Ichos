//! A convolution reverb that plays any impulse response (IR) file.
//!
//! Shows how to load files without touching the audio thread: the editor (or
//! a project being restored) asks a [`Loader`] for a file; its worker thread
//! reads, resamples and prepares it; `process` picks the result up without
//! blocking and crossfades to it; and the replaced IR goes back to the worker
//! thread to be freed. The file's path is saved with the project
//! ([`PluginState`]) and reloaded when the sample rate changes. The editor
//! shows the output's levels and spectrum, fed from the audio thread through a
//! [`LevelMeter`] and an [`audio_tap`].

use ichos::dsp::fx::{ConvolutionReverb, Impulse};
use ichos::dsp::monitor::{LevelMeter, MeterBallistics, Spectrum, TapReader, TapWriter, audio_tap};
use ichos::gui::{create_editor, level_meter, param_slider, spectrum, undo_buttons};
use ichos::prelude::*;
use ichos::{LoadReceiver, LoadStatus, Loader, PluginState, loader};
use std::path::PathBuf;
use std::sync::Mutex;
use std::sync::atomic::{AtomicU32, Ordering};

/// The longest reverb tail hosts are told to expect.
const MAX_TAIL_SECONDS: f64 = 20.0;
const BUILT_IN: &str = "Built-in room";

#[derive(Debug, Params)]
pub struct ConvolverParams {
    pub mix: FloatParam,
}

impl Default for ConvolverParams {
    fn default() -> Self {
        Self {
            mix: FloatParam::new("mix", "Mix", 0.3, FloatRange::Linear { min: 0.0, max: 1.0 }),
        }
    }
}

/// A 1.2 s stereo room: decaying, darkening noise with decorrelated sides,
/// so the plugin makes a sound before any file is loaded.
pub fn built_in_room(sample_rate: u32) -> Vec<Vec<f32>> {
    let sr = sample_rate as f32;
    let len = (1.2 * sr) as usize;
    let predelay = (0.012 * sr) as usize;
    (0..2u32)
        .map(|side| {
            let mut seed = 0x9E37_79B9u32.wrapping_mul(side + 1);
            let mut low = 0.0f32;
            (0..len)
                .map(|i| {
                    if i < predelay {
                        return 0.0;
                    }
                    seed ^= seed << 13;
                    seed ^= seed >> 17;
                    seed ^= seed << 5;
                    let noise = seed as f32 / u32::MAX as f32 * 2.0 - 1.0;
                    let t = (i - predelay) as f32 / sr;
                    // high frequencies die away faster than low ones
                    let brightness = (-t * 3.0).exp().max(0.08);
                    low += (noise - low) * brightness;
                    low * (-6.9 * t / 1.2).exp() // -60 dB at 1.2 s
                })
                .collect()
        })
        .collect()
}

/// What the editor, the saved state and the plugin share.
#[derive(Debug)]
pub struct Shared {
    loader: Loader<Impulse>,
    /// The loaded (or loading) file; `None` for the built-in room.
    path: Mutex<Option<PathBuf>>,
    /// The rate IRs are prepared at; 0 until the first `prepare`.
    sample_rate: AtomicU32,
}

impl Shared {
    /// Loads `path` (or the built-in room for `None`) on the loader's thread.
    pub fn request(&self, path: Option<PathBuf>) {
        *self.path.lock().unwrap_or_else(|e| e.into_inner()) = path.clone();
        let sr = self.sample_rate.load(Ordering::Acquire);
        if sr == 0 {
            return; // `prepare` loads it once the sample rate is known
        }
        match path {
            Some(path) => {
                let label = path.file_name().map_or_else(|| path.display().to_string(), |n| n.to_string_lossy().into_owned());
                self.loader.load(label, move || {
                    let ir = ichos::io::read_impulse_response(&path, sr).map_err(|e| e.to_string())?;
                    Impulse::new(&ir.channels, 2).map_err(|e| e.to_string())
                });
            }
            None => {
                self.loader.load(BUILT_IN, move || Impulse::new(&built_in_room(sr), 2).map_err(|e| e.to_string()));
            }
        }
    }

    pub fn path(&self) -> Option<PathBuf> {
        self.path.lock().unwrap_or_else(|e| e.into_inner()).clone()
    }

    pub fn status(&self) -> LoadStatus {
        self.loader.status()
    }
}

/// Saves the IR's path with the host's project.
struct SavedPath(Arc<Shared>);

impl PluginState for SavedPath {
    fn save(&self) -> Vec<u8> {
        self.0.path().map(|p| p.to_string_lossy().into_owned()).unwrap_or_default().into_bytes()
    }

    fn load(&self, data: &[u8]) -> bool {
        let Ok(text) = std::str::from_utf8(data) else {
            return false;
        };
        self.0.request((!text.is_empty()).then(|| PathBuf::from(text)));
        true
    }
}

#[derive(Debug)]
pub struct Convolver {
    params: Arc<ConvolverParams>,
    shared: Arc<Shared>,
    receiver: LoadReceiver<Impulse>,
    reverb: Option<ConvolutionReverb>,
    /// A loaded IR waiting for the previous crossfade to finish.
    pending: Option<Impulse>,
    /// Output levels and samples for the editor's meter and spectrum.
    meter: Arc<LevelMeter>,
    tap: TapWriter,
    /// The editor's end of the tap, until `editor` takes it.
    tap_reader: Option<TapReader>,
}

/// The editor's state.
struct View {
    params: Arc<ConvolverParams>,
    shared: Arc<Shared>,
    typed: String,
    meter: Arc<LevelMeter>,
    ballistics: MeterBallistics,
    tap: Option<TapReader>,
    spectrum: Spectrum,
}

impl Default for Convolver {
    fn default() -> Self {
        let (loader, receiver) = loader();
        let (tap, tap_reader) = audio_tap(2, 16_384);
        Self {
            params: Arc::new(ConvolverParams::default()),
            shared: Arc::new(Shared {
                loader,
                path: Mutex::new(None),
                sample_rate: AtomicU32::new(0),
            }),
            receiver,
            reverb: None,
            pending: None,
            meter: Arc::new(LevelMeter::new(2)),
            tap,
            tap_reader: Some(tap_reader),
        }
    }
}

impl Convolver {
    /// The state the editor and saved projects use.
    pub fn shared(&self) -> Arc<Shared> {
        self.shared.clone()
    }

    /// The saved-state handler (also returned by [`Plugin::state`]).
    pub fn saved_path(&self) -> Arc<dyn PluginState> {
        Arc::new(SavedPath(self.shared.clone()))
    }
}

impl Plugin for Convolver {
    const INFO: PluginInfo = PluginInfo {
        name: "Ichos Convolver",
        vendor: "Ichos",
        id: "dev.ichos.convolver",
        url: "https://github.com/ichos-audio/ichos",
        ..PluginInfo::effect()
    };
    type Params = ConvolverParams;

    fn params(&self) -> Arc<ConvolverParams> {
        self.params.clone()
    }

    fn prepare(&mut self, config: &ProcessConfig) -> bool {
        if config.output_channels != 2 {
            return false;
        }
        let sr = config.sample_rate.round() as u32;
        let changed = self.shared.sample_rate.swap(sr, Ordering::AcqRel) != sr;
        // start on the built-in room right away; the chosen file follows from the loader
        let room = Impulse::new(&built_in_room(sr), 2).expect("the built-in room is stereo");
        let mut reverb = ConvolutionReverb::new(room, sr as f32);
        let _ = reverb.set(self.params.mix.value());
        reverb.reset(); // start at the mix, not gliding to it
        self.reverb = Some(reverb);
        // anything still waiting was made for the old rate (or the room we just built)
        self.pending = None;
        let _ = self.receiver.try_recv();
        if changed || self.shared.path().is_some() {
            if let Some(path) = self.shared.path() {
                self.shared.request(Some(path));
            }
        }
        true
    }

    fn reset(&mut self) {
        if let Some(reverb) = &mut self.reverb {
            reverb.reset();
        }
    }

    fn process(&mut self, buffer: &mut Buffer<'_, '_>, _: &mut ProcessContext<'_>) -> ProcessStatus {
        let Some(reverb) = &mut self.reverb else {
            return ProcessStatus::Error("not prepared");
        };
        // pick up a newly loaded IR without blocking; it crossfades in
        if self.pending.is_none() {
            self.pending = self.receiver.try_recv();
        }
        if let Some(next) = self.pending.take() {
            if let Err(busy) = reverb.load(next) {
                self.pending = Some(busy); // the last change is still fading: next block
            }
        }
        if let Some(old) = reverb.take_retired() {
            self.receiver.retire(old); // freed on the loader's thread
        }
        let _ = reverb.set(self.params.mix.value());
        {
            let mut channels = buffer.channels_mut();
            if let (Some(left), Some(right)) = (channels.next(), channels.next()) {
                reverb.process(&mut [left, right]);
            }
        }
        let output = [buffer.channel(0), buffer.channel(1)];
        self.meter.write(&output);
        self.tap.write(&output);
        ProcessStatus::Normal
    }

    fn tail(&self) -> Tail {
        let sr = self.shared.sample_rate.load(Ordering::Acquire) as f64;
        Tail::Samples((MAX_TAIL_SECONDS * sr) as u32)
    }

    fn state(&mut self) -> Option<Arc<dyn PluginState>> {
        Some(self.saved_path())
    }

    fn editor(&mut self) -> Option<Box<dyn Editor>> {
        let view = View {
            params: self.params.clone(),
            shared: self.shared.clone(),
            typed: String::new(),
            meter: self.meter.clone(),
            ballistics: MeterBallistics::new(2),
            tap: self.tap_reader.take(),
            spectrum: Spectrum::new(4096, 48_000.0),
        };
        Some(create_editor((520, 330), view, |ui, v| {
            ui.horizontal(|ui| {
                ui.heading("Ichos Convolver");
                undo_buttons(ui, &*v.params);
            });
            param_slider(ui, &v.params.mix);
            ui.add_space(8.0);
            ui.label("Impulse response: type a path, or drop a WAV or FLAC file on this window.");
            ui.horizontal(|ui| {
                let field = ui.add(egui_text(&mut v.typed));
                let enter = field.lost_focus() && ui.input(|i| i.key_pressed(ichos::gui::egui::Key::Enter));
                if (ui.button("Load").clicked() || enter) && !v.typed.trim().is_empty() {
                    v.shared.request(Some(PathBuf::from(v.typed.trim())));
                }
                if ui.button(BUILT_IN).clicked() {
                    v.shared.request(None);
                }
            });
            let dropped = ui.input(|i| i.raw.dropped_files.first().map(|f| f.path().to_path_buf()).filter(|p| !p.as_os_str().is_empty()));
            if let Some(path) = dropped {
                v.typed = path.display().to_string();
                v.shared.request(Some(path));
            }
            let status = match v.shared.status() {
                LoadStatus::Idle => BUILT_IN.to_string(),
                LoadStatus::Loading(name) => format!("Loading {name}…"),
                LoadStatus::Ready(name) | LoadStatus::Loaded(name) => format!("Playing {name}"),
                LoadStatus::Failed { label, error } => format!("Couldn't load {label}: {error}"),
            };
            ui.label(status);
            ui.add_space(8.0);

            // output monitoring: levels and spectrum, read at the GUI's frame rate
            let sr = v.shared.sample_rate.load(Ordering::Acquire);
            if sr > 0 && v.spectrum.sample_rate() != sr as f32 {
                v.spectrum.set_sample_rate(sr as f32);
            }
            if let Some(tap) = &mut v.tap {
                let spectrum = &mut v.spectrum;
                tap.drain(|frame| spectrum.push((frame[0] + frame[1]) * 0.5));
            }
            let dt = ui.input(|i| i.unstable_dt);
            v.ballistics.update(&v.meter.take(), dt);
            ui.horizontal(|ui| {
                if level_meter(ui, v.ballistics.readings(), 120.0).clicked() {
                    v.ballistics.reset_clip();
                }
                let width = ui.available_width();
                spectrum(ui, &v.spectrum, ichos::gui::egui::vec2(width, 120.0));
            });
        }))
    }
}

fn egui_text(text: &mut String) -> ichos::gui::egui::TextEdit<'_> {
    ichos::gui::egui::TextEdit::singleline(text).desired_width(300.0).hint_text("/path/to/hall.wav")
}

ichos::clap::export_clap!(Convolver);
ichos::vst3::export_vst3!(Convolver);
ichos::lv2::export_lv2!(Convolver);
