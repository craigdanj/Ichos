//! __DISPLAY__: a saturator. Drive pushes the sound into a curve that rounds
//! off its peaks, adding harmonics; tone tames the fizz, mix blends in the
//! clean sound.
//!
//! Those harmonics can go above half the sample rate, where they'd fold back
//! down as harsh, out-of-tune aliasing. `OVERSAMPLING` runs `process` at 4×
//! the host's rate so there's room for them, and the wrapper filters them out
//! on the way back down.

use ichos::Preset;
use ichos::dsp::{Curve, FilterMode, Saturator, Smoother, Svf};
use ichos::prelude::*;

/// The shape of the saturation.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Character {
    /// Smooth and warm (tanh).
    Soft,
    /// Asymmetric, with even harmonics, like a valve.
    Tube,
    /// Clipped flat: buzzy and loud.
    Hard,
    /// Folds back on itself: metallic.
    Fold,
}

impl ParamEnum for Character {
    const NAMES: &'static [&'static str] = &["Soft", "Tube", "Hard", "Fold"];
    fn from_index(index: usize) -> Self {
        [Self::Soft, Self::Tube, Self::Hard, Self::Fold][index]
    }
    fn index(self) -> usize {
        self as usize
    }
}

impl Character {
    fn curve(self) -> Curve {
        match self {
            Self::Soft => Curve::Soft,
            Self::Tube => Curve::Tube,
            Self::Hard => Curve::Hard,
            Self::Fold => Curve::Fold,
        }
    }
}

#[derive(Params)]
pub struct __TYPE__Params {
    pub drive: FloatParam,
    pub character: EnumParam<Character>,
    pub tone: FloatParam,
    pub output: FloatParam,
    pub mix: FloatParam,
}

impl Default for __TYPE__Params {
    fn default() -> Self {
        Self {
            drive: FloatParam::new(
                "drive",
                "Drive",
                12.0,
                FloatRange::Linear {
                    min: 0.0,
                    max: 40.0,
                },
            )
            .with_unit(" dB"),
            character: EnumParam::new("character", "Character", Character::Soft),
            tone: FloatParam::new(
                "tone",
                "Tone",
                12_000.0,
                FloatRange::Skewed {
                    min: 500.0,
                    max: 20_000.0,
                    factor: 0.25,
                },
            )
            .with_unit(" Hz"),
            output: FloatParam::new(
                "output",
                "Output",
                -6.0,
                FloatRange::Linear {
                    min: -24.0,
                    max: 12.0,
                },
            )
            .with_unit(" dB"),
            mix: FloatParam::new("mix", "Mix", 1.0, FloatRange::Linear { min: 0.0, max: 1.0 }),
        }
    }
}

const CHANNELS: usize = 2;

pub struct __TYPE__ {
    params: Arc<__TYPE__Params>,
    saturators: [Saturator; CHANNELS],
    tone_filters: [Svf; CHANNELS],
    character: Character,
    drive: Smoother,
    output: Smoother,
    mix: Smoother,
    filter_tone: f32,
    /// The rate `process` runs at: 4× the host's.
    sample_rate: f64,
}

impl Default for __TYPE__ {
    fn default() -> Self {
        Self {
            params: Arc::new(__TYPE__Params::default()),
            saturators: [Saturator::new(Curve::Soft), Saturator::new(Curve::Soft)],
            tone_filters: [Svf::new(FilterMode::LowPass), Svf::new(FilterMode::LowPass)],
            character: Character::Soft,
            drive: Smoother::new(20.0),
            output: Smoother::new(20.0),
            mix: Smoother::new(20.0),
            filter_tone: f32::NAN,
            sample_rate: 192_000.0,
        }
    }
}

impl Plugin for __TYPE__ {
    const INFO: PluginInfo = PluginInfo {
        name: "__DISPLAY__",
        vendor: "Example",
        id: "com.example.__CRATE__",
        version: env!("CARGO_PKG_VERSION"),
        ..PluginInfo::effect()
    };
    /// Run `process` at 4× the host's rate (`minimum_phase(4)` for less
    /// latency, `NONE` to turn it off and hear the aliasing).
    const OVERSAMPLING: Oversampling = Oversampling::linear(4);
    type Params = __TYPE__Params;

    fn params(&self) -> Arc<__TYPE__Params> {
        self.params.clone()
    }

    fn prepare(&mut self, config: &ProcessConfig) -> bool {
        // already 4× the host's rate: the wrapper takes care of that
        self.sample_rate = config.sample_rate;
        for s in &mut self.saturators {
            s.set_sample_rate(config.sample_rate);
        }
        let p = &*self.params;
        for (smoother, value) in [
            (&mut self.drive, ichos::dsp::db_to_gain(p.drive.value())),
            (&mut self.output, ichos::dsp::db_to_gain(p.output.value())),
            (&mut self.mix, p.mix.value()),
        ] {
            smoother.set_sample_rate(config.sample_rate);
            smoother.reset(value);
        }
        true
    }

    fn reset(&mut self) {
        self.saturators.iter_mut().for_each(Saturator::reset);
        self.tone_filters.iter_mut().for_each(Svf::reset);
        self.filter_tone = f32::NAN;
    }

    fn process(&mut self, buffer: &mut Buffer, _context: &mut ProcessContext) -> ProcessStatus {
        let p = &*self.params;
        let character = p.character.value();
        if character != self.character {
            self.character = character;
            for s in &mut self.saturators {
                s.set_curve(character.curve());
            }
        }
        let tone = p.tone.value();
        if tone != self.filter_tone {
            for f in &mut self.tone_filters {
                f.set(tone, 0.707, self.sample_rate);
            }
            self.filter_tone = tone;
        }
        self.drive
            .set_target(ichos::dsp::db_to_gain(p.drive.value()));
        self.output
            .set_target(ichos::dsp::db_to_gain(p.output.value()));
        self.mix.set_target(p.mix.value());

        for i in 0..buffer.frames() {
            let (drive, output, mix) = (
                self.drive.next_sample(),
                self.output.next_sample(),
                self.mix.next_sample(),
            );
            let channels = buffer
                .channels_mut()
                .zip(&mut self.saturators)
                .zip(&mut self.tone_filters);
            for ((channel, saturator), tone) in channels {
                saturator.set_drive(drive);
                let dry = channel[i];
                let wet = tone.process(saturator.process(dry)) * output;
                channel[i] = dry + (wet - dry) * mix;
            }
        }
        ProcessStatus::Normal
    }

    fn factory_presets() -> Vec<Preset> {
        [
            include_str!("../presets/init.ichospreset"),
            include_str!("../presets/fuzz.ichospreset"),
        ]
        .iter()
        .map(|text| Preset::parse(text).expect("factory presets are valid"))
        .collect()
    }

    fn editor(&mut self) -> Option<Box<dyn Editor>> {
        Some(ichos::gui::create_editor(
            (360, 230),
            self.params.clone(),
            |ui, params| {
                ui.heading("__DISPLAY__");
                ichos::gui::generic_ui(ui, &**params);
            },
        ))
    }
}

ichos::clap::export_clap!(__TYPE__);
ichos::vst3::export_vst3!(__TYPE__);
ichos::lv2::export_lv2!(__TYPE__);
