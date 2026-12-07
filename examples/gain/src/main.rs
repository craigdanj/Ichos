//! The minimal plugin from the README, kept here so CI proves it compiles.

use ichos::prelude::*;

struct GainParams {
    gain: FloatParam,
}

impl Params for GainParams {
    fn list(&self) -> Vec<&dyn Param> {
        vec![&self.gain]
    }
}

struct Gain {
    params: Arc<GainParams>,
}

impl Default for Gain {
    fn default() -> Self {
        let gain = FloatParam::new(
            "gain",
            "Gain",
            0.0,
            FloatRange::Linear {
                min: -60.0,
                max: 12.0,
            },
        )
        .with_unit(" dB");
        Self {
            params: Arc::new(GainParams { gain }),
        }
    }
}

impl Plugin for Gain {
    const INFO: PluginInfo = PluginInfo {
        name: "Gain",
        vendor: "Me",
        id: "com.example.gain",
        version: "0.1.0",
        url: "",
        kind: PluginKind::Effect,
        input_channels: 2,
        output_channels: 2,
        wants_midi: false,
    };
    type Params = GainParams;

    fn params(&self) -> Arc<GainParams> {
        self.params.clone()
    }

    fn process(&mut self, buffer: &mut Buffer, _: &ProcessContext) -> ProcessStatus {
        buffer.apply_gain(ichos::dsp::db_to_gain(self.params.gain.value()));
        ProcessStatus::Normal
    }

    fn editor(&mut self) -> Option<Box<dyn Editor>> {
        let params = self.params.clone();
        Some(ichos::gui::create_editor(
            (320, 120),
            params,
            |ui, params| {
                ichos::gui::generic_ui(ui, &**params);
            },
        ))
    }
}

fn main() {
    ichos::standalone::run::<Gain>().unwrap();
}
