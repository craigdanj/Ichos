//! __DISPLAY__: a stereo effect. A tone filter, smoothed gain and a dry/wet
//! mix: replace the filter with your own processing, and keep the rest.
//!
//! For tempo-synced time (a delay, an LFO), don't write your own list of
//! note lengths: `NoteValue` (in the prelude) has 1/4, 1/8., 1/16T and the
//! rest, `EnumParam<NoteValue>` makes the parameter, and
//! `value.seconds(tempo)` turns it into time, with the tempo from
//! `context.transport.tempo`.

mod editor;

use ichos::Preset;
use ichos::dsp::{FilterMode, Smoother, Svf};
use ichos::prelude::*;

#[derive(Params)]
pub struct __TYPE__Params {
    /// Low-pass cutoff: 20 kHz leaves the sound as it is.
    pub tone: FloatParam,
    pub gain: FloatParam,
    /// How much of the processed sound to hear, against the input.
    pub mix: FloatParam,
}

impl Default for __TYPE__Params {
    fn default() -> Self {
        Self {
            tone: FloatParam::new(
                "tone",
                "Tone",
                20_000.0,
                FloatRange::Skewed {
                    min: 200.0,
                    max: 20_000.0,
                    factor: 0.25,
                },
            )
            .with_unit(" Hz"),
            gain: FloatParam::new(
                "gain",
                "Gain",
                0.0,
                FloatRange::Linear {
                    min: -24.0,
                    max: 24.0,
                },
            )
            .with_unit(" dB"),
            mix: FloatParam::new("mix", "Mix", 1.0, FloatRange::Linear { min: 0.0, max: 1.0 }),
        }
    }
}

/// Most channels this effect processes (it's stereo).
const CHANNELS: usize = 2;

pub struct __TYPE__ {
    params: Arc<__TYPE__Params>,
    /// One filter per channel: filters remember past samples.
    filters: [Svf; CHANNELS],
    /// Parameter changes glide over a few milliseconds instead of clicking.
    tone: Smoother,
    gain: Smoother,
    mix: Smoother,
    /// The cutoff the filters are set to, so they're only reset on a change.
    filter_tone: f32,
    sample_rate: f64,
}

impl Default for __TYPE__ {
    fn default() -> Self {
        Self {
            params: Arc::new(__TYPE__Params::default()),
            filters: [Svf::new(FilterMode::LowPass), Svf::new(FilterMode::LowPass)],
            tone: Smoother::new(30.0),
            gain: Smoother::new(20.0),
            mix: Smoother::new(20.0),
            filter_tone: f32::NAN,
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
        ..PluginInfo::effect()
    };
    type Params = __TYPE__Params;

    fn params(&self) -> Arc<__TYPE__Params> {
        self.params.clone()
    }

    fn prepare(&mut self, config: &ProcessConfig) -> bool {
        self.sample_rate = config.sample_rate;
        let p = &*self.params;
        for (smoother, value) in [
            (&mut self.tone, p.tone.value()),
            (&mut self.gain, ichos::dsp::db_to_gain(p.gain.value())),
            (&mut self.mix, p.mix.value()),
        ] {
            smoother.set_sample_rate(config.sample_rate);
            smoother.reset(value); // start at the value, not gliding to it
        }
        true
    }

    fn reset(&mut self) {
        self.filters.iter_mut().for_each(Svf::reset);
        self.filter_tone = f32::NAN;
    }

    fn process(&mut self, buffer: &mut Buffer, _context: &mut ProcessContext) -> ProcessStatus {
        let p = &*self.params;
        self.tone.set_target(p.tone.value());
        self.gain.set_target(ichos::dsp::db_to_gain(p.gain.value()));
        self.mix.set_target(p.mix.value());

        for i in 0..buffer.frames() {
            let (tone, gain, mix) = (
                self.tone.next_sample(),
                self.gain.next_sample(),
                self.mix.next_sample(),
            );
            if tone != self.filter_tone {
                for filter in &mut self.filters {
                    filter.set(tone, 0.707, self.sample_rate);
                }
                self.filter_tone = tone;
            }
            for (channel, filter) in buffer.channels_mut().zip(&mut self.filters) {
                let dry = channel[i];
                let wet = filter.process(dry) * gain;
                channel[i] = dry + (wet - dry) * mix;
            }
        }
        ProcessStatus::Normal
    }

    fn factory_presets() -> Vec<Preset> {
        [
            include_str!("../presets/init.ichospreset"),
            include_str!("../presets/dark.ichospreset"),
        ]
        .iter()
        .map(|text| Preset::parse(text).expect("factory presets are valid"))
        .collect()
    }

    /// The editor, in `src/editor.rs`.
    fn editor(&mut self) -> Option<Box<dyn Editor>> {
        Some(editor::create(self.params.clone()))
    }
}

ichos::clap::export_clap!(__TYPE__);
ichos::vst3::export_vst3!(__TYPE__);
ichos::lv2::export_lv2!(__TYPE__);
