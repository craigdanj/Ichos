//! __DISPLAY__: a polyphonic synth. Each voice is an oscillator through a
//! resonant filter, shaped by an envelope; `Voices` decides which voice plays
//! which note, and handles the sustain pedal, pitch bend and MPE for you.

mod editor;

use ichos::Preset;
use ichos::dsp::{Adsr, AdsrSettings, FilterMode, Oscillator, Smoother, Svf, Waveform};
use ichos::prelude::*;
use ichos::voices::{NoteState, Voice, VoiceConfig, VoiceInfo, Voices};

/// The oscillator's shape.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Wave {
    Saw,
    Square,
    Triangle,
    Sine,
}

impl ParamEnum for Wave {
    const NAMES: &'static [&'static str] = &["Saw", "Square", "Triangle", "Sine"];
    fn from_index(index: usize) -> Self {
        [Self::Saw, Self::Square, Self::Triangle, Self::Sine][index]
    }
    fn index(self) -> usize {
        self as usize
    }
}

impl Wave {
    fn waveform(self) -> Waveform {
        match self {
            Self::Saw => Waveform::Saw,
            Self::Square => Waveform::Square,
            Self::Triangle => Waveform::Triangle,
            Self::Sine => Waveform::Sine,
        }
    }
}

#[derive(Params)]
pub struct __TYPE__Params {
    pub wave: EnumParam<Wave>,
    pub cutoff: FloatParam,
    pub resonance: FloatParam,
    pub attack: FloatParam,
    pub decay: FloatParam,
    pub sustain: FloatParam,
    pub release: FloatParam,
    pub gain: FloatParam,
}

impl Default for __TYPE__Params {
    fn default() -> Self {
        let seconds = |id, name, default| {
            FloatParam::new(
                id,
                name,
                default,
                FloatRange::Skewed {
                    min: 0.001,
                    max: 5.0,
                    factor: 0.3,
                },
            )
            .with_unit(" s")
        };
        Self {
            wave: EnumParam::new("wave", "Wave", Wave::Saw),
            cutoff: FloatParam::new(
                "cutoff",
                "Cutoff",
                2_000.0,
                FloatRange::Skewed {
                    min: 20.0,
                    max: 20_000.0,
                    factor: 0.25,
                },
            )
            .with_unit(" Hz"),
            resonance: FloatParam::new(
                "resonance",
                "Resonance",
                0.7,
                FloatRange::Linear {
                    min: 0.5,
                    max: 10.0,
                },
            ),
            attack: seconds("attack", "Attack", 0.005),
            decay: seconds("decay", "Decay", 0.3),
            sustain: FloatParam::new(
                "sustain",
                "Sustain",
                0.7,
                FloatRange::Linear { min: 0.0, max: 1.0 },
            ),
            release: seconds("release", "Release", 0.3),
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
        }
    }
}

/// One voice: oscillator → filter → amplifier envelope.
struct SynthVoice {
    osc: Oscillator,
    filter: Svf,
    env: Adsr,
    velocity: f32,
}

impl Voice for SynthVoice {
    fn start(&mut self, note: &NoteState) {
        self.velocity = note.velocity;
        self.env.note_on(); // carries on from the current level if still sounding
    }
    fn release(&mut self, _note: &NoteState) {
        self.env.note_off();
    }
    fn is_active(&self) -> bool {
        self.env.is_active()
    }
    fn reset(&mut self) {
        self.env.reset();
        self.filter.reset();
    }
}

pub struct __TYPE__ {
    params: Arc<__TYPE__Params>,
    voices: Voices<SynthVoice>,
    gain: Smoother,
    sample_rate: f64,
}

impl Default for __TYPE__ {
    fn default() -> Self {
        Self {
            params: Arc::new(__TYPE__Params::default()),
            voices: Voices::new(
                VoiceConfig {
                    polyphony: 16,
                    ..VoiceConfig::default()
                },
                48_000.0,
                |_| SynthVoice {
                    osc: Oscillator::new(Waveform::Saw),
                    filter: Svf::new(FilterMode::LowPass),
                    env: Adsr::new(48_000.0),
                    velocity: 0.0,
                },
            ),
            gain: Smoother::new(20.0),
            sample_rate: 48_000.0,
        }
    }
}

impl Plugin for __TYPE__ {
    const INFO: PluginInfo = PluginInfo {
        name: "__DISPLAY__",
        vendor: "Example",
        id: "com.example.__CRATE__",
        version: env!("CARGO_PKG_VERSION"),
        // bend, pressure and slide for each note, from MPE controllers and DAWs
        note_expressions: true,
        ..PluginInfo::instrument()
    };
    type Params = __TYPE__Params;

    fn params(&self) -> Arc<__TYPE__Params> {
        self.params.clone()
    }

    fn prepare(&mut self, config: &ProcessConfig) -> bool {
        self.sample_rate = config.sample_rate;
        self.voices.set_sample_rate(config.sample_rate);
        for v in self.voices.voices_mut() {
            v.env.set_sample_rate(config.sample_rate);
        }
        self.gain.set_sample_rate(config.sample_rate);
        self.gain
            .reset(ichos::dsp::db_to_gain(self.params.gain.value()));
        true
    }

    fn reset(&mut self) {
        self.voices.reset();
    }

    fn process(&mut self, buffer: &mut Buffer, context: &mut ProcessContext) -> ProcessStatus {
        // read the parameters once per block
        let p = &*self.params;
        let waveform = p.wave.value().waveform();
        let (cutoff, resonance) = (p.cutoff.value(), p.resonance.value());
        let envelope = AdsrSettings {
            attack: p.attack.value(),
            decay: p.decay.value(),
            sustain: p.sustain.value(),
            release: p.release.value(),
        };
        self.gain.set_target(ichos::dsp::db_to_gain(p.gain.value()));

        let sample_rate = self.sample_rate;
        let frames = buffer.frames();
        let out = buffer.channel_mut(0);
        out.fill(0.0);
        // Voices splits the block at each note and every 32 frames; pitches
        // (with glide and bend applied) are set per stretch.
        self.voices
            .process(context.events, frames, |voices, range| {
                for (v, note) in voices.active_mut() {
                    v.osc.waveform = waveform;
                    v.osc.set_frequency(note.frequency(), sample_rate);
                    v.filter.set(cutoff, resonance, sample_rate);
                    v.env.set(envelope);
                    for sample in &mut out[range.clone()] {
                        *sample += v.filter.process(v.osc.next_sample())
                            * v.env.next_sample()
                            * v.velocity;
                    }
                }
            });
        for sample in out.iter_mut() {
            *sample *= self.gain.next_sample();
        }
        // tell hosts that track notes which have finished
        self.voices
            .take_note_ends(context.output_events, frames.saturating_sub(1) as u32);
        buffer.copy_to_all(0);

        if self.voices.is_active() {
            ProcessStatus::Normal
        } else {
            ProcessStatus::Sleep
        }
    }

    fn factory_presets() -> Vec<Preset> {
        [
            include_str!("../presets/init.ichospreset"),
            include_str!("../presets/soft-pad.ichospreset"),
        ]
        .iter()
        .map(|text| Preset::parse(text).expect("factory presets are valid"))
        .collect()
    }

    /// The editor, in `src/editor.rs`.
    fn voice_info(&self) -> Option<VoiceInfo> {
        Some(self.voices.info())
    }

    fn editor(&mut self) -> Option<Box<dyn Editor>> {
        Some(editor::create(self.params.clone()))
    }
}

ichos::clap::export_clap!(__TYPE__);
ichos::vst3::export_vst3!(__TYPE__);
ichos::lv2::export_lv2!(__TYPE__);
