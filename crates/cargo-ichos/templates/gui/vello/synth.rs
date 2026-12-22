//! The editor, drawn with Vello: vector graphics on the GPU. The waveform
//! as a segmented control, knobs for the filter, level and envelope, and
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
    VelloEditor::new((520, 460), params.clone(), |ui, params| {
        let body = panel(ui, "__DISPLAY__", &**params);
        let (top, knobs) = layout::split_top(body, 46.0, 18.0);
        choice(ui, &params.wave, top);
        let rows = layout::rows(knobs, 2, 14.0);
        let tone = layout::columns(rows[0], 3, 16.0);
        Knob::new(&params.cutoff).show_labelled(ui, tone[0]);
        Knob::new(&params.resonance).show_labelled(ui, tone[1]);
        Knob::new(&params.gain).show_labelled(ui, tone[2]);
        let envelope = layout::columns(rows[1], 4, 16.0);
        Knob::new(&params.attack).show_labelled(ui, envelope[0]);
        Knob::new(&params.decay).show_labelled(ui, envelope[1]);
        Knob::new(&params.sustain).show_labelled(ui, envelope[2]);
        Knob::new(&params.release).show_labelled(ui, envelope[3]);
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
    ichos::gui::create_editor((380, 340), params, |ui, params| {
        ui.horizontal(|ui| {
            ui.heading("__DISPLAY__");
            ichos::gui::undo_buttons(ui, &**params);
        });
        ichos::gui::generic_ui(ui, &**params);
    })
}
