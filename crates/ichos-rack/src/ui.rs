//! The rack's window: devices, the plugin list, the chain and its
//! parameters, and keys to play.

use egui::{Color32, RichText, Ui};
use ichos_core::EventKind;
use ichos_host::{IsolatedScan, PluginDescription, PluginFormat, ScanFailure, standard_paths};
use ichos_rack::{Engine, Rack, Setup, device_names};
use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::sync::mpsc;

/// What a background scan finds: plugins, and files that failed.
type ScanResult = (Vec<PluginDescription>, Vec<(PathBuf, ScanFailure)>);

/// The window's state, around the engine and the rack.
pub(crate) struct App {
    pub engine: Engine,
    pub rack: Rack,
    found: Vec<PluginDescription>,
    failed: Vec<(PathBuf, ScanFailure)>,
    scanning: Option<mpsc::Receiver<ScanResult>>,
    search: String,
    sandbox_new: bool,
    outputs: Vec<String>,
    inputs: Vec<String>,
    /// Status messages, newest last.
    messages: Vec<String>,
    /// Open parameter lists, by slot position.
    open: BTreeSet<usize>,
    /// Keys held on the on-screen keyboard and the computer keyboard.
    held: BTreeSet<u8>,
    peaks: [f32; 2],
    /// Plugins the window was asked to add (added next frame, so a
    /// "loading" message shows first).
    pending: Option<(PluginDescription, bool)>,
    /// A plugin whose editor the window was asked to open.
    pub want_editor: Option<usize>,
    /// The setup file last opened or saved.
    setup: Option<PathBuf>,
}

impl App {
    pub fn new(engine: Engine, rack: Rack) -> Self {
        let (outputs, inputs) = device_names();
        let mut app = Self {
            engine,
            rack,
            found: Vec::new(),
            failed: Vec::new(),
            scanning: None,
            search: String::new(),
            sandbox_new: false,
            outputs,
            inputs,
            messages: Vec::new(),
            open: BTreeSet::new(),
            held: BTreeSet::new(),
            peaks: [0.0; 2],
            pending: None,
            setup: None,
            want_editor: None,
        };
        app.scan();
        app
    }

    /// Replaces the rack with the setup at `path`.
    pub fn open_setup(&mut self, path: &Path) {
        let setup = match Setup::open(path) {
            Ok(s) => s,
            Err(e) => return self.say(e),
        };
        let report = setup.apply(&mut self.rack, &self.engine);
        self.open.clear();
        self.say(format!(
            "opened {}: {} of {} plugins",
            path.display(),
            report.loaded,
            setup.slots.len()
        ));
        for p in report.problems {
            self.say(p);
        }
        self.setup = Some(path.to_owned());
    }

    pub fn save_setup(&mut self, path: &Path) {
        let (setup, problems) = Setup::capture(&self.rack, &self.engine);
        for p in problems {
            self.say(p);
        }
        match setup.save(path) {
            Ok(()) => {
                self.say(format!("saved {}", path.display()));
                self.setup = Some(path.to_owned());
            }
            Err(e) => self.say(e),
        }
    }

    fn setup_buttons(&mut self, ui: &mut Ui) {
        let dir = self
            .setup
            .as_ref()
            .and_then(|p| p.parent())
            .map(Path::to_owned);
        let dialog = move || {
            let d = rfd::FileDialog::new().add_filter("Rack setup", &["json"]);
            match &dir {
                Some(dir) => d.set_directory(dir),
                None => d,
            }
        };
        if ui.button("Open…").clicked()
            && let Some(path) = dialog().pick_file()
        {
            self.open_setup(&path);
        }
        let save = ui.button("Save").on_hover_text(match &self.setup {
            Some(p) => p.display().to_string(),
            None => "Save the chain, each plugin's settings and the tempo".to_owned(),
        });
        let save_as = ui.button("Save as…").clicked();
        let path = if save.clicked() && self.setup.is_some() {
            self.setup.clone()
        } else if save.clicked() || save_as {
            dialog().set_file_name("rack.json").save_file()
        } else {
            None
        };
        if let Some(path) = path {
            self.save_setup(&path);
        }
    }

    pub fn say(&mut self, message: impl Into<String>) {
        let m = message.into();
        log::info!("{m}");
        self.messages.push(m);
        if self.messages.len() > 50 {
            self.messages.remove(0);
        }
    }

    /// Finds plugins in helper processes, in the background.
    pub fn scan(&mut self) {
        let (tx, rx) = mpsc::channel();
        std::thread::spawn(move || {
            let report = IsolatedScan::new().scan(&standard_paths());
            #[allow(unused_mut)]
            let mut plugins = report.plugins;
            #[cfg(target_os = "macos")]
            plugins.extend(ichos_host::audio_units());
            plugins.sort_by_key(|p| p.name.to_lowercase());
            let _ = tx.send((plugins, report.failures));
        });
        self.scanning = Some(rx);
    }

    /// Called every frame, before drawing.
    pub fn tick(&mut self) {
        if let Some(rx) = &self.scanning
            && let Ok((found, failed)) = rx.try_recv()
        {
            self.scanning = None;
            let n = found.len();
            self.found = found;
            self.failed = failed;
            self.say(format!(
                "found {n} plugins ({} failed to scan)",
                self.failed.len()
            ));
        }
        if let Some((d, sandboxed)) = self.pending.take() {
            match self.rack.add(&self.engine, &d, sandboxed) {
                Ok(_) => self.say(format!("added {}", d.name)),
                Err(e) => self.say(format!("couldn't add {}: {e}", d.name)),
            }
        }
        let before: Vec<bool> = self
            .rack
            .slots
            .iter()
            .map(|s| s.crashed.is_some())
            .collect();
        self.rack.idle(&self.engine);
        let crashed: Vec<String> = self
            .rack
            .slots
            .iter()
            .zip(before)
            .filter(|(s, was)| s.crashed.is_some() && !was)
            .map(|(s, _)| {
                format!(
                    "{} stopped: {}",
                    s.description.name,
                    s.crashed.as_deref().unwrap_or("")
                )
            })
            .collect();
        for c in crashed {
            self.say(c);
        }
        let p = self.engine.stats.take_peaks();
        for c in 0..2 {
            self.peaks[c] = p[c].max(self.peaks[c] * 0.85);
        }
    }

    pub fn ui(&mut self, root: &mut Ui) {
        let ctx = root.ctx().clone();
        self.computer_keys(&ctx);
        egui::Panel::top("devices").show(root, |ui| self.top_bar(ui));
        egui::Panel::bottom("keys").show(root, |ui| self.bottom_bar(ui));
        egui::Panel::left("plugins")
            .resizable(true)
            .default_size(300.0)
            .show(root, |ui| self.plugin_list(ui));
        egui::CentralPanel::default().show(root, |ui| self.chain(ui));
    }

    fn top_bar(&mut self, ui: &mut Ui) {
        ui.horizontal_wrapped(|ui| {
            self.setup_buttons(ui);
            ui.separator();
            let current = self.engine.output_name().unwrap_or("none").to_owned();
            let mut chosen = None;
            ui.label("Output");
            egui::ComboBox::from_id_salt("output")
                .selected_text(&current)
                .show_ui(ui, |ui| {
                    for name in &self.outputs {
                        if ui.selectable_label(*name == current, name).clicked() {
                            chosen = Some(name.clone());
                        }
                    }
                });
            if let Some(name) = chosen
                && let Err(e) = self.engine.open_output(Some(&name), None)
            {
                self.say(e);
            }
            let current = self.engine.input_name().unwrap_or("none").to_owned();
            let mut chosen = None;
            ui.label("Input");
            egui::ComboBox::from_id_salt("input")
                .selected_text(&current)
                .show_ui(ui, |ui| {
                    if ui.selectable_label(current == "none", "none").clicked() {
                        chosen = Some(None);
                    }
                    for name in &self.inputs {
                        if ui.selectable_label(*name == current, name).clicked() {
                            chosen = Some(Some(name.clone()));
                        }
                    }
                });
            if let Some(name) = chosen
                && let Err(e) = self.engine.open_input(name.as_deref())
            {
                self.say(e);
            }
            let midi = self.engine.midi_names().count();
            if ui
                .button(format!("MIDI: {midi} in"))
                .on_hover_text(self.engine.midi_names().collect::<Vec<_>>().join("\n"))
                .clicked()
            {
                let n = self.engine.connect_midi();
                self.say(format!("{n} MIDI inputs connected"));
            }
            ui.separator();
            let (mut tempo, mut playing) = {
                let core = self.engine.lock();
                (
                    core.transport.tempo.unwrap_or(120.0),
                    core.transport.playing,
                )
            };
            let t = ui.add(
                egui::DragValue::new(&mut tempo)
                    .range(20.0..=300.0)
                    .speed(0.5)
                    .suffix(" BPM"),
            );
            let label = if playing { "Stop" } else { "Play" };
            let p = ui.toggle_value(&mut playing, label);
            if t.changed() || p.changed() {
                let mut core = self.engine.lock();
                core.transport.tempo = Some(tempo);
                core.transport.playing = playing;
            }
            ui.separator();
            let rate = self.engine.lock().sample_rate;
            let latency = self.rack.latency(&self.engine);
            let missed = self
                .engine
                .stats
                .missed
                .load(std::sync::atomic::Ordering::Relaxed);
            ui.label(format!(
                "CPU {:.0}%   latency {:.1} ms   {} Hz{}",
                self.engine.stats.cpu() * 100.0,
                latency as f64 * 1000.0 / rate,
                rate,
                if missed > 0 {
                    format!("   {missed} buffers missed")
                } else {
                    String::new()
                }
            ));
        });
    }

    fn plugin_list(&mut self, ui: &mut Ui) {
        ui.horizontal(|ui| {
            ui.heading("Plugins");
            if self.scanning.is_some() {
                ui.spinner();
            } else if ui.small_button("Rescan").clicked() {
                self.scan();
            }
        });
        ui.add(egui::TextEdit::singleline(&mut self.search).hint_text("Search"));
        ui.checkbox(&mut self.sandbox_new, "Add in their own process")
            .on_hover_text(
                "A plugin that crashes then only goes silent. Its editor can't be shown.",
            );
        if !self.failed.is_empty() {
            ui.collapsing(format!("{} couldn't be scanned", self.failed.len()), |ui| {
                for (path, why) in &self.failed {
                    ui.label(RichText::new(format!("{}: {why}", path.display())).small());
                }
            });
        }
        ui.separator();
        let words: Vec<String> = self
            .search
            .to_lowercase()
            .split_whitespace()
            .map(str::to_owned)
            .collect();
        egui::ScrollArea::vertical().show(ui, |ui| {
            for d in &self.found {
                let hay = format!("{} {} {:?}", d.name, d.vendor, d.format).to_lowercase();
                if !words.iter().all(|w| hay.contains(w)) {
                    continue;
                }
                let label = format!("{}  ·  {}  ·  {}", d.name, d.vendor, format_name(d.format));
                let r = ui
                    .add(egui::Button::new(label).frame(false).truncate())
                    .on_hover_text(format!("{}\nDouble-click to add", d.id));
                if r.double_clicked() {
                    self.pending = Some((d.clone(), self.sandbox_new));
                    self.messages.push(format!("loading {}…", d.name));
                }
            }
        });
    }

    fn chain(&mut self, ui: &mut Ui) {
        ui.heading("Chain");
        if self.rack.slots.is_empty() {
            ui.label("Double-click a plugin on the left to add it. Audio runs from the input, down the chain, to the output.");
            return;
        }
        egui::ScrollArea::vertical().show(ui, |ui| {
            let n = self.rack.slots.len();
            let mut action = None;
            for i in 0..n {
                egui::Frame::group(ui.style()).show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    let s = &self.rack.slots[i];
                    ui.horizontal(|ui| {
                        let open = self.open.contains(&i);
                        if ui
                            .small_button(if open { "Hide" } else { "Params" })
                            .clicked()
                        {
                            action = Some(Action::Toggle(i));
                        }
                        ui.label(RichText::new(&s.description.name).strong());
                        ui.label(
                            RichText::new(format!(
                                "{} · {}",
                                s.description.vendor,
                                format_name(s.description.format)
                            ))
                            .weak(),
                        );
                        if s.sandboxed {
                            ui.label(
                                RichText::new("own process")
                                    .small()
                                    .color(Color32::LIGHT_BLUE),
                            );
                        }
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            if ui.small_button("Remove").clicked() {
                                action = Some(Action::Remove(i));
                            }
                            if ui
                                .add_enabled(i + 1 < n, egui::Button::new("Down").small())
                                .clicked()
                            {
                                action = Some(Action::Move(i, i + 1));
                            }
                            if ui
                                .add_enabled(i > 0, egui::Button::new("Up").small())
                                .clicked()
                            {
                                action = Some(Action::Move(i, i - 1));
                            }
                            if s.has_editor && !s.sandboxed && ui.small_button("Editor").clicked() {
                                action = Some(Action::Editor(i));
                            }
                            let mut bypassed = s.bypassed;
                            if ui.toggle_value(&mut bypassed, "Bypass").changed() {
                                action = Some(Action::Bypass(i, bypassed));
                            }
                        });
                    });
                    if let Some(why) = &s.crashed {
                        ui.horizontal(|ui| {
                            ui.colored_label(Color32::LIGHT_RED, format!("Stopped: {why}"));
                            if ui.button("Restart").clicked() {
                                action = Some(Action::Restart(i));
                            }
                        });
                    }
                    if self.open.contains(&i) {
                        self.params(ui, i);
                    }
                });
            }
            match action {
                Some(Action::Toggle(i)) => {
                    if !self.open.remove(&i) {
                        self.open.insert(i);
                    }
                }
                Some(Action::Remove(i)) => {
                    let name = self.rack.slots[i].description.name.clone();
                    self.rack.remove(&self.engine, i);
                    self.open = self
                        .open
                        .iter()
                        .filter(|&&k| k != i)
                        .map(|&k| if k > i { k - 1 } else { k })
                        .collect();
                    self.say(format!("removed {name}"));
                }
                Some(Action::Move(a, b)) => {
                    self.rack.move_slot(&self.engine, a, b);
                    let (oa, ob) = (self.open.remove(&a), self.open.remove(&b));
                    if oa {
                        self.open.insert(b);
                    }
                    if ob {
                        self.open.insert(a);
                    }
                }
                Some(Action::Editor(i)) => self.want_editor = Some(i),
                Some(Action::Bypass(i, on)) => self.rack.set_bypass(&self.engine, i, on),
                Some(Action::Restart(i)) => {
                    self.rack.restart(&self.engine, i);
                    self.say(format!("restarted {}", self.rack.slots[i].description.name));
                }
                None => {}
            }
        });
    }

    fn params(&mut self, ui: &mut Ui, i: usize) {
        let count = self.rack.slots[i].params.len();
        if count == 0 {
            ui.label(RichText::new("No parameters").weak());
            return;
        }
        egui::Grid::new(("params", i))
            .num_columns(3)
            .striped(true)
            .show(ui, |ui| {
                for k in 0..count {
                    let (name, steps, mut v) = {
                        let s = &self.rack.slots[i];
                        (s.params[k].name.clone(), s.params[k].steps, s.values[k])
                    };
                    ui.label(name);
                    let slider = egui::Slider::new(&mut v, 0.0..=1.0).show_value(false);
                    let slider = if steps > 0 && steps < 1000 {
                        slider.step_by(1.0 / steps as f64)
                    } else {
                        slider
                    };
                    let r = ui.add(slider);
                    if r.changed() {
                        self.rack.set_param(&self.engine, i, k, v);
                    }
                    if r.double_clicked() {
                        let default = self.rack.slots[i].params[k].default;
                        self.rack.set_param(&self.engine, i, k, default);
                    }
                    ui.label(self.rack.param_text(&self.engine, i, k).unwrap_or_default());
                    ui.end_row();
                }
            });
    }

    fn bottom_bar(&mut self, ui: &mut Ui) {
        ui.horizontal(|ui| {
            self.keyboard(ui);
            ui.vertical(|ui| {
                for (c, label) in ["L", "R"].iter().enumerate() {
                    ui.horizontal(|ui| {
                        ui.label(*label);
                        let db = 20.0 * self.peaks[c].max(1e-5).log10();
                        let fill = ((db + 60.0) / 60.0).clamp(0.0, 1.0);
                        let color = if self.peaks[c] >= 1.0 {
                            Color32::RED
                        } else {
                            Color32::from_rgb(80, 200, 120)
                        };
                        ui.add(
                            egui::ProgressBar::new(fill)
                                .desired_width(160.0)
                                .fill(color)
                                .text(if db <= -90.0 {
                                    "silent".to_owned()
                                } else {
                                    format!("{db:.0} dB")
                                }),
                        );
                    });
                }
                if let Some(m) = self.messages.last() {
                    ui.label(RichText::new(m).small());
                }
            });
        });
    }

    /// Two octaves of keys from C3; the computer keys A to K play the
    /// upper one.
    fn keyboard(&mut self, ui: &mut Ui) {
        let (white_w, white_h) = (22.0, 70.0);
        let size = egui::vec2(white_w * 14.0, white_h);
        let (rect, response) = ui.allocate_exact_size(size, egui::Sense::click_and_drag());
        let painter = ui.painter_at(rect);
        let whites = [0u8, 2, 4, 5, 7, 9, 11];
        let mut keys = Vec::new(); // (note, rect, black)
        for w in 0..14 {
            let note = 48 + 12 * (w / 7) as u8 + whites[w % 7];
            let r = egui::Rect::from_min_size(
                rect.min + egui::vec2(w as f32 * white_w, 0.0),
                egui::vec2(white_w - 1.0, white_h),
            );
            keys.push((note, r, false));
        }
        for w in 0..14 {
            if matches!(w % 7, 2 | 6) {
                continue;
            }
            let note = 48 + 12 * (w / 7) as u8 + whites[w % 7] + 1;
            let x = rect.min.x + (w as f32 + 1.0) * white_w - white_w * 0.3;
            let r = egui::Rect::from_min_size(
                egui::pos2(x, rect.min.y),
                egui::vec2(white_w * 0.6, white_h * 0.6),
            );
            keys.push((note, r, true));
        }
        // which key the pointer holds: black keys sit on top
        let pressed = response
            .is_pointer_button_down_on()
            .then(|| response.interact_pointer_pos())
            .flatten()
            .and_then(|p| {
                keys.iter()
                    .filter(|k| k.2)
                    .chain(keys.iter().filter(|k| !k.2))
                    .find(|k| k.1.contains(p))
                    .map(|k| k.0)
            });
        let mouse_note = ui
            .ctx()
            .data_mut(|d| d.get_temp::<Option<u8>>(response.id))
            .flatten();
        if mouse_note != pressed {
            if let Some(n) = mouse_note {
                self.note(n, false);
            }
            if let Some(n) = pressed {
                self.note(n, true);
            }
            ui.ctx().data_mut(|d| d.insert_temp(response.id, pressed));
        }
        for black in [false, true] {
            for (note, r, b) in &keys {
                if *b != black {
                    continue;
                }
                let lit = self.held.contains(note);
                let fill = match (black, lit) {
                    (_, true) => Color32::from_rgb(90, 170, 250),
                    (false, false) => Color32::from_gray(225),
                    (true, false) => Color32::from_gray(30),
                };
                painter.rect_filled(*r, 2.0, fill);
            }
        }
    }

    fn computer_keys(&mut self, ctx: &egui::Context) {
        if ctx.egui_wants_keyboard_input() {
            return;
        }
        use egui::Key::*;
        let map = [
            (A, 60),
            (W, 61),
            (S, 62),
            (E, 63),
            (D, 64),
            (F, 65),
            (T, 66),
            (G, 67),
            (Y, 68),
            (H, 69),
            (U, 70),
            (J, 71),
            (K, 72),
        ];
        let (down, up): (Vec<u8>, Vec<u8>) = ctx.input(|i| {
            let down = map
                .iter()
                .filter(|(k, _)| i.key_pressed(*k))
                .map(|(_, n)| *n)
                .collect();
            let up = map
                .iter()
                .filter(|(k, _)| i.key_released(*k))
                .map(|(_, n)| *n)
                .collect();
            (down, up)
        });
        for n in down {
            if !self.held.contains(&n) {
                self.note(n, true);
            }
        }
        for n in up {
            self.note(n, false);
        }
    }

    fn note(&mut self, key: u8, on: bool) {
        let event = if on {
            self.held.insert(key);
            EventKind::NoteOn {
                channel: 0,
                key,
                velocity: 0.8,
                note_id: -1,
            }
        } else {
            self.held.remove(&key);
            EventKind::NoteOff {
                channel: 0,
                key,
                velocity: 0.5,
                note_id: -1,
            }
        };
        self.engine.send(event);
    }
}

enum Action {
    Toggle(usize),
    Remove(usize),
    Move(usize, usize),
    Bypass(usize, bool),
    Restart(usize),
    Editor(usize),
}

pub(crate) fn format_name(f: PluginFormat) -> &'static str {
    match f {
        PluginFormat::Clap => "CLAP",
        PluginFormat::Vst3 => "VST3",
        PluginFormat::Lv2 => "LV2",
        PluginFormat::Au => "AU",
        _ => "?",
    }
}
