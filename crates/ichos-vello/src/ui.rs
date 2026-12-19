//! The [`Ui`] a [`VelloEditor`](crate::VelloEditor) draws with each frame.

use crate::input::Input;
use ichos_core::GuiHost;
use ichos_params::Param;
use ichos_wgpu_baseview::baseview::MouseCursor;
use std::hash::{Hash, Hasher};
use vello::Scene;
use vello::kurbo::Rect;

/// Identifies a widget from one frame to the next, so a drag that started on
/// it keeps going to it. Parameter widgets use [`Id::param`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct Id(u64);

impl Id {
    /// An id made from anything hashable, such as a name.
    pub fn new(source: impl Hash) -> Self {
        let mut hasher = std::collections::hash_map::DefaultHasher::new();
        source.hash(&mut hasher);
        // Keep clear of the parameter ids' range.
        Self(hasher.finish() & !(1 << 63))
    }

    /// The id of the widget controlling `param`. One widget per parameter
    /// is the usual case; give a second one its own [`Id::new`].
    pub fn param(param: &dyn Param) -> Self {
        Self(1 << 63 | u64::from(param.hash()))
    }
}

/// A drag in progress.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct Drag {
    pub(crate) id: Id,
    /// The pointer's height when last seen, in logical pixels.
    pub(crate) last_y: f64,
    /// The value being dragged, before any snapping to steps, in `0..=1`.
    pub(crate) raw: f32,
    /// The host gesture has begun: it starts at the first change, so a
    /// click that moves nothing sends nothing.
    pub(crate) begun: bool,
}

/// What the UI remembers between frames.
#[derive(Debug, Default)]
pub(crate) struct Memory {
    pub(crate) drag: Option<Drag>,
}

/// What a widget did this frame.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Response {
    /// Where the widget is, in logical pixels.
    pub rect: Rect,
    /// The pointer is over it.
    pub hovered: bool,
    /// It's being dragged.
    pub dragged: bool,
    /// It changed its parameter this frame.
    pub changed: bool,
}

/// A frame to draw: the scene, the editor's size, the mouse, and the host
/// that parameter edits go to.
///
/// Draw with [`scene`](Self::scene) directly, or add widgets such as
/// [`knob`](Self::knob) that draw themselves and handle the mouse.
pub struct Ui<'a> {
    scene: &'a mut Scene,
    input: &'a Input,
    memory: &'a mut Memory,
    host: &'a dyn GuiHost,
    width: f64,
    height: f64,
    scale: f64,
    cursor: MouseCursor,
}

impl std::fmt::Debug for Ui<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Ui")
            .field("width", &self.width)
            .field("height", &self.height)
            .field("scale", &self.scale)
            .field("input", self.input)
            .finish_non_exhaustive()
    }
}

impl<'a> Ui<'a> {
    pub(crate) fn new(
        scene: &'a mut Scene,
        input: &'a Input,
        memory: &'a mut Memory,
        host: &'a dyn GuiHost,
        (width, height): (f64, f64),
        scale: f64,
    ) -> Self {
        Self {
            scene,
            input,
            memory,
            host,
            width,
            height,
            scale,
            cursor: MouseCursor::Default,
        }
    }

    /// The scene to draw into, in logical pixels. It's scaled for the
    /// display afterwards.
    pub fn scene(&mut self) -> &mut Scene {
        self.scene
    }

    /// The editor's width in logical pixels.
    pub fn width(&self) -> f64 {
        self.width
    }

    /// The editor's height in logical pixels.
    pub fn height(&self) -> f64 {
        self.height
    }

    /// The whole editor as a rectangle, in logical pixels.
    pub fn rect(&self) -> Rect {
        Rect::new(0.0, 0.0, self.width, self.height)
    }

    /// Physical pixels per logical pixel (2.0 on a Retina display).
    pub fn scale(&self) -> f64 {
        self.scale
    }

    /// This frame's mouse input.
    pub fn input(&self) -> &Input {
        self.input
    }

    /// Where parameter edits go: the host (for automation) through the
    /// editor's undo history.
    pub fn host(&self) -> &dyn GuiHost {
        self.host
    }

    /// Sets the mouse cursor for this frame.
    pub fn set_cursor(&mut self, cursor: MouseCursor) {
        self.cursor = cursor;
    }

    pub(crate) fn cursor(&self) -> MouseCursor {
        self.cursor
    }

    /// The scene, input, memory and host together, for widgets that need
    /// several at once.
    pub(crate) fn parts(&mut self) -> (&mut Scene, &Input, &mut Memory, &dyn GuiHost) {
        (self.scene, self.input, self.memory, self.host)
    }

    /// Whether any widget is being dragged.
    pub fn is_dragging(&self) -> bool {
        self.memory.drag.is_some()
    }
}

impl Drop for Ui<'_> {
    fn drop(&mut self) {
        // A widget ends its own drag (and its host gesture) on release. If
        // the dragged widget wasn't drawn this frame, forget the drag anyway
        // so a later press isn't taken for it.
        if self.input.released {
            self.memory.drag = None;
        }
    }
}
