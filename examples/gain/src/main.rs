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
        let params = self.params.clone();
        Some(ichos::gui::create_editor(
            (320, 120),
            params,
            |ui, params| {
                ichos::gui::generic_ui(ui, &**params);
            },
        ))
    }

    /// A Vello editor: for now a knob that shows the gain (it follows host
    /// automation), drawn as vectors on the GPU. Turning it comes next.
    #[cfg(feature = "vello")]
    fn editor(&mut self) -> Option<Box<dyn Editor>> {
        use ichos::vello::kurbo::{Affine, Circle, Line, Point, RoundedRect, Stroke};
        use ichos::vello::peniko::{Color, Fill, Gradient};

        let params = self.params.clone();
        Some(
            ichos::vello::VelloEditor::new((320, 200), params, |scene, cx, params| {
                let panel = RoundedRect::new(12.0, 12.0, cx.width - 12.0, cx.height - 12.0, 14.0);
                let shade =
                    Gradient::new_linear((0.0, 12.0), (0.0, cx.height - 12.0)).with_stops([
                        Color::from_rgb8(0x3a, 0x3f, 0x48),
                        Color::from_rgb8(0x24, 0x27, 0x2d),
                    ]);
                scene.fill(Fill::NonZero, Affine::IDENTITY, &shade, None, &panel);

                let centre = Point::new(cx.width / 2.0, cx.height / 2.0);
                let radius = 56.0;
                let body = Gradient::new_radial(centre - (16.0, 20.0), radius as f32 * 1.4)
                    .with_stops([
                        Color::from_rgb8(0x5c, 0x63, 0x70),
                        Color::from_rgb8(0x1b, 0x1d, 0x22),
                    ]);
                scene.fill(
                    Fill::NonZero,
                    Affine::IDENTITY,
                    &body,
                    None,
                    &Circle::new(centre, radius),
                );
                scene.stroke(
                    &Stroke::new(2.0),
                    Affine::IDENTITY,
                    Color::from_rgb8(0x12, 0x13, 0x16),
                    None,
                    &Circle::new(centre, radius),
                );

                // -135 degrees at the minimum to +135 at the maximum, from straight up.
                let angle = (-135.0 + 270.0 * params.gain.normalized() as f64).to_radians();
                let tip = centre
                    + (
                        angle.sin() * (radius - 10.0),
                        -angle.cos() * (radius - 10.0),
                    );
                scene.stroke(
                    &Stroke::new(5.0).with_caps(ichos::vello::kurbo::Cap::Round),
                    Affine::IDENTITY,
                    Color::from_rgb8(0xf0, 0x8a, 0x2c),
                    None,
                    &Line::new(centre, tip),
                );
            })
            .boxed(),
        )
    }
}

fn main() {
    ichos::standalone::run::<Gain>().unwrap();
}
