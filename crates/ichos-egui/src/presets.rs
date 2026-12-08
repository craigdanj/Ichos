//! A preset bar for editors: browse, step through, save and delete presets.

use crate::gui_host;
use egui::Ui;
use ichos_core::preset::PresetSource;
use ichos_core::{PluginState, PresetLibrary};
use ichos_params::Params;

/// The editor's preset controls: `◀ ▶`, a menu of every preset by category
/// (with `*` after the name once the sound has been edited), Save and Delete.
/// Keep it in the editor's state so it survives between frames.
#[derive(Debug)]
pub struct PresetBar {
    library: PresetLibrary,
    /// Name and category being typed into the save form, while it's open.
    saving: Option<(String, String)>,
    /// The last error, shown until the next action.
    message: Option<String>,
}

impl PresetBar {
    pub fn new(library: PresetLibrary) -> Self {
        Self {
            library,
            saving: None,
            message: None,
        }
    }

    pub fn library(&self) -> &PresetLibrary {
        &self.library
    }

    pub fn library_mut(&mut self) -> &mut PresetLibrary {
        &mut self.library
    }

    /// Draws the bar. `state` is the plugin's [`PluginState`], if presets
    /// should include it.
    pub fn show(&mut self, ui: &mut Ui, params: &dyn Params, state: Option<&dyn PluginState>) {
        let host = gui_host(ui.ctx());
        let mut result = None;
        ui.horizontal(|ui| {
            if ui.small_button("◀").on_hover_text("Previous preset").clicked() {
                result = Some(self.library.step(-1, params, &*host, state));
            }
            if ui.small_button("▶").on_hover_text("Next preset").clicked() {
                result = Some(self.library.step(1, params, &*host, state));
            }
            let title = match self.library.current_name() {
                Some(name) if self.library.is_modified(params) => format!("{name} *"),
                Some(name) => name.to_string(),
                None => "No preset".to_string(),
            };
            let mut chosen = None;
            egui::ComboBox::from_id_salt("ichos-presets")
                .selected_text(title)
                .width(180.0)
                .show_ui(ui, |ui| {
                    let mut category = None;
                    for (i, entry) in self.library.entries().iter().enumerate() {
                        let group = (entry.source, entry.preset.category.as_str());
                        if category != Some(group) {
                            let heading = match (entry.source, group.1) {
                                (PresetSource::Factory, "") => "Factory".to_string(),
                                (PresetSource::User, "") => "User".to_string(),
                                (PresetSource::Factory, c) => format!("Factory · {c}"),
                                (PresetSource::User, c) => format!("User · {c}"),
                            };
                            ui.label(egui::RichText::new(heading).weak().small());
                            category = Some(group);
                        }
                        let selected = self.library.current() == Some(i);
                        let item = ui.selectable_label(selected, &entry.preset.name);
                        let item = if entry.preset.comment.is_empty() {
                            item
                        } else {
                            item.on_hover_text(&entry.preset.comment)
                        };
                        if item.clicked() {
                            chosen = Some(i);
                        }
                    }
                    if self.library.entries().is_empty() {
                        ui.label("No presets yet");
                    }
                });
            if let Some(i) = chosen {
                result = Some(self.library.load(i, params, &*host, state));
            }
            if ui.button("Save…").clicked() {
                let current = self.library.current().map(|i| &self.library.entries()[i].preset);
                self.saving = Some((
                    current.map_or_else(String::new, |p| p.name.clone()),
                    current.map_or_else(String::new, |p| p.category.clone()),
                ));
            }
            let user = self
                .library
                .current()
                .filter(|&i| self.library.entries()[i].source == PresetSource::User);
            if let Some(i) = user {
                if ui.button("Delete").on_hover_text("Delete this user preset").clicked() {
                    result = Some(self.library.delete(i));
                }
            }
        });
        if let Some((name, category)) = &mut self.saving {
            let mut save = false;
            let mut cancel = false;
            ui.horizontal(|ui| {
                ui.label("Name");
                let field = ui.text_edit_singleline(name);
                ui.label("Category");
                ui.add(egui::TextEdit::singleline(category).desired_width(90.0));
                save = ui.button("Save").clicked()
                    || (field.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)));
                cancel = ui.button("Cancel").clicked();
            });
            if save {
                let (name, category) = (name.clone(), category.clone());
                let saved = self.library.save(&name, &category, params, state);
                if saved.is_ok() {
                    self.saving = None;
                }
                result = Some(saved);
            } else if cancel {
                self.saving = None;
            }
        }
        if let Some(result) = result {
            self.message = result.err().map(|e| e.to_string());
        }
        if let Some(message) = &self.message {
            ui.colored_label(ui.visuals().warn_fg_color, message);
        }
    }
}
