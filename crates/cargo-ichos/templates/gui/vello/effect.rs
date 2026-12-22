//! The editor, drawn with Vello: vector graphics on the GPU. A labelled knob
//! for each parameter, with undo buttons.
//! Right-click a control for its menu (type a value, reset, MIDI learn), or
//! click a knob's label to type a value.
//!
//! Without a GPU, or with the environment variable `ICHOS_GUI=egui`, the
//! egui editor in [`fallback`] opens instead.

use crate::__TYPE__Params;
use ichos::prelude::*;
use ichos::vello::{Chassis, Knob, Module, Rect, Ui, Vec2, VelloEditor, layout};

pub fn create(params: Arc<__TYPE__Params>) -> Box<dyn Editor> {
    VelloEditor::new((440, 300), params.clone(), |ui, params| {
        let body = panel(ui, "__DISPLAY__", &**params);
        let cells = layout::columns(body, 3, 16.0);
        Knob::new(&params.tone).show_labelled(ui, cells[0]);
        Knob::new(&params.gain).show_labelled(ui, cells[1]);
        Knob::new(&params.mix).show_labelled(ui, cells[2]);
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

/// The egui editor, for when Vello can't run.
fn fallback(params: Arc<__TYPE__Params>) -> Box<dyn Editor> {
    ichos::gui::create_editor((360, 180), params, |ui, params| {
        ui.horizontal(|ui| {
            ui.heading("__DISPLAY__");
            ichos::gui::undo_buttons(ui, &**params);
        });
        ichos::gui::generic_ui(ui, &**params);
    })
}
