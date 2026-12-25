//! Small marks on a parameter's widget for what the DAW does with it: a dot
//! in the top right corner for a hardware control it's on, in the control's
//! color, and one in the top left for automation. The tooltip says which.

use crate::paint::{Painter, Stroke};
use crate::ui::Ui;
use ecolor::Color32;
use emath::{Pos2, Rect, Vec2};
use ichos_core::{Automation, ParamMark};
use ichos_params::Param;

const RADIUS: f32 = 3.0;
const RECORDING: Color32 = Color32::from_rgb(0xE5, 0x48, 0x4D);

pub(crate) fn show(ui: &mut Ui<'_>, param: &dyn Param, rect: Rect) {
    let marks = ui.host().param_marks();
    if let Some(mark) = marks.and_then(|m| m.get(param.hash())) {
        draw(ui, &mark, rect);
    }
}

fn draw(ui: &mut Ui<'_>, mark: &ParamMark, rect: Rect) {
    let (accent, back) = (ui.theme().palette.accent, ui.theme().palette.well);
    let rgb = |c: [u8; 3]| Color32::from_rgb(c[0], c[1], c[2]);
    let mut p = ui.painter();
    if let Some(link) = &mark.hardware {
        let at = rect.right_top() + Vec2::new(-RADIUS, RADIUS);
        p.circle_filled(at, RADIUS + 1.0, back);
        p.circle_filled(at, RADIUS, link.color.map_or(accent, rgb));
    }
    if mark.automation != Automation::None {
        let at = rect.left_top() + Vec2::splat(RADIUS);
        let usual = match mark.automation {
            Automation::Recording => RECORDING,
            _ => accent,
        };
        let color = mark.automation_color.map_or(usual, rgb);
        automation(&mut p, at, mark.automation, color, back);
    }
    if ui.hovers(rect) {
        ui.memory_mut().tip.marks = Some((rect, mark.text()));
    }
}

/// Filled while it moves the knob, a ring while it doesn't: struck through
/// when the user holds it off. Recording has a ring around the dot.
fn automation(p: &mut Painter<'_>, at: Pos2, state: Automation, color: Color32, back: Color32) {
    p.circle_filled(at, RADIUS + 1.0, back);
    match state {
        Automation::Playing => p.circle_filled(at, RADIUS, color),
        Automation::Recording => {
            p.circle_filled(at, RADIUS - 0.5, color);
            p.circle_stroke(at, RADIUS + 1.5, Stroke::new(1.0, color));
        }
        _ => p.circle_stroke(at, RADIUS - 0.5, Stroke::new(1.0, color)),
    }
    if state == Automation::Overridden {
        let d = Vec2::new(RADIUS, -RADIUS);
        p.line_segment([at - d, at + d], Stroke::new(1.0, color));
    }
}

#[cfg(test)]
mod tests {
    use crate::testing::{Bench, at, bipolar, snapshot};
    use crate::{Fader, Knob, Ui};
    use emath::{Pos2, Rect};
    use ichos_core::{Automation, HardwareLink, ParamMarks};
    use ichos_params::Param;

    const CELL: Rect = Rect {
        min: Pos2::new(20.0, 20.0),
        max: Pos2::new(120.0, 180.0),
    };

    fn link() -> Option<HardwareLink> {
        Some(HardwareLink {
            label: "K3".into(),
            color: Some([255, 140, 0]),
            ..HardwareLink::default()
        })
    }

    #[test]
    fn a_marked_knob_shows_it_and_says_so() {
        let (param, mut b, ctx) = (bipolar("gain"), Bench::new(), egui::Context::default());
        let paths = |b: &mut Bench, input| {
            let draw = |ui: &mut Ui<'_>| {
                Knob::new(&param).show_labelled(ui, CELL);
                ui.scene().encoding().n_paths
            };
            b.frame_with_egui(&ctx, input, Vec::new(), draw).0
        };
        let away = || at(300.0, 150.0);
        let plain = paths(&mut b, away());
        b.host.marks().set_hardware(param.hash(), link());
        let linked = paths(&mut b, away());
        assert!(linked > plain);
        b.host
            .marks()
            .set_automation(param.hash(), Automation::Playing, None);
        assert!(paths(&mut b, away()) > linked);

        // the tooltip shows without the knob having one of its own
        let centre = CELL.center();
        paths(&mut b, at(centre.x, centre.y));
        assert!(b.tip_rests());
        paths(&mut b, away());
        assert!(!b.tip_rests());
    }

    #[test]
    #[ignore = "renders on the GPU; run by hand to look at the marks"]
    fn marks_snapshot() {
        let states = [
            Automation::None,
            Automation::Present,
            Automation::Playing,
            Automation::Recording,
            Automation::Overridden,
        ];
        let params = ["a", "b", "c", "d", "e"].map(bipolar);
        let marks = ParamMarks::default();
        for (param, state) in params.iter().zip(states) {
            marks.set_hardware(param.hash(), link());
            marks.set_automation(param.hash(), state, None);
        }
        snapshot("param-marks", (460, 130), |ui| {
            for (i, param) in params.iter().enumerate() {
                let x = 10.0 + i as f32 * 74.0;
                let cell = Rect::from_min_max(Pos2::new(x, 20.0), Pos2::new(x + 64.0, 110.0));
                Knob::new(param).label("Gain").show_labelled(ui, cell);
                super::draw(ui, &marks.get(param.hash()).unwrap(), cell);
            }
            let slot = Rect::from_min_max(Pos2::new(400.0, 15.0), Pos2::new(430.0, 115.0));
            Fader::new(&params[2]).show(ui, slot);
            super::draw(ui, &marks.get(params[2].hash()).unwrap(), slot);
        });
    }
}
