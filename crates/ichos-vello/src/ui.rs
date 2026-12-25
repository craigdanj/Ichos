//! The [`Ui`] a [`VelloEditor`](crate::VelloEditor) draws with each frame.

use crate::access::{AccessAction, Description};
use crate::input::Input;
use crate::paint::Painter;
use crate::text::{Fonts, TextStyle};
use crate::theme::Theme;
use emath::{Align2, Pos2, Rect, Vec2};
use ichos_core::GuiHost;
use ichos_params::Param;
use ichos_wgpu_baseview::baseview::MouseCursor;
use std::hash::{Hash, Hasher};
use vello::Scene;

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

    /// This id combined with `source`, for a widget's parts.
    pub fn with(self, source: impl Hash) -> Self {
        Self::new((self.0, source))
    }

    /// The id of the widget controlling `param`. One widget per parameter
    /// is the usual case; give a second one its own [`Id::new`].
    pub fn param(param: &dyn Param) -> Self {
        Self(1 << 63 | u64::from(param.hash()))
    }

    #[cfg(feature = "accessibility")]
    pub(crate) fn raw(self) -> u64 {
        self.0
    }

    #[cfg(feature = "accessibility")]
    pub(crate) fn from_raw(raw: u64) -> Self {
        Self(raw)
    }
}

/// A drag in progress.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct Drag {
    pub(crate) id: Id,
    /// The pointer's position along the drag's axis when last seen, in
    /// logical pixels, increasing in the direction that turns the value up.
    pub(crate) last: f32,
    /// The value being dragged, before any snapping to steps, in `0..=1`.
    pub(crate) raw: f32,
    /// The host gesture has begun: it starts at the first change, so a
    /// click that moves nothing sends nothing.
    pub(crate) begun: bool,
    /// Where the press that started it landed.
    pub(crate) origin: Pos2,
    /// The pointer when last seen.
    pub(crate) pos: Pos2,
}

/// What the pointer did to an area this frame: see [`Ui::drag_area`].
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct PointerDrag {
    /// The pointer is over it and nothing else is being dragged.
    pub hovered: bool,
    /// A press landed on it this frame, starting a drag.
    pub started: bool,
    /// That press was the second of a double-click.
    pub double_clicked: bool,
    /// It's being dragged (including the frame the drag starts and ends).
    pub dragging: bool,
    /// The button came up this frame, ending its drag.
    pub stopped: bool,
    /// Where the pointer is.
    pub pos: Option<Pos2>,
    /// Where the press that started the drag landed.
    pub origin: Option<Pos2>,
    /// How far the pointer moved since the last frame, while dragged.
    pub delta: Vec2,
}

/// What the UI remembers between frames.
#[derive(Debug, Default)]
pub(crate) struct Memory {
    pub(crate) drag: Option<Drag>,
    /// The theme widgets draw with.
    pub(crate) theme: Theme,
    /// Widgets' own state from frame to frame (a list's scroll position,
    /// say), by id.
    pub(crate) state: std::collections::HashMap<Id, Box<dyn std::any::Any + Send>>,
    /// A widget's menu or value entry, open over the scene.
    #[cfg(feature = "egui")]
    pub(crate) popup: Option<crate::overlay::Popup>,
    /// Keep every key press from the window behind the editor.
    pub(crate) capture_keys: bool,
    /// Keyboard focus and what widgets told screen readers.
    pub(crate) access: crate::access::AccessState,
    /// The tooltip asked for this frame, and how long its area's been hovered.
    pub(crate) tip: crate::tooltip::TipState,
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
    /// It changed its value this frame.
    pub changed: bool,
    /// A mouse button went down on it this frame.
    pub clicked: bool,
}

impl Response {
    /// A response for `rect` where nothing happened.
    pub fn new(rect: Rect) -> Self {
        Self {
            rect,
            hovered: false,
            dragged: false,
            changed: false,
            clicked: false,
        }
    }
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
    /// Where the panel's origin is in egui's points.
    #[cfg(feature = "egui")]
    egui_offset: emath::Vec2,
    width: f32,
    height: f32,
    scale: f32,
    cursor: MouseCursor,
    /// Made by [`beneath`](Ui::beneath) for part of a frame: the frame's
    /// own `Ui` does the end-of-frame work.
    nested: bool,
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
        (width, height): (f32, f32),
        scale: f32,
    ) -> Self {
        memory.access.begin(&input.keys, input.pressed.is_some());
        Self {
            scene,
            input,
            memory,
            fonts,
            host,
            #[cfg(feature = "egui")]
            egui: None,
            #[cfg(feature = "egui")]
            egui_offset: emath::Vec2::ZERO,
            width,
            height,
            scale,
            cursor: MouseCursor::Default,
            nested: false,
        }
    }

    /// Gives the frame egui's context, in the middle of its pass.
    #[cfg(feature = "egui")]
    pub(crate) fn set_egui(&mut self, ctx: &'a egui::Context) {
        self.egui = Some(ctx);
    }

    /// Where the panel's origin is in egui's points, when a scaled panel is
    /// centred in a window of another shape.
    #[cfg(feature = "egui")]
    pub(crate) fn set_egui_offset(&mut self, offset: emath::Vec2) {
        self.egui_offset = offset;
    }

    /// Where the panel's origin is in egui's points.
    #[cfg(feature = "egui")]
    pub(crate) fn egui_offset(&self) -> emath::Vec2 {
        self.egui_offset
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

    /// The egui context, if this frame has one: an
    /// [offscreen render](crate::offscreen) has none.
    #[cfg(feature = "egui")]
    pub fn egui_ctx(&self) -> Option<&'a egui::Context> {
        self.egui
    }

    /// The scene to draw into, in logical pixels. It's scaled for the
    /// display afterwards.
    pub fn scene(&mut self) -> &mut Scene {
        self.scene
    }

    /// A painter for the scene, with circles, gradients, shadows and text
    /// in egui's types. Skins draw with one.
    pub fn painter(&mut self) -> Painter<'_> {
        Painter::new(self.scene, self.fonts)
    }

    /// The theme widgets draw with.
    pub fn theme(&self) -> &Theme {
        &self.memory.theme
    }

    /// Whether the editor keeps every key press for itself, from the next
    /// key on. Off by default: keys the editor doesn't need for a text field
    /// go on to the host, so a DAW's shortcuts keep working. In a standalone
    /// app (see [`GuiHost::is_standalone`](ichos_core::GuiHost::is_standalone))
    /// the editor keeps them all anyway, so the system plays no alert for
    /// keys nobody handled; turn this on where an app's host doesn't say so.
    pub fn capture_keys(&mut self, on: bool) {
        self.memory.capture_keys = on;
    }

    /// Changes the theme, from this frame on. The editor starts with
    /// [`VelloEditor::with_theme`](crate::VelloEditor::with_theme)'s.
    pub fn set_theme(&mut self, theme: Theme) {
        self.memory.theme = theme;
    }

    /// Draws with `theme` inside `add`, then goes back to the editor's theme:
    /// one panel in another palette or skin.
    pub fn with_theme<R>(&mut self, theme: Theme, add: impl FnOnce(&mut Ui<'_>) -> R) -> R {
        let outer = std::mem::replace(&mut self.memory.theme, theme);
        let result = add(self);
        self.memory.theme = outer;
        result
    }

    /// The editor's width in logical pixels.
    pub fn width(&self) -> f32 {
        self.width
    }

    /// The editor's height in logical pixels.
    pub fn height(&self) -> f32 {
        self.height
    }

    /// The whole editor as a rectangle, in logical pixels.
    pub fn rect(&self) -> Rect {
        Rect::from_min_size(Pos2::ZERO, Vec2::new(self.width, self.height))
    }

    /// Physical pixels per logical pixel (2.0 on a Retina display).
    pub fn scale(&self) -> f32 {
        self.scale
    }

    /// A widget's state from earlier frames, by its id: `T::default()` the
    /// first time.
    pub fn state<T: Default + Send + 'static>(&mut self, id: Id) -> &mut T {
        let slot = self
            .memory
            .state
            .entry(id)
            .or_insert_with(|| Box::new(T::default()));
        if !slot.is::<T>() {
            *slot = Box::new(T::default());
        }
        slot.downcast_mut().expect("just checked")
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

    /// Tells screen readers what the widget `id` in `rect` is, and makes it
    /// a stop for Tab if it's [focusable](Description::focusable). Call it
    /// every frame the widget is drawn. Returns what the keyboard or a
    /// screen reader asked of the widget since the last frame: apply them.
    /// See [`crate::access`].
    pub fn describe(&mut self, id: Id, rect: Rect, description: Description) -> Vec<AccessAction> {
        self.memory.access.describe(id, rect, description)
    }

    /// Whether `id` has keyboard focus (with Tab, or a screen reader's).
    /// The built-in widgets outline themselves; your own can too.
    pub fn has_focus(&self, id: Id) -> bool {
        self.memory.access.focus == Some(id)
    }

    /// Gives `id` keyboard focus, as a click on it does, without outlining
    /// it. Call it when your own widget is pressed.
    pub fn take_focus(&mut self, id: Id) {
        self.memory.access.pressed(id);
    }

    /// Whether `id` has the focus and is outlined for it.
    pub(crate) fn shows_focus(&self, id: Id) -> bool {
        self.memory.access.shows_focus(id)
    }

    pub(crate) fn memory_mut(&mut self) -> &mut Memory {
        self.memory
    }

    /// The scene, input, memory and host together, for widgets that need
    /// several at once.
    pub(crate) fn parts(&mut self) -> (&mut Scene, &Input, &mut Memory, &dyn GuiHost) {
        (self.scene, self.input, self.memory, self.host)
    }

    /// Draws `text` placed by `anchor` relative to `pos`:
    /// [`Align2::LEFT_TOP`] puts its top-left corner there,
    /// [`Align2::CENTER_CENTER`] centres it. Returns the rectangle it covers.
    pub fn text(&mut self, pos: Pos2, anchor: Align2, text: &str, style: &TextStyle) -> Rect {
        self.painter().text(pos, anchor, text, style)
    }

    /// Draws `text` in `rect`, placed by `align`: [`Align2::LEFT_CENTER`]
    /// against its left edge, centred vertically, and so on.
    pub fn text_in(&mut self, rect: Rect, align: Align2, text: &str, style: &TextStyle) -> Rect {
        self.text(align.pos_in_rect(&rect), align, text, style)
    }

    /// The size `text` takes in `style`, in logical pixels.
    pub fn text_size(&mut self, text: &str, style: &TextStyle) -> Vec2 {
        self.fonts.measure(text, style)
    }

    /// The pointer is over `rect` and no other widget is being dragged.
    pub fn hovers(&self, rect: Rect) -> bool {
        self.input.pointer.is_some_and(|p| rect.contains(p)) && self.memory.drag.is_none()
    }

    /// Shows `text` in a box by the pointer once it has rested on `rect` for
    /// a moment, over everything else, until it leaves or a button goes
    /// down. Ask every frame, like drawing; when several areas ask, the
    /// last one wins, so ask for a small area after the larger one it sits
    /// in. Widgets take theirs with their own `tooltip` builder.
    pub fn tooltip(&mut self, rect: Rect, text: impl Into<String>) {
        if self.hovers(rect) {
            self.memory.tip.request = Some((rect, text.into()));
        }
    }

    /// The primary button went down in `rect` this frame.
    pub fn pressed_in(&self, rect: Rect) -> bool {
        self.input.pressed.is_some_and(|p| rect.contains(p)) && self.memory.drag.is_none()
    }

    /// For a widget of your own bound to `param`: a right-click in `rect`
    /// opens the parameter's menu (type a value, reset to default, MIDI
    /// learn), as on the built-in widgets, and the widget is outlined while
    /// MIDI learn waits for a controller. Small dots in its top corners show
    /// when the DAW automates it or has it on a hardware control. Call it after handling the mouse.
    /// Without the `egui` feature it does nothing.
    pub fn param_menu(&mut self, param: &dyn Param, rect: Rect) {
        #[cfg(feature = "egui")]
        crate::overlay::param_popup(self, param, Id::param(param), rect, None);
        #[cfg(not(feature = "egui"))]
        let _ = (param, rect);
    }

    /// Draws `add` with the pointer hidden wherever it is over one of
    /// `covers`: dialogs, menus or other panels drawn afterwards, on top,
    /// so the widgets under them don't react to the mouse. While a widget
    /// is being dragged the pointer isn't hidden, so a drag carries on
    /// over a cover.
    ///
    /// ```no_run
    /// # fn f(ui: &mut ichos_vello::Ui, dialog: ichos_vello::Rect) {
    /// ui.beneath(&[dialog], |ui| {
    ///     // the page
    /// });
    /// // the dialog, drawn over it
    /// # }
    /// ```
    pub fn beneath<R>(&mut self, covers: &[Rect], add: impl FnOnce(&mut Ui<'_>) -> R) -> R {
        let mut input = self.input.clone();
        if self.memory.drag.is_none() {
            let hide = |p: Option<Pos2>| p.filter(|p| !covers.iter().any(|r| r.contains(*p)));
            let over = input.pointer.is_some() && hide(input.pointer).is_none();
            input.pointer = hide(input.pointer);
            input.pressed = hide(input.pressed);
            input.secondary_pressed = hide(input.secondary_pressed);
            if over {
                input.double_clicked = false;
                input.scroll = 0.0;
                input.dropped.clear();
            }
        }
        let mut ui = Ui {
            scene: &mut *self.scene,
            input: &input,
            memory: &mut *self.memory,
            fonts: &mut *self.fonts,
            host: self.host,
            #[cfg(feature = "egui")]
            egui: self.egui,
            #[cfg(feature = "egui")]
            egui_offset: self.egui_offset,
            width: self.width,
            height: self.height,
            scale: self.scale,
            cursor: self.cursor,
            nested: true,
        };
        let out = add(&mut ui);
        self.cursor = ui.cursor;
        out
    }

    /// Whether `id` is the widget being dragged.
    pub fn is_dragging_id(&self, id: Id) -> bool {
        self.memory.drag.is_some_and(|d| d.id == id)
    }

    /// Whether any widget is being dragged.
    pub fn is_dragging(&self) -> bool {
        self.memory.drag.is_some()
    }

    /// Handles the pointer for an area that can be pressed and dragged,
    /// identified by `id`, where `hit` says whether a point is on it. A
    /// press on it takes the drag until the button comes up, and no other
    /// widget hovers or takes presses meanwhile. For widgets that move
    /// freely (an XY pad, an envelope's points); value widgets use their
    /// own handling.
    pub fn drag_area(&mut self, id: Id, hit: impl Fn(Pos2) -> bool) -> PointerDrag {
        let input = self.input;
        let mut out = PointerDrag {
            pos: input.pointer,
            ..PointerDrag::default()
        };
        let free = self.memory.drag.is_none_or(|d| d.id == id);
        out.hovered = free && input.pointer.is_some_and(&hit);
        if let Some(at) = input.pressed.filter(|&at| free && hit(at)) {
            out.started = true;
            out.double_clicked = input.double_clicked;
            self.memory.drag = Some(Drag {
                id,
                last: 0.0,
                raw: 0.0,
                begun: false,
                origin: at,
                pos: at,
            });
        }
        if let Some(drag) = self.memory.drag.as_mut().filter(|d| d.id == id) {
            out.dragging = true;
            out.origin = Some(drag.origin);
            if let Some(p) = input.pointer {
                out.delta = p - drag.pos;
                drag.pos = p;
            }
            if input.released || !input.primary_down {
                out.stopped = true;
                self.memory.drag = None;
            }
        }
        out
    }
}

impl Drop for Ui<'_> {
    fn drop(&mut self) {
        // A widget ends its own drag (and its host gesture) on release. If
        // the dragged widget wasn't drawn this frame, forget the drag anyway
        // so a later press isn't taken for it.
        if self.input.released && !self.nested {
            self.memory.drag = None;
        }
        if !self.nested {
            crate::tooltip::finish(self);
            self.memory.access.end();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::Id;
    use crate::testing::{Bench, at, drag_to, press, release};
    use emath::{Pos2, Rect};

    const AREA: Rect = Rect {
        min: Pos2::new(20.0, 20.0),
        max: Pos2::new(120.0, 120.0),
    };
    const COVER: Rect = Rect {
        min: Pos2::new(60.0, 60.0),
        max: Pos2::new(200.0, 180.0),
    };

    #[test]
    fn widgets_beneath_a_cover_ignore_the_pointer_over_it() {
        let mut b = Bench::new();
        let id = Id::new("area");
        let under = b.frame(press(80.0, 80.0), |ui| {
            ui.beneath(&[COVER], |ui| ui.drag_area(id, |p| AREA.contains(p)))
        });
        assert!(!under.started && !under.hovered);
        b.frame(release(80.0, 80.0), |_| ());
        let beside = b.frame(press(30.0, 30.0), |ui| {
            ui.beneath(&[COVER], |ui| ui.drag_area(id, |p| AREA.contains(p)))
        });
        assert!(beside.started);
    }

    #[test]
    fn a_drag_carries_on_over_a_cover() {
        let mut b = Bench::new();
        let id = Id::new("area");
        let area = |ui: &mut super::Ui<'_>| {
            ui.beneath(&[COVER], |ui| ui.drag_area(id, |p| AREA.contains(p)))
        };
        assert!(b.frame(press(30.0, 30.0), area).started);
        let moved = b.frame(drag_to(150.0, 150.0), area);
        assert!(moved.dragging && moved.pos == Some(Pos2::new(150.0, 150.0)));
        assert!(b.frame(release(150.0, 150.0), area).stopped);
    }

    #[test]
    fn what_is_drawn_after_sees_its_own_release() {
        // A dialog's widget drawn after the page: the page's nested Ui must
        // not end the dialog widget's drag before it sees the release.
        let mut b = Bench::new();
        let (page, dialog) = (Id::new("page"), Id::new("dialog"));
        let frame = |ui: &mut super::Ui<'_>| {
            ui.beneath(&[COVER], |ui| ui.drag_area(page, |p| AREA.contains(p)));
            ui.drag_area(dialog, |p| COVER.contains(p))
        };
        assert!(b.frame(press(150.0, 150.0), frame).started);
        assert!(b.frame(drag_to(160.0, 150.0), frame).dragging);
        assert!(b.frame(release(160.0, 150.0), frame).stopped);
        assert!(!b.frame(at(160.0, 150.0), frame).dragging);
    }
}
