//! Helpers for the widgets' tests: a host that records edits, and frames of
//! input without a window or GPU.

use crate::input::Input;
use crate::text::Fonts;
use crate::ui::{Memory, Ui};
use ichos_core::GuiHost;
use ichos_params::{FloatParam, FloatRange, Param};
use std::sync::Mutex;
use vello::kurbo::Point;

/// Records the edits widgets send, and applies them.
#[derive(Default)]
pub(crate) struct Recorder(Mutex<Vec<String>>);

impl Recorder {
    /// The edits so far, emptying the record.
    pub(crate) fn take(&self) -> Vec<String> {
        std::mem::take(&mut self.0.lock().unwrap())
    }
}

impl GuiHost for Recorder {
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

    /// Runs one 400×200 frame with `input`, drawing with `draw`.
    pub(crate) fn frame<R>(&mut self, input: Input, draw: impl FnOnce(&mut Ui<'_>) -> R) -> R {
        let mut scene = vello::Scene::new();
        let mut ui = Ui::new(
            &mut scene,
            &input,
            &mut self.memory,
            &mut self.fonts,
            &self.host,
            (400.0, 200.0),
            1.0,
        );
        draw(&mut ui)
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

pub(crate) fn at(x: f64, y: f64) -> Input {
    Input {
        pointer: Some(Point::new(x, y)),
        ..Default::default()
    }
}

pub(crate) fn press(x: f64, y: f64) -> Input {
    Input {
        pressed: Some(Point::new(x, y)),
        primary_down: true,
        ..at(x, y)
    }
}

pub(crate) fn drag_to(x: f64, y: f64) -> Input {
    Input {
        primary_down: true,
        ..at(x, y)
    }
}

pub(crate) fn release(x: f64, y: f64) -> Input {
    Input {
        released: true,
        ..at(x, y)
    }
}
