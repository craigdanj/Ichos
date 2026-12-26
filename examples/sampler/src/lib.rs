//! A sampler: one audio file, played across the keyboard.
//!
//! Brings several Ichos pieces together, and makes a starting point for
//! sample-based instruments:
//!
//! - the editor's file picker ([`file_slot`]) or a file dropped on the window
//!   chooses a WAV or FLAC file;
//! - a [`Loader`] reads it on its own thread and resamples it to the host's
//!   rate, and `process` picks it up without blocking;
//! - [`Voices`] plays it per note, pitched from the root key, with an
//!   envelope per voice (and reports each note's end to CLAP hosts);
//! - the editor shows the waveform with the [`scope`] widget;
//! - the file's path is saved with the project ([`PluginState`]).
//!
//! Playback uses 4-point cubic (Catmull-Rom) interpolation, which keeps
//! pitched-down notes clean. A sample played far above its root aliases; a
//! production sampler would keep pre-filtered copies an octave apart.

use ichos::dsp::{Adsr, AdsrSettings, Smoother, db_to_gain};
use ichos::gui::{
    FileDialog, Keyboard, create_editor, egui, file_slot, param_slider, scope, undo_buttons,
};
use ichos::prelude::*;
use ichos::voices::{NoteState, Voice, VoiceConfig, VoiceInfo, Voices};
use ichos::{
    EventReceiver, EventSender, LoadReceiver, LoadStatus, Loader, PluginState, event_queue, loader,
};
use std::path::PathBuf;
use std::sync::Mutex;
use std::sync::atomic::{AtomicU32, Ordering};

const VOICES: usize = 32;
/// Voice pitches are updated this often (samples).
const CONTROL_RATE: usize = 32;
/// Points per channel in the editor's waveform overview.
const OVERVIEW_POINTS: usize = 600;
pub const BUILT_IN: &str = "Built-in bell";

#[derive(Debug, Params)]
pub struct SamplerParams {
    /// The key that plays the sample at its recorded pitch.
    pub root: IntParam,
    pub tune: FloatParam,
    pub attack: FloatParam,
    pub release: FloatParam,
    pub gain: FloatParam,
}

impl Default for SamplerParams {
    fn default() -> Self {
        let time = |id, name, default| {
            FloatParam::new(
                id,
                name,
                default,
                FloatRange::skewed_around(0.001, 5.0, 0.3),
            )
            .with_unit(" s")
            .with_decimals(3)
        };
        Self {
            root: IntParam::new("root", "Root key", 60, 0..=127),
            tune: FloatParam::new(
                "tune",
                "Tune",
                0.0,
                FloatRange::Linear {
                    min: -24.0,
                    max: 24.0,
                },
            )
            .with_unit(" st")
            .with_decimals(2),
            attack: time("attack", "Attack", 0.002),
            release: time("release", "Release", 0.3),
            gain: FloatParam::new(
                "gain",
                "Gain",
                -6.0,
                FloatRange::Linear {
                    min: -60.0,
                    max: 6.0,
                },
            )
            .with_unit(" dB"),
        }
    }
}

/// Samples of silence kept before and after the audio, so interpolation
/// never reads outside it.
const PAD_BEFORE: usize = 1;
const PAD_AFTER: usize = 3;

/// A stereo sample at the host's rate, ready to play.
#[derive(Debug, Clone)]
pub struct Sample {
    left: Vec<f32>,
    right: Vec<f32>,
    frames: usize,
}

impl Sample {
    /// From one channel (played on both sides) or two (others are ignored).
    pub fn new(channels: &[Vec<f32>]) -> Result<Self, String> {
        let left = channels
            .first()
            .filter(|c| !c.is_empty())
            .ok_or("the file has no audio")?;
        let right = channels.get(1).unwrap_or(left);
        let padded = |c: &[f32]| {
            let mut v = vec![0.0; PAD_BEFORE];
            v.extend_from_slice(c);
            v.resize(PAD_BEFORE + left.len() + PAD_AFTER, 0.0);
            v
        };
        Ok(Self {
            left: padded(left),
            right: padded(right),
            frames: left.len(),
        })
    }

    /// Length in frames.
    pub fn frames(&self) -> usize {
        self.frames
    }

    /// The stereo frame at fractional position `pos` (`0..frames`).
    #[inline]
    fn frame(&self, pos: f64) -> (f32, f32) {
        let i = pos as usize; // pos >= 0
        let t = (pos - i as f64) as f32;
        let at = i + PAD_BEFORE - 1;
        (
            catmull_rom(&self.left[at..at + 4], t),
            catmull_rom(&self.right[at..at + 4], t),
        )
    }
}

/// 4-point, 3rd-order Hermite interpolation between `x[1]` and `x[2]`.
#[inline]
fn catmull_rom(x: &[f32], t: f32) -> f32 {
    let (xm1, x0, x1, x2) = (x[0], x[1], x[2], x[3]);
    let c1 = 0.5 * (x1 - xm1);
    let c2 = xm1 - 2.5 * x0 + 2.0 * x1 - 0.5 * x2;
    let c3 = 0.5 * (x2 - xm1) + 1.5 * (x0 - x1);
    ((c3 * t + c2) * t + c1) * t + x0
}

/// A 2 s bell at middle C (key 60), so the sampler plays before any file loads:
/// inharmonic partials, the higher ones dying away faster.
pub fn built_in_bell(sample_rate: u32) -> Vec<Vec<f32>> {
    let sr = sample_rate as f32;
    let root = 261.625_58f32;
    let partials = [
        (1.0f32, 1.0f32, 1.6f32),
        (2.0, 0.5, 1.0),
        (2.76, 0.35, 0.6),
        (5.4, 0.2, 0.3),
        (8.93, 0.1, 0.15),
    ];
    let len = (2.0 * sr) as usize;
    let mono = (0..len)
        .map(|i| {
            let t = i as f32 / sr;
            let attack = (t / 0.002).min(1.0);
            let sum: f32 = partials
                .iter()
                .map(|&(ratio, amp, decay)| {
                    amp * (std::f32::consts::TAU * root * ratio * t).sin()
                        * (-t / decay * 2.0).exp()
                })
                .sum();
            sum * attack * 0.45
        })
        .collect();
    vec![mono]
}

/// A small picture of the sample: per channel, the loudest sample (sign
/// kept) in each of `points` stretches.
pub fn overview(channels: &[Vec<f32>], points: usize) -> Vec<Vec<f32>> {
    channels
        .iter()
        .take(2)
        .map(|c| {
            let per = c.len().div_ceil(points.max(1)).max(1);
            c.chunks(per)
                .map(|chunk| {
                    chunk
                        .iter()
                        .copied()
                        .fold(0.0f32, |a, s| if s.abs() > a.abs() { s } else { a })
                })
                .collect()
        })
        .collect()
}

/// What the editor, the saved state and the plugin share.
#[derive(Debug)]
pub struct Shared {
    loader: Loader<Sample>,
    /// The loaded (or loading) file; `None` for the built-in bell.
    path: Mutex<Option<PathBuf>>,
    /// The rate samples are prepared at; 0 until the first `prepare`.
    sample_rate: AtomicU32,
    /// The waveform the editor shows, set by the loader's thread.
    overview: Arc<Mutex<Arc<Vec<Vec<f32>>>>>,
}

impl Shared {
    /// Loads `path` (or the built-in bell for `None`) on the loader's thread.
    pub fn request(&self, path: Option<PathBuf>) {
        *self.path.lock().unwrap_or_else(|e| e.into_inner()) = path.clone();
        let sr = self.sample_rate.load(Ordering::Acquire);
        if sr == 0 {
            return; // `prepare` loads it once the sample rate is known
        }
        let overview = self.overview.clone();
        let label = path.as_ref().map_or_else(
            || BUILT_IN.to_string(),
            |p| {
                p.file_name().map_or_else(
                    || p.display().to_string(),
                    |n| n.to_string_lossy().into_owned(),
                )
            },
        );
        self.loader.load(label, move || {
            let channels = match &path {
                Some(path) => {
                    ichos::io::read_file(path)
                        .map_err(|e| e.to_string())?
                        .resampled(sr)
                        .channels
                }
                None => built_in_bell(sr),
            };
            let sample = Sample::new(&channels)?;
            *overview.lock().unwrap_or_else(|e| e.into_inner()) =
                Arc::new(self::overview(&channels, OVERVIEW_POINTS));
            Ok(sample)
        });
    }

    pub fn path(&self) -> Option<PathBuf> {
        self.path.lock().unwrap_or_else(|e| e.into_inner()).clone()
    }

    pub fn status(&self) -> LoadStatus {
        self.loader.status()
    }

    /// The waveform of the last sample loaded.
    pub fn overview(&self) -> Arc<Vec<Vec<f32>>> {
        self.overview
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
    }
}

/// Saves the sample's path with the host's project.
struct SavedPath(Arc<Shared>);

impl PluginState for SavedPath {
    fn save(&self) -> Vec<u8> {
        self.0
            .path()
            .map(|p| p.to_string_lossy().into_owned())
            .unwrap_or_default()
            .into_bytes()
    }

    fn load(&self, data: &[u8]) -> bool {
        let Ok(text) = std::str::from_utf8(data) else {
            return false;
        };
        self.0
            .request((!text.is_empty()).then(|| PathBuf::from(text)));
        true
    }
}

/// One playing note: a position in the sample and an envelope.
#[derive(Debug, Clone)]
struct SamplerVoice {
    pos: f64,
    /// Sample frames per output frame.
    step: f64,
    velocity: f32,
    env: Adsr,
    /// Reached the end of the sample.
    ended: bool,
}

impl SamplerVoice {
    fn new() -> Self {
        Self {
            pos: 0.0,
            step: 1.0,
            velocity: 0.0,
            env: Adsr::new(48_000.0),
            ended: true,
        }
    }
}

impl Voice for SamplerVoice {
    fn start(&mut self, note: &NoteState) {
        self.pos = 0.0;
        self.ended = false;
        self.velocity = note.velocity;
        self.env.note_on();
    }

    fn release(&mut self, _: &NoteState) {
        self.env.note_off();
    }

    fn is_active(&self) -> bool {
        !self.ended && self.env.is_active()
    }

    fn reset(&mut self) {
        self.env.reset();
        self.ended = true;
    }
}

#[derive(Debug)]
pub struct Sampler {
    params: Arc<SamplerParams>,
    shared: Arc<Shared>,
    receiver: LoadReceiver<Sample>,
    sample: Option<Sample>,
    /// A loaded sample waiting for the playing notes to fade out.
    pending: Option<Sample>,
    voices: Voices<SamplerVoice>,
    gain: Smoother,
    /// Start the next block at the gain rather than gliding to it.
    snap: bool,
    /// Notes from the on-screen keyboard (see the poly-synth example).
    keyboard_tx: Arc<Mutex<EventSender>>,
    keyboard_rx: EventReceiver,
}

impl Default for Sampler {
    fn default() -> Self {
        let (loader, receiver) = loader();
        let (tx, rx) = event_queue(256);
        Self {
            params: Arc::new(SamplerParams::default()),
            shared: Arc::new(Shared {
                loader,
                path: Mutex::new(None),
                sample_rate: AtomicU32::new(0),
                overview: Arc::default(),
            }),
            receiver,
            sample: None,
            pending: None,
            voices: Voices::new(
                VoiceConfig {
                    polyphony: VOICES,
                    control_frames: CONTROL_RATE,
                    ..VoiceConfig::default()
                },
                48_000.0,
                |_| SamplerVoice::new(),
            ),
            gain: Smoother::new(20.0),
            snap: true,
            keyboard_tx: Arc::new(Mutex::new(tx)),
            keyboard_rx: rx,
        }
    }
}

impl Sampler {
    /// The state the editor and saved projects use.
    pub fn shared(&self) -> Arc<Shared> {
        self.shared.clone()
    }

    /// The saved-state handler (also returned by [`Plugin::state`]).
    pub fn saved_path(&self) -> Arc<dyn PluginState> {
        Arc::new(SavedPath(self.shared.clone()))
    }

    /// Plays `next` from now on, handing the old sample to the loader's
    /// thread to be freed.
    fn swap_in(&mut self, next: Sample) {
        if let Some(old) = self.sample.replace(next) {
            self.receiver.retire(old);
        }
    }
}

impl Plugin for Sampler {
    const INFO: PluginInfo = PluginInfo {
        name: "Ichos Sampler",
        vendor: "Ichos",
        id: "dev.ichos.sampler",
        url: "https://github.com/ichos-audio/ichos",
        version: env!("CARGO_PKG_VERSION"),
        note_expressions: true,
        ..PluginInfo::instrument()
    };
    type Params = SamplerParams;

    fn params(&self) -> Arc<SamplerParams> {
        self.params.clone()
    }

    fn prepare(&mut self, config: &ProcessConfig) -> bool {
        if !(1..=2).contains(&config.output_channels) {
            return false;
        }
        let sr = config.sample_rate.round() as u32;
        self.shared.sample_rate.store(sr, Ordering::Release);
        self.voices.set_sample_rate(config.sample_rate);
        for v in self.voices.voices_mut() {
            v.env.set_sample_rate(config.sample_rate);
        }
        self.gain.set_sample_rate(config.sample_rate);
        // play the bell right away; the chosen file follows from the loader
        let bell = built_in_bell(sr);
        *self
            .shared
            .overview
            .lock()
            .unwrap_or_else(|e| e.into_inner()) = Arc::new(overview(&bell, OVERVIEW_POINTS));
        self.sample = Some(Sample::new(&bell).expect("the bell has audio"));
        // anything still waiting was made for the old rate
        self.pending = None;
        let _ = self.receiver.try_recv();
        if let Some(path) = self.shared.path() {
            self.shared.request(Some(path));
        }
        true
    }

    fn reset(&mut self) {
        self.voices.reset();
        self.snap = true;
    }

    fn process(
        &mut self,
        buffer: &mut Buffer<'_, '_>,
        context: &mut ProcessContext<'_>,
    ) -> ProcessStatus {
        while let Some(event) = self.keyboard_rx.try_recv() {
            self.voices.handle(&event);
        }
        // a newly loaded sample: swap now if nothing plays, else fade this block out first
        if self.pending.is_none() {
            self.pending = self.receiver.try_recv();
        }
        if !self.voices.is_active() {
            if let Some(next) = self.pending.take() {
                self.swap_in(next);
            }
        }
        let Some(sample) = &self.sample else {
            return ProcessStatus::Error("not prepared");
        };

        let p = &*self.params;
        let settings = AdsrSettings {
            attack: p.attack.value(),
            decay: 0.0,
            sustain: 1.0,
            release: p.release.value(),
        };
        for v in self.voices.voices_mut() {
            v.env.set(settings);
        }
        let target = db_to_gain(p.gain.value());
        if std::mem::take(&mut self.snap) {
            self.gain.reset(target);
        }
        self.gain.set_target(target);
        // played at the root key, a note reads the sample at its own rate
        let offset = p.tune.value() - p.root.value() as f32;

        let frames = buffer.frames();
        let stereo = buffer.channel_count() > 1;
        let mut channels = buffer.channels_mut();
        let (Some(left), right) = (channels.next(), channels.next()) else {
            return ProcessStatus::Error("no output");
        };
        let left = &mut left[..frames];
        left.fill(0.0);
        let mut scratch = [0.0f32; 0];
        let right = match right {
            Some(r) => &mut r[..frames],
            None => &mut scratch[..],
        };
        right.fill(0.0);

        self.voices
            .process(context.events, frames, |voices, range| {
                for (v, note) in voices.active_mut() {
                    v.step = f64::from(((note.pitch() + offset) / 12.0).exp2());
                    for i in range.clone() {
                        let (l, r) = sample.frame(v.pos);
                        let level = v.env.next_sample() * v.velocity;
                        left[i] += l * level;
                        if stereo {
                            right[i] += r * level;
                        } else {
                            left[i] += r * level; // mono out: both sides
                        }
                        v.pos += v.step;
                        if v.pos >= sample.frames() as f64 {
                            v.ended = true;
                            break;
                        }
                    }
                }
            });

        let fading = self.pending.is_some();
        let fade_step = 1.0 / frames.max(1) as f32;
        for i in 0..frames {
            let mut g = self.gain.next_sample();
            if !stereo {
                g *= 0.5;
            }
            if fading {
                g *= 1.0 - (i + 1) as f32 * fade_step;
            }
            left[i] *= g;
            if stereo {
                right[i] *= g;
            }
        }
        if let Some(next) = self.pending.take() {
            // faded to silence: stop the old notes (telling the host) and play the new sample
            self.voices.stop_all();
            self.swap_in(next);
        }
        // so hosts that track notes (CLAP) know which have finished
        self.voices
            .take_note_ends(context.output_events, frames.saturating_sub(1) as u32);

        if self.voices.is_active() {
            ProcessStatus::Normal
        } else {
            ProcessStatus::Sleep
        }
    }

    fn state(&mut self) -> Option<Arc<dyn PluginState>> {
        Some(self.saved_path())
    }

    fn voice_info(&self) -> Option<VoiceInfo> {
        Some(self.voices.info())
    }

    fn editor(&mut self) -> Option<Box<dyn Editor>> {
        let view = View {
            params: self.params.clone(),
            shared: self.shared.clone(),
            dialog: FileDialog::new("Load sample")
                .filter("Audio", &["wav", "aif", "aiff", "flac", "mp3"]),
            keyboard_tx: self.keyboard_tx.clone(),
            keyboard: Keyboard::default(),
        };
        Some(create_editor((560, 440), view, |ui, v| {
            ui.horizontal(|ui| {
                ui.heading(Self::INFO.name);
                undo_buttons(ui, &*v.params);
            });
            ui.add_space(4.0);
            ui.label("Sample (or drop a WAV or FLAC file on this window):");
            if v.dialog.current_directory().is_none() {
                if let Some(folder) = v.shared.path().as_deref().and_then(|p| p.parent()) {
                    v.dialog.set_directory(folder);
                }
            }
            ui.horizontal(|ui| {
                // the dialog runs alongside the editor; the file loads on the worker thread
                if let Some(path) = file_slot(ui, &mut v.dialog, &v.shared.status(), BUILT_IN) {
                    v.shared.request(Some(path));
                }
                if ui.button(BUILT_IN).clicked() {
                    v.shared.request(None);
                }
            });
            if matches!(
                v.shared.status(),
                LoadStatus::Loading(_) | LoadStatus::Ready(_)
            ) {
                ui.ctx()
                    .request_repaint_after(std::time::Duration::from_millis(50));
            }
            ui.add_space(4.0);
            scope(
                ui,
                &v.shared.overview(),
                egui::vec2(ui.available_width(), 110.0),
            );
            ui.add_space(8.0);
            ui.horizontal(|ui| {
                ui.vertical(|ui| {
                    param_slider(ui, &v.params.root);
                    param_slider(ui, &v.params.tune);
                    param_slider(ui, &v.params.gain);
                });
                ui.separator();
                ui.vertical(|ui| {
                    param_slider(ui, &v.params.attack);
                    param_slider(ui, &v.params.release);
                });
            });
            ui.add_space(6.0);
            ui.label("Play with the mouse, a MIDI keyboard, or A–L on your keyboard (Z / X change octave).");
            if let Ok(mut tx) = v.keyboard_tx.lock() {
                v.keyboard.show(ui, &mut tx);
            }
        }))
    }
}

struct View {
    params: Arc<SamplerParams>,
    shared: Arc<Shared>,
    dialog: FileDialog,
    keyboard_tx: Arc<Mutex<EventSender>>,
    keyboard: Keyboard,
}

ichos::clap::export_clap!(Sampler);
ichos::vst3::export_vst3!(Sampler);
ichos::lv2::export_lv2!(Sampler);
