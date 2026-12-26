//! A 16-voice subtractive synth: oscillator → low-pass filter → amp envelope.
//!
//! Shows the pieces most Ichos plugins use: parameters, smoothing,
//! sample-accurate events, voice management (`ichos::voices`), factory and
//! user presets, undo and redo, and an egui editor with an on-screen keyboard.

use ichos::cpu::Profile;
use ichos::dsp::monitor::{Scope, TapReader, TapWriter, audio_tap};
use ichos::dsp::{Adsr, AdsrSettings, FilterMode, Oscillator, Smoother, Svf, Waveform, db_to_gain};
use ichos::gui::{
    Keyboard, PresetBar, cpu_meter, create_editor, mod_matrix, mpe_menu, param_choice,
    param_slider, profile_view, scope, undo_buttons,
};
use ichos::modulation::{EnvelopeSettings, Lfo, LfoRate, LfoSettings, LfoTrigger, ModEnvelope};
use ichos::modulation::{ModMatrix, ModRoute, ModSource, ModSources};
use ichos::prelude::*;
use ichos::tempo::LfoShape;
use ichos::voices::{NoteState, Voice, VoiceConfig, VoiceInfo, Voices};
use ichos::{EventReceiver, EventSender, event_queue};
use ichos::{PluginState, Preset, PresetLibrary};
use std::sync::Mutex;

const VOICES: usize = 16;
/// Filter coefficients are recalculated this often (samples).
const CONTROL_RATE: usize = 32;
const PITCH_BEND_SEMITONES: f32 = 2.0;
/// The matrix sources this synth adds: a per-voice LFO and mod envelope.
const LFO: ModSource = ModSource::custom(0);
const MOD_ENV: ModSource = ModSource::custom(1);

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Wave {
    Sine,
    Triangle,
    Saw,
    Square,
}

impl ParamEnum for Wave {
    const NAMES: &'static [&'static str] = &["Sine", "Triangle", "Saw", "Square"];
    fn from_index(index: usize) -> Self {
        [Wave::Sine, Wave::Triangle, Wave::Saw, Wave::Square][index]
    }
    fn index(self) -> usize {
        self as usize
    }
}

impl From<Wave> for Waveform {
    fn from(wave: Wave) -> Self {
        match wave {
            Wave::Sine => Waveform::Sine,
            Wave::Triangle => Waveform::Triangle,
            Wave::Saw => Waveform::Saw,
            Wave::Square => Waveform::Square,
        }
    }
}

#[derive(Debug, Params)]
pub struct SynthParams {
    pub wave: EnumParam<Wave>,
    pub cutoff: FloatParam,
    pub resonance: FloatParam,
    pub attack: FloatParam,
    pub decay: FloatParam,
    pub sustain: FloatParam,
    pub release: FloatParam,
    pub gain: FloatParam,
    pub lfo_rate: FloatParam,
    pub lfo_shape: EnumParam<LfoShape>,
    pub mod_attack: FloatParam,
    pub mod_decay: FloatParam,
    pub mod_sustain: FloatParam,
    pub mod_release: FloatParam,
}

impl Default for SynthParams {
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
            wave: EnumParam::new("wave", "Wave", Wave::Saw),
            cutoff: FloatParam::new(
                "cutoff",
                "Cutoff",
                2_000.0,
                FloatRange::skewed_around(20.0, 20_000.0, 1_000.0),
            )
            .with_unit(" Hz")
            .with_decimals(0)
            .with_poly_modulation(),
            resonance: FloatParam::new(
                "resonance",
                "Resonance",
                0.9,
                FloatRange::Linear {
                    min: 0.5,
                    max: 12.0,
                },
            )
            .with_poly_modulation(),
            attack: time("attack", "Attack", 0.005),
            decay: time("decay", "Decay", 0.25),
            sustain: FloatParam::new(
                "sustain",
                "Sustain",
                0.7,
                FloatRange::Linear { min: 0.0, max: 1.0 },
            ),
            release: time("release", "Release", 0.4),
            gain: FloatParam::new(
                "gain",
                "Gain",
                -12.0,
                FloatRange::Linear {
                    min: -60.0,
                    max: 6.0,
                },
            )
            .with_unit(" dB"),
            lfo_rate: FloatParam::new(
                "lfo_rate",
                "LFO Rate",
                4.0,
                FloatRange::skewed_around(0.05, 30.0, 3.0),
            )
            .with_unit(" Hz")
            .with_decimals(2),
            lfo_shape: EnumParam::new("lfo_shape", "LFO Shape", LfoShape::Sine),
            mod_attack: time("mod_attack", "Mod Attack", 0.005),
            mod_decay: time("mod_decay", "Mod Decay", 0.4),
            mod_sustain: FloatParam::new(
                "mod_sustain",
                "Mod Sustain",
                0.0,
                FloatRange::Linear { min: 0.0, max: 1.0 },
            ),
            mod_release: time("mod_release", "Mod Release", 0.4),
        }
    }
}

/// Presets that ship with the plugin, embedded at compile time.
const FACTORY_PRESETS: [&str; 3] = [
    include_str!("../presets/bright-lead.ichospreset"),
    include_str!("../presets/soft-pad.ichospreset"),
    include_str!("../presets/square-pluck.ichospreset"),
];

/// The factory presets, parsed.
pub fn factory_presets() -> Vec<Preset> {
    FACTORY_PRESETS
        .iter()
        .map(|text| Preset::parse(text).expect("factory presets are valid"))
        .collect()
}

/// One voice: oscillator → filter → amp envelope. Which note it plays is
/// `ichos::voices::Voices`' business.
#[derive(Debug, Clone)]
struct SynthVoice {
    velocity: f32,
    osc: Oscillator,
    filter: Svf,
    env: Adsr,
    /// Matrix sources: restarted with each note.
    lfo: Lfo,
    mod_env: ModEnvelope,
}

impl SynthVoice {
    fn new() -> Self {
        Self {
            velocity: 0.0,
            osc: Oscillator::default(),
            filter: Svf::new(FilterMode::LowPass),
            env: Adsr::new(48_000.0),
            lfo: Lfo::new(48_000.0),
            mod_env: ModEnvelope::new(48_000.0),
        }
    }
}

impl Voice for SynthVoice {
    fn start(&mut self, note: &NoteState) {
        if !self.env.is_active() {
            self.osc.reset(0.0);
            self.filter.reset();
        }
        self.velocity = note.velocity;
        self.env.note_on();
        self.lfo.trigger();
        self.mod_env.note_on();
    }

    fn release(&mut self, _: &NoteState) {
        self.env.note_off();
        self.mod_env.note_off();
    }

    fn is_active(&self) -> bool {
        self.env.is_active()
    }

    fn reset(&mut self) {
        self.env.reset();
        self.filter.reset();
    }
}

#[derive(Debug)]
pub struct PolySynth {
    params: Arc<SynthParams>,
    voices: Voices<SynthVoice>,
    sample_rate: f64,
    gain: Smoother,
    cutoff: Smoother,
    /// Notes from the on-screen keyboard. The GUI end is shared because hosts
    /// may close and reopen the editor; only the GUI thread ever locks it.
    keyboard_tx: Arc<Mutex<EventSender>>,
    keyboard_rx: EventReceiver,
    /// Set by `reset`: start the next block at the parameter values rather
    /// than gliding (hosts often set parameters just before playback).
    snap: bool,
    /// The output, for the editor's oscilloscope.
    tap: TapWriter,
    tap_reader: Option<TapReader>,
    /// Velocity, key, pressure, the mod wheel and so on routed to the
    /// filter per voice; saved with the project.
    matrix: Arc<ModMatrix>,
    mod_wheel: f32,
    /// Where `process` spends its time, for the editor's Performance view.
    profile: Arc<Profile>,
}

/// [`PolySynth::profile`]'s sections.
const VOICES_SECTION: usize = 0;
const OUTPUT_SECTION: usize = 1;

impl Default for PolySynth {
    fn default() -> Self {
        let (tx, rx) = event_queue(256);
        let (tap, tap_reader) = audio_tap(1, 8192);
        Self {
            params: Arc::new(SynthParams::default()),
            voices: Voices::new(
                VoiceConfig {
                    polyphony: VOICES,
                    pitch_bend_range: PITCH_BEND_SEMITONES,
                    control_frames: CONTROL_RATE,
                    ..VoiceConfig::default()
                },
                48_000.0,
                |_| SynthVoice::new(),
            ),
            sample_rate: 48_000.0,
            gain: Smoother::new(20.0),
            cutoff: Smoother::new(10.0),
            keyboard_tx: Arc::new(Mutex::new(tx)),
            keyboard_rx: rx,
            snap: true,
            tap,
            tap_reader: Some(tap_reader),
            matrix: {
                // aftertouch opens the filter (silent until pressure arrives)
                let m = ModMatrix::new();
                m.add(ModRoute::new(
                    ModSource::PRESSURE,
                    SynthParams::default().cutoff.hash(),
                    0.3,
                ));
                Arc::new(m)
            },
            mod_wheel: 0.0,
            profile: Arc::new(Profile::new(&["Voices", "Mix & output"])),
        }
    }
}

impl PolySynth {
    /// Where `process` spends its time.
    pub fn profile(&self) -> &Arc<Profile> {
        &self.profile
    }

    /// Reads parameters once per block and pushes them into every voice.
    fn apply_block_params(&mut self) {
        let p = &self.params;
        let settings = AdsrSettings {
            attack: p.attack.value(),
            decay: p.decay.value(),
            sustain: p.sustain.value(),
            release: p.release.value(),
        };
        let wave = Waveform::from(p.wave.value());
        let lfo = LfoSettings {
            rate: LfoRate::Hz(p.lfo_rate.value()),
            shape: p.lfo_shape.value(),
            trigger: LfoTrigger::Retrigger,
            // rounds the square and S&H steps so they don't click the filter
            smoothing: 0.002,
            ..LfoSettings::default()
        };
        let mod_env = EnvelopeSettings {
            attack: p.mod_attack.value(),
            decay: p.mod_decay.value(),
            sustain: p.mod_sustain.value(),
            release: p.mod_release.value(),
            ..EnvelopeSettings::default()
        };
        for v in self.voices.voices_mut() {
            v.env.set(settings);
            v.osc.waveform = wave;
            v.lfo.set(lfo);
            v.mod_env.set(mod_env);
        }
        if std::mem::take(&mut self.snap) {
            self.gain.reset(db_to_gain(p.gain.value()));
            self.cutoff.reset(p.cutoff.value());
        }
        self.gain.set_target(db_to_gain(p.gain.value()));
        self.cutoff.set_target(p.cutoff.value());
    }
}

impl Plugin for PolySynth {
    const INFO: PluginInfo = PluginInfo {
        name: "Ichos Poly Synth",
        vendor: "Ichos",
        id: "dev.ichos.poly-synth",
        version: env!("CARGO_PKG_VERSION"),
        note_expressions: true,
        ..PluginInfo::instrument()
    };
    type Params = SynthParams;

    fn params(&self) -> Arc<SynthParams> {
        self.params.clone()
    }

    fn factory_presets() -> Vec<Preset> {
        factory_presets()
    }

    fn state(&mut self) -> Option<Arc<dyn PluginState>> {
        Some(self.matrix.clone())
    }

    fn prepare(&mut self, config: &ProcessConfig) -> bool {
        self.sample_rate = config.sample_rate;
        self.voices.set_sample_rate(self.sample_rate);
        for v in self.voices.voices_mut() {
            v.env.set_sample_rate(self.sample_rate);
            v.lfo.set_sample_rate(self.sample_rate);
            v.mod_env.set_sample_rate(self.sample_rate);
        }
        self.gain.set_sample_rate(config.sample_rate);
        self.cutoff.set_sample_rate(config.sample_rate);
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
        self.apply_block_params();
        // the mod wheel, once per block, for the matrix
        for e in context.events {
            if let EventKind::ControlChange { cc: 1, value, .. } = e.kind {
                self.mod_wheel = value;
            }
        }
        let routes = self.matrix.routes();
        let mod_wheel = self.mod_wheel;

        let resonance = self.params.resonance.value();
        let sample_rate = self.sample_rate;
        let frames = buffer.frames();
        let out = &mut buffer.channel_mut(0)[..frames];
        out.fill(0.0);
        let cutoff = &mut self.cutoff;
        let params = &*self.params;
        let voices_timer = self.profile.section(VOICES_SECTION);
        // Voices plays the notes and splits the block at each event and
        // every CONTROL_RATE frames; filters and pitches update per chunk.
        self.voices
            .process(context.events, frames, |voices, range| {
                let cutoff_now = cutoff.current();
                for _ in range.clone() {
                    cutoff.next_sample();
                }
                for (v, note) in voices.active_mut() {
                    v.osc.set_frequency(note.frequency(), sample_rate);
                    // each note's own cutoff and resonance: the matrix plus
                    // CLAP polyphonic modulation
                    let mut sources = ModSources::from_note(note);
                    sources.set(ModSource::MOD_WHEEL, mod_wheel);
                    sources.set(LFO, v.lfo.next_block(range.len()));
                    sources.set(MOD_ENV, v.mod_env.next_block(range.len()));
                    let mods = routes.apply(&sources);
                    let note_cutoff = mods.modulate_note(note, &params.cutoff, cutoff_now);
                    let note_resonance = mods.modulate_note(note, &params.resonance, resonance);
                    v.filter.set(note_cutoff, note_resonance, sample_rate);
                    for sample in &mut out[range.clone()] {
                        let level = v.env.next_sample() * v.velocity;
                        *sample += v.filter.process(v.osc.next_sample()) * level;
                    }
                }
            });
        drop(voices_timer);
        let _output_timer = self.profile.section(OUTPUT_SECTION);
        for sample in out.iter_mut() {
            *sample *= self.gain.next_sample();
        }
        // so hosts that track notes (CLAP) know which have finished
        self.voices
            .take_note_ends(context.output_events, frames.saturating_sub(1) as u32);
        buffer.copy_to_all(0);
        self.tap.write(&[buffer.channel(0)]);

        if self.voices.is_active() {
            ProcessStatus::Normal
        } else {
            ProcessStatus::Sleep
        }
    }

    fn voice_info(&self) -> Option<VoiceInfo> {
        Some(self.voices.info())
    }

    fn editor(&mut self) -> Option<Box<dyn Editor>> {
        let state = (
            self.params.clone(),
            self.keyboard_tx.clone(),
            Keyboard::default(),
            PresetBar::new(PresetLibrary::new(&Self::INFO, Self::factory_presets())),
            self.tap_reader.take(),
            Scope::new(1, 600),
            self.matrix.clone(),
            self.profile.clone(),
        );
        Some(create_editor(
            (560, 420),
            state,
            |ui, (params, keyboard_tx, keyboard, presets, tap, wave, matrix, profile)| {
                ui.horizontal(|ui| {
                    ui.heading(Self::INFO.name);
                    undo_buttons(ui, &**params);
                    ui.with_layout(
                        ichos::gui::egui::Layout::right_to_left(ichos::gui::egui::Align::Center),
                        |ui| {
                            cpu_meter(ui);
                            mpe_menu(ui);
                        },
                    );
                });
                presets.show(ui, &**params, None);
                ui.add_space(8.0);
                ui.horizontal(|ui| {
                    ui.vertical(|ui| {
                        ui.label("Oscillator & filter");
                        param_choice(ui, &params.wave);
                        param_slider(ui, &params.cutoff);
                        param_slider(ui, &params.resonance);
                        param_slider(ui, &params.gain);
                    });
                    ui.separator();
                    ui.vertical(|ui| {
                        ui.label("Envelope");
                        param_slider(ui, &params.attack);
                        param_slider(ui, &params.decay);
                        param_slider(ui, &params.sustain);
                        param_slider(ui, &params.release);
                    });
                });
                ui.collapsing("Modulation", |ui| {
                    ui.horizontal(|ui| {
                        ui.vertical(|ui| {
                            ui.label("LFO (per note)");
                            param_slider(ui, &params.lfo_rate);
                            param_choice(ui, &params.lfo_shape);
                        });
                        ui.separator();
                        ui.vertical(|ui| {
                            ui.label("Mod envelope");
                            param_slider(ui, &params.mod_attack);
                            param_slider(ui, &params.mod_decay);
                            param_slider(ui, &params.mod_sustain);
                            param_slider(ui, &params.mod_release);
                        });
                    });
                    let sources: Vec<(ModSource, &str)> = ModSource::BUILT_IN
                        .into_iter()
                        .chain([(LFO, "LFO"), (MOD_ENV, "Mod env")])
                        .collect();
                    mod_matrix(ui, matrix, &sources, &[&params.cutoff, &params.resonance]);
                });
                ui.collapsing("Performance", |ui| profile_view(ui, profile));
                if let Some(tap) = tap {
                    tap.drain(|frame| wave.push(frame));
                }
                ui.add_space(6.0);
                scope(
                    ui,
                    &wave.window(),
                    ichos::gui::egui::vec2(ui.available_width(), 70.0),
                );
                ui.add_space(6.0);
                ui.label("Play with the mouse, a MIDI keyboard, or A–L on your keyboard (Z / X change octave).");
                if let Ok(mut tx) = keyboard_tx.lock() {
                    keyboard.show(ui, &mut tx);
                }
            },
        ))
    }
}

ichos::clap::export_clap!(PolySynth);
ichos::vst3::export_vst3!(PolySynth);
ichos::lv2::export_lv2!(PolySynth);
