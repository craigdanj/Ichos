//! The editor: a slider per parameter, drawn with egui, with undo buttons.
//! Right-click a slider for MIDI learn.

use crate::__TYPE__Params;
use ichos::prelude::*;

pub fn create(params: Arc<__TYPE__Params>) -> Box<dyn Editor> {
    ichos::gui::create_editor((380, 340), params, |ui, params| {
        ui.horizontal(|ui| {
            ui.heading("__DISPLAY__");
            ichos::gui::undo_buttons(ui, &**params);
        });
        ichos::gui::generic_ui(ui, &**params);
    })
}
