//! A preset bar for editors: browse, search, compare, save and delete presets.

use crate::gui_host;
use egui::{Color32, Popup, PopupCloseBehavior, Pos2, Response, Sense, Shape, Ui, Vec2};
use ichos_core::preset::{PresetSource, parse_tags};
use ichos_core::{
    GuiHost, PluginState, PresetError, PresetFilter, PresetLibrary, Randomize, randomize,
};
use ichos_params::Params;

type Done = Option<Result<(), PresetError>>;

/// What the preset controls act on.
struct Target<'a> {
    params: &'a dyn Params,
    host: &'a dyn GuiHost,
    state: Option<&'a dyn PluginState>,
}

/// The save form's fields, while it's open.
#[derive(Debug, Default)]
struct SaveForm {
    name: String,
    category: String,
    tags: String,
}

/// The editor's preset controls: `‹ ›`, the preset's name (with `*` once the
/// sound has been edited), which opens a browser, an A/B switch, Save and
/// Delete. Keep it in the editor's state so it survives between frames.
///
/// The browser finds presets by words, category, tags and favourites, and
/// stays open while you try them; `‹ ›` and the up and down keys step through
/// what it found. A/B switches between two sounds, each with its own edits;
/// the browser can also glide between them, and make up new ones by chance.
#[derive(Debug)]
pub struct PresetBar {
    library: PresetLibrary,
    filter: PresetFilter,
    saving: Option<SaveForm>,
    /// The last error, shown until the next action.
    message: Option<String>,
    /// The [`PresetSync`](ichos_core::PresetSync) change last seen.
    seen: u64,
    /// The browser was open last frame.
    browsing: bool,
    randomize: Randomize,
    /// IDs the editor asked to lock.
    lock: Vec<String>,
    /// The locks are set once, when the parameters are first seen.
    loudness_locked: bool,
    show_locks: bool,
}

impl PresetBar {
    pub fn new(library: PresetLibrary) -> Self {
        Self {
            library,
            filter: PresetFilter::default(),
            saving: None,
            message: None,
            seen: 0,
            browsing: false,
            randomize: Randomize::default(),
            lock: Vec::new(),
            loudness_locked: false,
            show_locks: false,
        }
    }

    /// Locks parameters, by ID, so **Randomise** leaves them alone. Anything
    /// with "output", "volume" or "master" in its name is locked anyway. The
    /// user can unlock them.
    pub fn with_locked(mut self, ids: &[&str]) -> Self {
        self.lock.extend(ids.iter().map(|id| id.to_string()));
        self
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
        if !self.loudness_locked {
            self.randomize.lock_loudness(params);
            let named = self.lock.iter().filter_map(|id| params.find(id));
            self.randomize.locked.extend(named.map(|p| p.hash()));
            self.loudness_locked = true;
        }
        let on = Target {
            params,
            host: &*host,
            state,
        };
        let mut done: Done = None;
        let mut list_changed = false;
        ui.horizontal(|ui| {
            for (arrow, step, hint) in [("‹", -1, "Previous preset"), ("›", 1, "Next preset")] {
                if ui.small_button(arrow).on_hover_text(hint).clicked() {
                    done = Some(self.step(step, &on));
                }
            }
            let title = match self.library.current_name() {
                Some(name) if self.library.is_modified(params) => format!("{name} *"),
                Some(name) => name.to_string(),
                None => "No preset".to_string(),
            };
            let name = ui.scope(|ui| {
                ui.set_max_width(180.0);
                let size = Vec2::new(180.0, ui.spacing().interact_size.y);
                ui.add(egui::Button::new(title).truncate().min_size(size))
            });
            let popup = Popup::menu(&name.inner)
                .width(300.0)
                .close_behavior(PopupCloseBehavior::CloseOnClickOutside);
            let opened = popup.is_open();
            if popup.show(|ui| self.browser(ui, &on, &mut done)).is_none() {
                self.library.morph_end(params, on.host);
            }
            self.browsing = opened;

            let slot = self.library.compare_slot();
            let compare = ui.small_button(slot.name()).on_hover_text(format!(
                "Playing sound {}. Click to compare with {}",
                slot.name(),
                slot.other().name()
            ));
            if compare.clicked() {
                done = Some(self.library.compare_switch(params, on.host, state));
            }

            let current = self.library.current().map(|i| &self.library.entries()[i]);
            if ui.button("Save…").clicked() {
                self.saving = Some(current.map_or_else(SaveForm::default, |e| SaveForm {
                    name: e.preset.name.clone(),
                    category: e.preset.category.clone(),
                    tags: e.preset.tags.join(", "),
                }));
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
                    done = Some(self.library.delete(i));
                    list_changed = true;
                }
            }
        });
        if let Some(form) = &mut self.saving {
            let mut save = false;
            let mut cancel = false;
            ui.horizontal(|ui| {
                ui.label("Name");
                let field = ui.add(egui::TextEdit::singleline(&mut form.name).desired_width(130.0));
                ui.label("Category");
                ui.add(egui::TextEdit::singleline(&mut form.category).desired_width(80.0));
                ui.label("Tags");
                ui.add(
                    egui::TextEdit::singleline(&mut form.tags)
                        .desired_width(120.0)
                        .hint_text("dark, slow"),
                );
                save = ui.button("Save").clicked()
                    || (field.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)));
                cancel = ui.button("Cancel").clicked();
            });
            if save {
                let tags = parse_tags(&form.tags);
                let saved = self.library.save_tagged(
                    &form.name,
                    &form.category,
                    Some(&tags),
                    params,
                    state,
                );
                if saved.is_ok() {
                    self.saving = None;
                    list_changed = true;
                }
                done = Some(saved);
            } else if cancel {
                self.saving = None;
            }
        }
        if let Some(result) = done {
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

    /// The next or previous preset among those the browser shows.
    fn step(&mut self, step: isize, on: &Target<'_>) -> Result<(), PresetError> {
        let found = self.library.search(&self.filter);
        self.library
            .step_in(&found, step, on.params, on.host, on.state)
    }

    /// What the preset's name opens.
    fn browser(&mut self, ui: &mut Ui, on: &Target<'_>, done: &mut Done) {
        let key = |ui: &mut Ui, key| ui.input_mut(|i| i.consume_key(egui::Modifiers::NONE, key));
        for (pressed, step) in [
            (key(ui, egui::Key::ArrowUp), -1),
            (key(ui, egui::Key::ArrowDown), 1),
        ] {
            if pressed {
                *done = Some(self.step(step, on));
            }
        }
        ui.horizontal(|ui| {
            let stars = star(ui, self.filter.favourites).on_hover_text("Only favourites");
            if stars.clicked() {
                self.filter.favourites = !self.filter.favourites;
            }
            let search = ui.add(
                egui::TextEdit::singleline(&mut self.filter.text)
                    .hint_text("Search")
                    .align(egui::Align2::LEFT_CENTER)
                    .desired_width(f32::INFINITY),
            );
            if !self.browsing {
                search.request_focus();
            }
        });
        let categories = self.library.categories();
        if categories.len() > 1 {
            ui.horizontal_wrapped(|ui| {
                let all = self.filter.category.is_none();
                if ui.selectable_label(all, "All").clicked() {
                    self.filter.category = None;
                }
                for category in categories {
                    let on = self.filter.category.as_ref() == Some(&category);
                    if ui.selectable_label(on, &category).clicked() {
                        self.filter.category = (!on).then_some(category);
                    }
                }
            });
        }
        let tags = self.library.tags();
        if !tags.is_empty() {
            egui::ScrollArea::vertical()
                .id_salt("ichos-preset-tags")
                .max_height(64.0)
                .show(ui, |ui| {
                    ui.horizontal_wrapped(|ui| {
                        for tag in tags {
                            let on = self.filter.tags.contains(&tag);
                            let text = egui::RichText::new(&tag).small();
                            if ui.selectable_label(on, text).clicked() {
                                self.filter.toggle_tag(&tag);
                            }
                        }
                    });
                });
        }
        ui.separator();
        self.list(ui, on, done);
        ui.separator();
        ui.horizontal(|ui| self.morph(ui, on));
        ui.horizontal(|ui| self.randomizer(ui, on));
        if self.show_locks {
            self.locks(ui, on.params);
        }
    }

    /// Making the two sounds the same, and gliding between them.
    fn morph(&mut self, ui: &mut Ui, on: &Target<'_>) {
        let slot = self.library.compare_slot();
        let copy = format!("Copy {} to {}", slot.name(), slot.other().name());
        if ui
            .button(copy)
            .on_hover_text("Make the other sound the same as this one")
            .clicked()
        {
            self.library.compare_copy(on.params, on.state);
        }
        let position = self.library.morph_position(on.params);
        ui.label("Morph A");
        let mut t = position.unwrap_or(0.0);
        let slider = egui::Slider::new(&mut t, 0.0..=1.0).show_value(false);
        let slider = ui
            .add_enabled(position.is_some(), slider)
            .on_hover_text("Glide between the two sounds")
            .on_disabled_hover_text("Click A in the bar for a second sound to glide to");
        ui.label("B");
        if slider.changed() {
            self.library.morph_to(t, on.params, on.host);
        }
        if !slider.dragged() {
            self.library.morph_end(on.params, on.host);
        }
    }

    fn randomizer(&mut self, ui: &mut Ui, on: &Target<'_>) {
        if ui
            .button("Randomise")
            .on_hover_text("Move the knobs by chance")
            .clicked()
        {
            let time = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH);
            let seed = time.map_or(0, |t| t.as_nanos() as u64);
            randomize(on.params, on.host, &self.randomize, seed);
            self.message = None;
        }
        let mut percent = self.randomize.amount * 100.0;
        let amount = egui::Slider::new(&mut percent, 1.0..=100.0)
            .fixed_decimals(0)
            .suffix("%");
        if ui
            .add(amount)
            .on_hover_text("How far from this sound")
            .changed()
        {
            self.randomize.amount = percent / 100.0;
        }
        let locks = match self.randomize.locked.len() {
            0 => "Locks".to_string(),
            n => format!("Locks ({n})"),
        };
        let locks = ui.selectable_label(self.show_locks, locks);
        if locks.on_hover_text("Knobs to leave alone").clicked() {
            self.show_locks = !self.show_locks;
        }
    }

    /// Every parameter, ticked if it's locked.
    fn locks(&mut self, ui: &mut Ui, params: &dyn Params) {
        egui::ScrollArea::vertical()
            .id_salt("ichos-preset-locks")
            .max_height(120.0)
            .auto_shrink([false, true])
            .show(ui, |ui| {
                for p in params.list() {
                    if p.id() == ichos_core::BYPASS_ID {
                        continue;
                    }
                    let mut locked = self.randomize.locked.contains(&p.hash());
                    if ui.checkbox(&mut locked, p.name()).changed() {
                        if locked {
                            self.randomize.locked.insert(p.hash());
                        } else {
                            self.randomize.locked.remove(&p.hash());
                        }
                    }
                }
            });
    }

    /// The presets found, by category.
    fn list(&mut self, ui: &mut Ui, on: &Target<'_>, done: &mut Done) {
        let found = self.library.search(&self.filter);
        if found.is_empty() {
            ui.weak(if self.library.entries().is_empty() {
                "No presets yet"
            } else {
                "No presets match"
            });
            return;
        }
        let (mut chosen, mut starred) = (None, None);
        egui::ScrollArea::vertical()
            .id_salt("ichos-preset-list")
            .max_height(260.0)
            .auto_shrink([false, true])
            .show(ui, |ui| {
                let mut group = None;
                for &i in &found {
                    let entry = &self.library.entries()[i];
                    let this = (entry.source, entry.preset.category.as_str());
                    if group != Some(this) {
                        let heading = match this {
                            (PresetSource::Factory, "") => "Factory".to_string(),
                            (PresetSource::User, "") => "User".to_string(),
                            (PresetSource::Factory, c) => format!("Factory · {c}"),
                            (PresetSource::User, c) => format!("User · {c}"),
                        };
                        ui.label(egui::RichText::new(heading).weak().small());
                        group = Some(this);
                    }
                    ui.horizontal(|ui| {
                        let favourite = self.library.is_favourite(i);
                        let hint = if favourite {
                            "Not a favourite"
                        } else {
                            "Favourite"
                        };
                        if star(ui, favourite).on_hover_text(hint).clicked() {
                            starred = Some((i, !favourite));
                        }
                        let selected = self.library.current() == Some(i);
                        let mut item = ui.selectable_label(selected, &entry.preset.name);
                        let about = about(&entry.preset);
                        if !about.is_empty() {
                            item = item.on_hover_text(about);
                        }
                        if item.clicked() {
                            chosen = Some(i);
                        }
                    });
                }
            });
        if let Some((i, favourite)) = starred {
            if let Err(e) = self.library.set_favourite(i, favourite) {
                self.message = Some(format!("couldn't keep your favourites: {e}"));
            }
        }
        if let Some(i) = chosen {
            *done = Some(self.library.load(i, on.params, on.host, on.state));
        }
    }
}

/// A preset's comment, tags and author, on a line each.
fn about(preset: &ichos_core::Preset) -> String {
    let author = match preset.author.as_str() {
        "" => String::new(),
        author => format!("by {author}"),
    };
    let lines = [preset.comment.clone(), preset.tags.join(", "), author];
    let lines: Vec<String> = lines.into_iter().filter(|l| !l.is_empty()).collect();
    lines.join("\n")
}

/// A star to click, filled when `on`. Drawn, since a skin's font may not have
/// one.
fn star(ui: &mut Ui, on: bool) -> Response {
    let size = Vec2::splat(ui.spacing().interact_size.y.min(18.0));
    let (rect, response) = ui.allocate_exact_size(size, Sense::click());
    let visuals = ui.style().interact(&response);
    let color = if on {
        Color32::from_rgb(240, 190, 70)
    } else {
        visuals.fg_stroke.color.gamma_multiply(0.6)
    };
    let radius = rect.width() * 0.42;
    let point = |i: usize| {
        let r = if i % 2 == 0 { radius } else { radius * 0.45 };
        let angle = std::f32::consts::PI * (i as f32 / 5.0 - 0.5);
        rect.center() + r * Vec2::angled(angle)
    };
    let points: Vec<Pos2> = (0..10).map(point).collect();
    if on {
        let mut mesh = egui::Mesh::default();
        mesh.colored_vertex(rect.center(), color);
        for (i, &p) in points.iter().enumerate() {
            mesh.colored_vertex(p, color);
            mesh.add_triangle(0, i as u32 + 1, (i as u32 + 1) % 10 + 1);
        }
        ui.painter().add(Shape::mesh(mesh));
    }
    let edge = egui::Stroke::new(1.0, color);
    ui.painter().add(Shape::closed_line(points, edge));
    response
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
    fn the_browser_finds_loads_and_stays_open() {
        let range = FloatRange::Linear {
            min: 0.0,
            max: 10.0,
        };
        let p = P {
            level: FloatParam::new("level", "Level", 5.0, range),
        };
        let preset = |name: &str, tags: &str, v: u32| {
            Preset::parse(&format!(
                "ichos-preset 1\nname = {name}\ntags = {tags}\nichos-state 1\nlevel = {v}\n"
            ))
            .unwrap()
        };
        let mut bar = PresetBar::new(PresetLibrary::with_dir(
            None,
            vec![
                preset("Soft", "dark", 1),
                preset("Loud", "bright", 9),
                preset("Low", "dark, bass", 3),
            ],
        ));
        let ctx = egui::Context::default();
        let frame = |bar: &mut PresetBar, events: Vec<egui::Event>| {
            let screen = egui::Rect::from_min_size(Pos2::ZERO, egui::vec2(500.0, 500.0));
            let input = egui::RawInput {
                events,
                screen_rect: Some(screen),
                ..Default::default()
            };
            let mut out = ctx.run_ui(input, |ui| bar.show(ui, &p, None));
            out.textures_delta.clear(); // headless: nothing uploads them
            out
        };
        let button = |pos, pressed| egui::Event::PointerButton {
            pos,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: Default::default(),
        };
        let click = |bar: &mut PresetBar, pos: Pos2| {
            frame(bar, vec![egui::Event::PointerMoved(pos)]);
            frame(bar, vec![button(pos, true)]);
            frame(bar, vec![button(pos, false)]);
            frame(bar, Vec::new());
            frame(bar, Vec::new())
        };
        let out = frame(&mut bar, Vec::new());
        let title = find(&out, "No preset").unwrap().center();
        assert!(find(&out, "Soft").is_none());
        let out = click(&mut bar, title);
        assert!(
            ["Soft", "Loud", "Low"]
                .iter()
                .all(|n| find(&out, n).is_some())
        );

        // typing goes to the search field straight away
        frame(&mut bar, vec![egui::Event::Text("DARK".into())]);
        let out = frame(&mut bar, Vec::new());
        assert!(find(&out, "Soft").is_some() && find(&out, "Loud").is_none());

        // a click loads, and the browser stays; the down key goes on from there
        let soft = find(&out, "Soft").unwrap().center();
        let out = click(&mut bar, soft);
        assert_eq!(p.level.plain(), 1.0);
        assert!(find(&out, "Low").is_some(), "still open");
        let down = egui::Event::Key {
            key: egui::Key::ArrowDown,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: Default::default(),
        };
        frame(&mut bar, vec![down.clone()]);
        assert_eq!(p.level.plain(), 3.0, "wraps among the two found");

        // A/B: B starts the same, takes its own edit, and A comes back
        let out = frame(&mut bar, Vec::new());
        let ab = find(&out, "A").unwrap().center();
        click(&mut bar, ab);
        p.level.set_plain(7.0);
        let out = click(&mut bar, ab);
        assert_eq!(p.level.plain(), 3.0);
        assert!(find(&out, "Low").is_some() && find(&out, "A").is_some());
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

        // › in the bar wraps to A, and the DAW hears of it
        let at = find(&out, "›").unwrap().center();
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
