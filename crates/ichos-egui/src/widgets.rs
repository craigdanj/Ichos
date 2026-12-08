use crate::gui_host;
use egui::{Response, Ui};
use ichos_params::{BoolParam, EnumParam, Param, ParamEnum, Params};

/// Sends a complete one-shot edit (click, typed value, menu choice).
fn edit_once(ui: &Ui, param: &dyn Param, normalized: f32) {
    let host = gui_host(ui.ctx());
    host.begin_edit(param);
    host.set_param(param, normalized);
    host.end_edit(param);
}

/// A labelled slider for any parameter. Shows the formatted value with its
/// unit, accepts typed values, and resets to the default on double-click.
/// Drags are reported to the host as one automation gesture. Right-click for
/// MIDI learn ([`midi_learn_menu`](crate::midi_learn_menu)).
pub fn param_slider(ui: &mut Ui, param: &dyn Param) -> Response {
    let mut normalized = param.normalized();
    let mut slider = egui::Slider::new(&mut normalized, 0.0..=1.0)
        .text(param.name())
        .custom_formatter(|v, _| format!("{}{}", param.format_normalized(v as f32), param.unit()))
        .custom_parser(|text| param.parse(text).map(f64::from));
    if let Some(steps) = param.step_count().filter(|s| *s > 0) {
        slider = slider.step_by(1.0 / steps as f64);
    }
    let response = ui.add(slider);
    let host = gui_host(ui.ctx());
    // egui sliders follow any button; the right one opens the menu instead
    let secondary = ui.input(|i| {
        i.pointer.button_down(egui::PointerButton::Secondary)
            || i.pointer.button_released(egui::PointerButton::Secondary)
    });
    if secondary && !response.dragged_by(egui::PointerButton::Primary) {
        // the slider moved only its local copy: nothing to send
    } else if response.double_clicked() {
        edit_once(ui, param, param.default_normalized());
    } else if response.drag_started() {
        host.begin_edit(param);
        host.set_param(param, normalized);
    } else if response.dragged() && response.changed() {
        host.set_param(param, normalized);
    } else if response.drag_stopped() {
        host.set_param(param, normalized);
        host.end_edit(param);
    } else if response.changed() {
        edit_once(ui, param, normalized);
    }
    crate::midi_learn_menu(ui, &response, param);
    response
}

/// A checkbox for an on/off parameter.
pub fn param_toggle(ui: &mut Ui, param: &BoolParam) -> Response {
    let mut on = param.value();
    let response = ui.checkbox(&mut on, param.name());
    if response.changed() {
        edit_once(ui, param, if on { 1.0 } else { 0.0 });
    }
    crate::midi_learn_menu(ui, &response, param);
    response
}

/// A drop-down for a choice parameter.
pub fn param_choice<E: ParamEnum + PartialEq>(ui: &mut Ui, param: &EnumParam<E>) -> Response {
    let mut current = param.value();
    let inner = egui::ComboBox::from_label(param.name())
        .selected_text(E::NAMES[current.index()])
        .show_ui(ui, |ui| {
            for (i, name) in E::NAMES.iter().enumerate() {
                ui.selectable_value(&mut current, E::from_index(i), *name);
            }
        });
    if current != param.value() {
        let steps = (E::NAMES.len() - 1).max(1) as f32;
        edit_once(ui, param, current.index() as f32 / steps);
    }
    crate::midi_learn_menu(ui, &inner.response, param);
    inner.response
}

/// One slider per parameter, in list order: a working editor with no layout
/// code. Handles the undo and redo shortcuts too.
pub fn generic_ui(ui: &mut Ui, params: &dyn Params) {
    crate::undo_shortcuts(ui.ctx(), params);
    for param in params.list() {
        param_slider(ui, param);
    }
}
