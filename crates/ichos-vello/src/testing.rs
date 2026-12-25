//! Helpers for the widgets' tests: a host that records edits, and frames of
//! input without a window or GPU.

use crate::input::Input;
use crate::text::Fonts;
use crate::ui::{Memory, Ui};
use emath::Pos2;
use ichos_core::{GuiHost, ParamMarks};
use ichos_params::{FloatParam, FloatRange, Param};
use std::sync::Mutex;

/// Records the edits widgets send, and applies them.
#[derive(Default)]
pub(crate) struct Recorder(Mutex<Vec<String>>, ParamMarks);

impl Recorder {
    /// The edits so far, emptying the record.
    pub(crate) fn take(&self) -> Vec<String> {
        std::mem::take(&mut self.0.lock().unwrap())
    }

    #[cfg(feature = "egui")]
    pub(crate) fn marks(&self) -> &ParamMarks {
        &self.1
    }
}

impl GuiHost for Recorder {
    fn param_marks(&self) -> Option<&ParamMarks> {
        Some(&self.1)
    }
    fn begin_edit(&self, _: &dyn Param) {
        self.0.lock().unwrap().push("begin".into());
    }
    fn set_param(&self, param: &dyn Param, normalized: f32) {
        param.set_normalized(normalized);
        self.0.lock().unwrap().push(format!("set {normalized:.3}"));
    }
    fn end_edit(&self, _: &dyn Param) {
        self.0.lock().unwrap().push("end".into());
    }
}

/// A test bench: the host, the UI's memory and fonts.
pub(crate) struct Bench {
    pub(crate) host: Recorder,
    memory: Memory,
    fonts: Fonts,
}

impl Bench {
    pub(crate) fn new() -> Self {
        Self {
            host: Recorder::default(),
            memory: Memory::default(),
            fonts: Fonts::new(&[]),
        }
    }

    /// Whether the pointer rests where there's a tooltip to show.
    #[cfg(feature = "egui")]
    pub(crate) fn tip_rests(&self) -> bool {
        self.memory.tip.is_resting()
    }

    /// Runs one 400×200 frame with `input`, drawing with `draw`.
    pub(crate) fn frame<R>(&mut self, input: Input, draw: impl FnOnce(&mut Ui<'_>) -> R) -> R {
        self.frame_sized(input, (400.0, 200.0), &mut vello::Scene::new(), draw)
    }

    /// Runs one `size` frame with `input`, drawing into `scene`.
    pub(crate) fn frame_sized<R>(
        &mut self,
        input: Input,
        size: (f32, f32),
        scene: &mut vello::Scene,
        draw: impl FnOnce(&mut Ui<'_>) -> R,
    ) -> R {
        let mut ui = Ui::new(
            scene,
            &input,
            &mut self.memory,
            &mut self.fonts,
            &self.host,
            size,
            1.0,
        );
        draw(&mut ui)
    }
}

impl Bench {
    /// Runs one frame with egui over it, as the editor does: `input` for the
    /// Vello widgets, `events` for egui. Returns what `draw` returned and
    /// the text egui showed.
    #[cfg(feature = "egui")]
    pub(crate) fn frame_with_egui<R>(
        &mut self,
        ctx: &egui::Context,
        input: Input,
        events: Vec<egui::Event>,
        draw: impl FnOnce(&mut Ui<'_>) -> R,
    ) -> (R, Vec<String>) {
        let raw = egui::RawInput {
            events,
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(400.0, 200.0),
            )),
            ..Default::default()
        };
        ctx.begin_pass(raw);
        let mut scene = vello::Scene::new();
        let result = {
            let mut ui = Ui::new(
                &mut scene,
                &input,
                &mut self.memory,
                &mut self.fonts,
                &self.host,
                (400.0, 200.0),
                1.0,
            );
            ui.set_egui(ctx);
            draw(&mut ui)
        };
        let mut output = ctx.end_pass();
        output.textures_delta.clear(); // headless: nothing uploads them
        let texts = output
            .shapes
            .iter()
            .flat_map(|s| texts_of(&s.shape))
            .collect();
        (result, texts)
    }
}

#[cfg(feature = "egui")]
fn texts_of(shape: &egui::Shape) -> Vec<String> {
    match shape {
        egui::Shape::Text(t) => vec![t.galley.text().to_string()],
        egui::Shape::Vec(v) => v.iter().flat_map(texts_of).collect(),
        _ => Vec::new(),
    }
}

/// A continuous parameter from -1 to 1, starting at 0 (0.5 normalized).
pub(crate) fn bipolar(id: &'static str) -> FloatParam {
    FloatParam::new(
        id,
        "Gain",
        0.0,
        FloatRange::Linear {
            min: -1.0,
            max: 1.0,
        },
    )
}

pub(crate) fn at(x: f32, y: f32) -> Input {
    Input {
        pointer: Some(Pos2::new(x, y)),
        ..Default::default()
    }
}

pub(crate) fn press(x: f32, y: f32) -> Input {
    Input {
        pressed: Some(Pos2::new(x, y)),
        primary_down: true,
        ..at(x, y)
    }
}

pub(crate) fn drag_to(x: f32, y: f32) -> Input {
    Input {
        primary_down: true,
        ..at(x, y)
    }
}

pub(crate) fn release(x: f32, y: f32) -> Input {
    Input {
        released: true,
        ..at(x, y)
    }
}

/// Renders one frame of `size` logical pixels, at twice that, and saves it
/// as `target/vello-snapshots/<name>.png`. Returns false, saving nothing,
/// without a GPU.
pub(crate) fn snapshot(name: &str, size: (u32, u32), draw: impl FnOnce(&mut Ui<'_>)) -> bool {
    let Some(shot) = crate::offscreen::render(size, 2.0, crate::Theme::default(), draw) else {
        return false;
    };
    let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target/vello-snapshots");
    std::fs::create_dir_all(&dir).expect("snapshot folder");
    shot.save_png(&dir.join(format!("{name}.png")))
        .expect("snapshot written");
    true
}
