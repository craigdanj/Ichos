//! The minimal plugin from the README, kept here so CI proves it compiles.

use ichos::prelude::*;

#[derive(Params)]
struct GainParams {
    gain: FloatParam,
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
        ..PluginInfo::effect()
    };
    type Params = GainParams;

    fn params(&self) -> Arc<GainParams> {
        self.params.clone()
    }

    fn process(&mut self, buffer: &mut Buffer, _: &mut ProcessContext) -> ProcessStatus {
        buffer.apply_gain(ichos::dsp::db_to_gain(self.params.gain.value()));
        ProcessStatus::Normal
    }

    #[cfg(not(feature = "vello"))]
    fn editor(&mut self) -> Option<Box<dyn Editor>> {
        Some(self.egui_editor())
    }

    /// A Vello editor: a knob drawn as vectors on the GPU, with its name and
    /// value. Drag it, scroll over it, or double-click to reset. Without a
    /// GPU, the egui editor opens instead.
    #[cfg(feature = "vello")]
    fn editor(&mut self) -> Option<Box<dyn Editor>> {
        use ichos::vello::kurbo::{Affine, RoundedRect};
        use ichos::vello::peniko::{Color, Fill, Gradient};
        use ichos::vello::{Knob, layout};

        let params = self.params.clone();
        Some(
            ichos::vello::VelloEditor::new((240, 220), params, |ui, params| {
                let (w, h) = (ui.width(), ui.height());
                let panel = RoundedRect::new(12.0, 12.0, w - 12.0, h - 12.0, 14.0);
                let shade = Gradient::new_linear((0.0, 12.0), (0.0, h - 12.0)).with_stops([
                    Color::from_rgb8(0x3a, 0x3f, 0x48),
                    Color::from_rgb8(0x24, 0x27, 0x2d),
                ]);
                ui.scene()
                    .fill(Fill::NonZero, Affine::IDENTITY, &shade, None, &panel);
                Knob::new(&params.gain).show_labelled(ui, layout::inset(ui.rect(), 30.0));
            })
            .with_fallback(self.egui_editor())
            .boxed(),
        )
    }
}

impl Gain {
    /// A slider per parameter.
    fn egui_editor(&self) -> Box<dyn Editor> {
        ichos::gui::create_editor((320, 120), self.params.clone(), |ui, params| {
            ichos::gui::generic_ui(ui, &**params);
        })
    }
}

fn main() {
    ichos::standalone::run::<Gain>().unwrap();
}
