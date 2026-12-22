//! The editor, drawn with Vello: vector graphics on the GPU. Segmented
//! controls for the rate, direction and octaves, a knob for the gate, and
//! undo buttons.
//! Right-click a control for its menu (type a value, reset, MIDI learn), or
//! click a knob's label to type a value.
//!
//! Without a GPU, or with the environment variable `ICHOS_GUI=egui`, the
//! egui editor in [`fallback`] opens instead.

use crate::__TYPE__Params;
use ichos::prelude::*;
use ichos::vello::{Align2, Chassis, Knob, Module, Rect, Ui, Vec2, VelloEditor, caption, layout};

pub fn create(params: Arc<__TYPE__Params>) -> Box<dyn Editor> {
    VelloEditor::new((520, 350), params.clone(), |ui, params| {
        let body = panel(ui, "__DISPLAY__", &**params);
        let (choices, gate) = layout::split_right(body, 110.0, 24.0);
        let rows = layout::rows(choices, 3, 12.0);
        choice(ui, &params.rate, rows[0]);
        choice(ui, &params.direction, rows[1]);
        choice(ui, &params.octaves, rows[2]);
        Knob::new(&params.gate).show_labelled(ui, gate);
    })
    // Drag the window's corner to scale the whole panel, down to 75%.
    .with_scaling(0.75)
    .with_fallback(fallback(params))
    .boxed()
}

/// Draws the chassis and a module titled `title` with undo buttons in its
/// header, and returns the space left for the controls.
fn panel(ui: &mut Ui<'_>, title: &str, params: &dyn Params) -> Rect {
    let inside = Chassis::new().margin(14.0).show(ui, ui.rect());
    let module = Module::new(title).show(ui, inside);
    // egui's undo buttons, drawn over the scene at the header's right.
    let undo = layout::split_right(module.header, 120.0, 0.0).1;
    ui.egui_in("undo", undo.translate(Vec2::new(0.0, 8.0)), |ui| {
        ichos::gui::undo_buttons(ui, params)
    });
    module.body
}

/// A segmented control for `param`, with its name above.
fn choice(ui: &mut Ui<'_>, param: &dyn Param, rect: Rect) {
    let (label, control) = layout::split_top(rect, 14.0, 6.0);
    let name = param.name().to_uppercase();
    caption(ui, label.left_center(), Align2::LEFT_CENTER, &name);
    ui.segmented(param, control);
}

/// The egui editor, for when Vello can't run.
fn fallback(params: Arc<__TYPE__Params>) -> Box<dyn Editor> {
    ichos::gui::create_editor((340, 200), params, |ui, params| {
        ui.horizontal(|ui| {
            ui.heading("__DISPLAY__");
            ichos::gui::undo_buttons(ui, &**params);
        });
        ichos::gui::generic_ui(ui, &**params);
    })
}
