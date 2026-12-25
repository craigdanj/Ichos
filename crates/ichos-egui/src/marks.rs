//! Small marks on a parameter's widget for what the DAW does with it.

use egui::{Color32, Painter, Pos2, Response, Stroke, Ui, Vec2};
use ichos_core::{Automation, GuiHost};
use ichos_params::Param;

const RADIUS: f32 = 3.0;

/// A dot in the top right corner for a hardware control, in its color, and
/// one in the top left for automation.
pub(crate) fn show(ui: &Ui, response: &Response, param: &dyn Param, host: &dyn GuiHost) {
    let Some(mark) = host.param_marks().and_then(|m| m.get(param.hash())) else {
        return;
    };
    let rgb = |c: [u8; 3]| Color32::from_rgb(c[0], c[1], c[2]);
    let (rect, visuals) = (response.rect, ui.visuals());
    if let Some(link) = &mark.hardware {
        let color = link.color.map_or(visuals.selection.bg_fill, rgb);
        ui.painter().circle_filled(rect.right_top(), RADIUS, color);
    }
    if mark.automation != Automation::None {
        let usual = match mark.automation {
            Automation::Recording => visuals.error_fg_color,
            _ => visuals.selection.bg_fill,
        };
        let color = mark.automation_color.map_or(usual, rgb);
        automation(ui.painter(), rect.left_top(), mark.automation, color);
    }
    response.clone().on_hover_text(mark.text());
}

/// Filled while it moves the knob, a ring while it doesn't: struck through
/// when the user holds it off. Recording has a ring around the dot.
fn automation(p: &Painter, at: Pos2, state: Automation, color: Color32) {
    let stroke = Stroke::new(1.0, color);
    match state {
        Automation::Playing => _ = p.circle_filled(at, RADIUS, color),
        Automation::Recording => {
            p.circle_filled(at, RADIUS - 0.5, color);
            p.circle_stroke(at, RADIUS + 1.5, stroke);
        }
        _ => _ = p.circle_stroke(at, RADIUS - 0.5, stroke),
    }
    if state == Automation::Overridden {
        let d = Vec2::new(RADIUS, -RADIUS);
        p.line_segment([at - d, at + d], stroke);
    }
}

#[cfg(test)]
mod tests {
    use ichos_core::{Automation, GuiHost, ParamMarks, QueuedHost, UndoHistory, UndoHost};
    use ichos_params::{FloatParam, FloatRange, Param};
    use std::sync::Arc;

    #[test]
    fn the_dots_are_drawn_when_the_daw_says_so() {
        let range = FloatRange::Linear { min: 0.0, max: 1.0 };
        let p = FloatParam::new("cutoff", "Cutoff", 0.5, range);
        let marks = Arc::new(ParamMarks::default());
        let queued: Arc<dyn GuiHost> =
            Arc::new(QueuedHost::new(|| {}).with_param_marks(marks.clone()));
        let host = Arc::new(UndoHost::new(queued, Arc::new(UndoHistory::new())));
        let ctx = egui::Context::default();
        let red = egui::Color32::from_rgb(200, 10, 20);
        let dots = || {
            let mut output = ctx.run_ui(egui::RawInput::default(), |ui| {
                crate::set_host(ui.ctx(), host.clone());
                crate::param_slider(ui, &p);
            });
            output.textures_delta.clear();
            let is_dot = |s: &egui::Shape| matches!(s, egui::Shape::Circle(c) if c.fill == red);
            output.shapes.iter().filter(|s| is_dot(&s.shape)).count()
        };
        assert_eq!(dots(), 0);
        marks.set_automation(p.hash(), Automation::Playing, Some([200, 10, 20]));
        assert_eq!(dots(), 1);
        marks.set_automation(p.hash(), Automation::Present, Some([200, 10, 20]));
        assert_eq!(dots(), 0, "a ring while it isn't playing");
    }
}
