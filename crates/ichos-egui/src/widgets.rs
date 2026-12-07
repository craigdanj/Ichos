use egui::{Response, Ui};
use ichos_params::{BoolParam, EnumParam, Param, ParamEnum, Params};

/// A labelled slider for any parameter. Shows the formatted value with its
/// unit, accepts typed values, and resets to the default on double-click.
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
    if response.double_clicked() {
        param.reset();
    } else if response.changed() {
        param.set_normalized(normalized);
    }
    response
}

/// A checkbox for an on/off parameter.
pub fn param_toggle(ui: &mut Ui, param: &BoolParam) -> Response {
    let mut on = param.value();
    let response = ui.checkbox(&mut on, param.name());
    if response.changed() {
        param.set(on);
    }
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
        param.set(current);
    }
    inner.response
}

/// One slider per parameter, in list order: a working editor with no layout code.
pub fn generic_ui(ui: &mut Ui, params: &dyn Params) {
    for param in params.list() {
        param_slider(ui, param);
    }
}
