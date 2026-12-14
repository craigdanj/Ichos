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
    /// The [`PresetSync`](ichos_core::PresetSync) change last seen.
    seen: u64,
}

impl PresetBar {
    pub fn new(library: PresetLibrary) -> Self {
        Self {
            library,
            saving: None,
            message: None,
            seen: 0,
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
    ///
    /// Inside a DAW the bar follows the presets the DAW loads (from its own
    /// preset browser), and tells the DAW which preset the bar loaded and when
    /// user presets are saved or deleted.
    pub fn show(&mut self, ui: &mut Ui, params: &dyn Params, state: Option<&dyn PluginState>) {
        let host = gui_host(ui.ctx());
        if let Some(sync) = host.presets() {
            if let Some(key) = sync.changed_since(&mut self.seen) {
                self.library.select(key.as_ref(), params);
            }
        }
        let mut result = None;
        let mut list_changed = false;
        ui.horizontal(|ui| {
            if ui
                .small_button("◀")
                .on_hover_text("Previous preset")
                .clicked()
            {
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
                let current = self
                    .library
                    .current()
                    .map(|i| &self.library.entries()[i].preset);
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
                if ui
                    .button("Delete")
                    .on_hover_text("Delete this user preset")
                    .clicked()
                {
                    result = Some(self.library.delete(i));
                    list_changed = true;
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
                    list_changed = true;
                }
                result = Some(saved);
            } else if cancel {
                self.saving = None;
            }
        }
        if let Some(result) = result {
            if let (Ok(()), Some(sync)) = (&result, host.presets()) {
                let key = self
                    .library
                    .current()
                    .map(|i| self.library.entries()[i].key());
                self.seen = sync.set_current(key);
                if list_changed {
                    sync.mark_list_changed();
                }
                host.preset_changed();
            }
            self.message = result.err().map(|e| e.to_string());
        }
        if let Some(message) = &self.message {
            ui.colored_label(ui.visuals().warn_fg_color, message);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ichos_core::{Preset, PresetSync, QueuedHost};
    use ichos_params::{FloatParam, FloatRange, Param};
    use std::sync::Arc;
    use std::sync::atomic::{AtomicUsize, Ordering};

    struct P {
        level: FloatParam,
    }
    impl Params for P {
        fn list(&self) -> Vec<&dyn Param> {
            vec![&self.level]
        }
    }

    /// Where `text` was drawn last frame.
    fn find(output: &egui::FullOutput, text: &str) -> Option<egui::Rect> {
        fn walk(shape: &egui::Shape, text: &str) -> Option<egui::Rect> {
            match shape {
                egui::Shape::Text(t) if t.galley.text() == text => {
                    Some(t.galley.rect.translate(t.pos.to_vec2()))
                }
                egui::Shape::Vec(v) => v.iter().find_map(|s| walk(s, text)),
                _ => None,
            }
        }
        output.shapes.iter().find_map(|s| walk(&s.shape, text))
    }

    #[test]
    fn the_bar_follows_the_daw_and_tells_it_what_it_loaded() {
        let p = P {
            level: FloatParam::new(
                "level",
                "Level",
                5.0,
                FloatRange::Linear {
                    min: 0.0,
                    max: 10.0,
                },
            ),
        };
        let preset = |name: &str, v: u32| {
            Preset::parse(&format!(
                "ichos-preset 1\nname = {name}\nichos-state 1\nlevel = {v}\n"
            ))
            .unwrap()
        };
        let mut bar = PresetBar::new(PresetLibrary::with_dir(
            None,
            vec![preset("A", 1), preset("B", 9)],
        ));
        let sync = Arc::new(PresetSync::new());
        let notified = Arc::new(AtomicUsize::new(0));
        let n = notified.clone();
        let queued: Arc<dyn ichos_core::GuiHost> = Arc::new(
            QueuedHost::new(move || {
                n.fetch_add(1, Ordering::Relaxed);
            })
            .with_presets(sync.clone()),
        );
        let host = Arc::new(ichos_core::UndoHost::new(
            queued,
            Arc::new(ichos_core::UndoHistory::new()),
        ));
        let ctx = egui::Context::default();
        let mut frame = |events: Vec<egui::Event>| {
            let input = egui::RawInput {
                events,
                ..Default::default()
            };
            let mut out = ctx.run_ui(input, |ui| {
                crate::set_host(ui.ctx(), host.clone());
                bar.show(ui, &p, None);
            });
            out.textures_delta.clear(); // headless: nothing uploads them
            (out, bar.library().current_name().map(str::to_string))
        };
        let (_, shown) = frame(Vec::new());
        assert_eq!(shown, None);

        // the DAW loads B from its own browser (the wrapper set the values)
        p.level.set_plain(9.0);
        sync.set_current(Some(ichos_core::PresetKey {
            source: ichos_core::preset::PresetSource::Factory,
            name: "B".into(),
            path: None,
        }));
        let (out, shown) = frame(Vec::new());
        assert_eq!(shown.as_deref(), Some("B"));
        assert!(find(&out, "B").is_some(), "the bar's title");

        // ▶ in the bar wraps to A, and the DAW hears of it
        let at = find(&out, "▶").unwrap().center();
        let click = |pressed| egui::Event::PointerButton {
            pos: at,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: Default::default(),
        };
        frame(vec![egui::Event::PointerMoved(at)]);
        frame(vec![click(true)]);
        let before = notified.load(Ordering::Relaxed);
        let (_, shown) = frame(vec![click(false)]);
        assert_eq!(shown.as_deref(), Some("A"));
        assert_eq!(p.level.plain(), 1.0);
        assert_eq!(sync.current().map(|k| k.name).as_deref(), Some("A"));
        assert!(
            notified.load(Ordering::Relaxed) > before,
            "the wrapper was told"
        );
        assert!(!sync.take_list_changed(), "no user presets changed");
    }
}
