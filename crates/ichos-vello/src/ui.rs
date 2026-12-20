//! The [`Ui`] a [`VelloEditor`](crate::VelloEditor) draws with each frame.

use crate::input::Input;
use crate::text::{Align, Fonts, TextStyle};
use ichos_core::GuiHost;
use ichos_params::Param;
use ichos_wgpu_baseview::baseview::MouseCursor;
use std::hash::{Hash, Hasher};
use vello::Scene;
use vello::kurbo::{Point, Rect, Size};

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
    /// The pointer's position along the drag's axis when last seen, in
    /// logical pixels, increasing in the direction that turns the value up.
    pub(crate) last: f64,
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
    /// A widget's menu or value entry, open over the scene.
    #[cfg(feature = "egui")]
    pub(crate) popup: Option<crate::overlay::Popup>,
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
    /// A mouse button went down on it this frame.
    pub clicked: bool,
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
    fonts: &'a mut Fonts,
    host: &'a dyn GuiHost,
    #[cfg(feature = "egui")]
    egui: Option<&'a egui::Context>,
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
        fonts: &'a mut Fonts,
        host: &'a dyn GuiHost,
        (width, height): (f64, f64),
        scale: f64,
    ) -> Self {
        Self {
            scene,
            input,
            memory,
            fonts,
            host,
            #[cfg(feature = "egui")]
            egui: None,
            width,
            height,
            scale,
            cursor: MouseCursor::Default,
        }
    }

    /// Gives the frame egui's context, in the middle of its pass.
    #[cfg(feature = "egui")]
    pub(crate) fn set_egui(&mut self, ctx: &'a egui::Context) {
        self.egui = Some(ctx);
    }

    /// The egui context drawn over the scene, to add egui panels, windows,
    /// areas and [`ichos_egui`] widgets such as the preset bar. Its points
    /// are the scene's logical pixels. [`egui_in`](Self::egui_in) places
    /// egui widgets in a rectangle of the editor's layout.
    ///
    /// Panics outside an editor's frame (in a widget test, say).
    #[cfg(feature = "egui")]
    pub fn egui(&self) -> &'a egui::Context {
        self.egui
            .expect("the egui overlay runs only inside a VelloEditor's frame")
    }

    /// The egui context, if this frame has one.
    #[cfg(feature = "egui")]
    pub(crate) fn egui_ctx(&self) -> Option<&'a egui::Context> {
        self.egui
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

    /// Draws `text` with its top at `at.y`; `align` says whether `at.x` is
    /// its left edge, centre or right edge. Returns the rectangle it covers.
    pub fn text(
        &mut self,
        text: &str,
        at: impl Into<Point>,
        align: Align,
        style: &TextStyle,
    ) -> Rect {
        self.fonts.draw(self.scene, text, at.into(), align, style)
    }

    /// Draws `text` centred vertically in `rect`, and at its left edge,
    /// centre or right edge as `align` says.
    pub fn text_in(&mut self, text: &str, rect: Rect, align: Align, style: &TextStyle) -> Rect {
        let size = self.fonts.measure(text, style);
        let x = match align {
            Align::Left => rect.x0,
            Align::Center => rect.center().x,
            Align::Right => rect.x1,
        };
        let top = rect.center().y - size.height / 2.0;
        self.text(text, (x, top), align, style)
    }

    /// The size `text` takes in `style`, in logical pixels.
    pub fn text_size(&mut self, text: &str, style: &TextStyle) -> Size {
        self.fonts.measure(text, style)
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
