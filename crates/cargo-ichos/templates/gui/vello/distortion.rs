//! The editor, drawn with Vello: vector graphics on the GPU. The character
//! as a segmented control, a knob for each other parameter, and undo buttons.
//! Right-click a control for its menu (type a value, reset, MIDI learn), or
//! click a knob's value to type one.
//!
//! Without a GPU, or with the environment variable `ICHOS_GUI=egui`, the
//! egui editor in [`fallback`] opens instead.

use crate::__TYPE__Params;
use ichos::prelude::*;
use ichos::vello::kurbo::{Affine, Rect, RoundedRect};
use ichos::vello::peniko::{Color, Fill, Gradient};
use ichos::vello::{Align, Knob, TextStyle, Ui, VelloEditor, layout};

pub fn create(params: Arc<__TYPE__Params>) -> Box<dyn Editor> {
    VelloEditor::new((460, 280), params.clone(), |ui, params| {
        let body = panel(ui, "__DISPLAY__", &**params);
        let (top, knobs) = layout::split_top(body, 46.0, 18.0);
        choice(ui, &params.character, top);
        let cells = layout::columns(knobs, 4, 16.0);
        Knob::new(&params.drive).show_labelled(ui, cells[0]);
        Knob::new(&params.tone).show_labelled(ui, cells[1]);
        Knob::new(&params.output).show_labelled(ui, cells[2]);
        Knob::new(&params.mix).show_labelled(ui, cells[3]);
    })
    .with_fallback(fallback(params))
    .boxed()
}

/// Draws the background, the title and undo buttons, and returns the space
/// left for the controls.
fn panel(ui: &mut Ui<'_>, title: &str, params: &dyn Params) -> Rect {
    let (w, h) = (ui.width(), ui.height());
    let panel = RoundedRect::new(10.0, 10.0, w - 10.0, h - 10.0, 14.0);
    let shade = Gradient::new_linear((0.0, 10.0), (0.0, h - 10.0)).with_stops([
        Color::from_rgb8(0x2f, 0x3a, 0x44),
        Color::from_rgb8(0x1d, 0x23, 0x29),
    ]);
    ui.scene()
        .fill(Fill::NonZero, Affine::IDENTITY, &shade, None, &panel);
    let (header, body) = layout::split_top(layout::inset(ui.rect(), 26.0), 22.0, 16.0);
    let style = TextStyle::default().size(15.0).weight(700.0);
    let title = ui.text_in(title, header, Align::Left, &style);
    // egui's undo buttons, drawn over the scene beside the title.
    let undo = layout::split_right(header, header.x1 - title.x1 - 12.0, 0.0).1;
    ui.egui_in("undo", undo, |ui| ichos::gui::undo_buttons(ui, params));
    body
}

/// A segmented control for `param`, with its name above.
fn choice(ui: &mut Ui<'_>, param: &dyn Param, rect: Rect) {
    let (label, control) = layout::split_top(rect, 14.0, 6.0);
    let style = TextStyle::default()
        .size(11.0)
        .color(Color::from_rgb8(0x9a, 0xa4, 0xae));
    ui.text_in(param.name(), label, Align::Left, &style);
    ui.segmented(param, control);
}

/// The egui editor, for when Vello can't run.
fn fallback(params: Arc<__TYPE__Params>) -> Box<dyn Editor> {
    ichos::gui::create_editor((360, 240), params, |ui, params| {
        ui.horizontal(|ui| {
            ui.heading("__DISPLAY__");
            ichos::gui::undo_buttons(ui, &**params);
        });
        ichos::gui::generic_ui(ui, &**params);
    })
}
