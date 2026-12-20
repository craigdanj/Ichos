//! Vello support for Ichos: plugin editors drawn as GPU vector graphics.
//!
//! A [`VelloEditor`] calls a drawing function each frame with a [`Ui`]: a
//! Vello [`Scene`] to fill in logical pixels, the mouse, and the host that
//! parameter edits go to. Widgets such as [`Knob`] draw themselves and handle
//! the mouse; anything else can be drawn straight into the scene. The editor
//! scales the scene for the display and renders it on the GPU through wgpu.
//!
//! The widgets: [`Knob`] (drawn in code or from [`Svg`] artwork), [`Slider`],
//! [`Toggle`], [`Segmented`] buttons and level [`Meter`]s. Text is drawn
//! with [`Ui::text`] in Inter, which is built in, or a font added with
//! [`VelloEditor::with_font`]. [`layout`] cuts the editor into rectangles.
//! It is the alternative to `ichos-egui`, which stays available as the
//! fallback.
//!
//! ```no_run
//! use ichos_vello::VelloEditor;
//! # use ichos_core::Editor;
//! # use std::sync::Arc;
//! # struct MyParams { gain: ichos_params::FloatParam }
//! # fn make(params: Arc<MyParams>) -> Box<dyn Editor> {
//! VelloEditor::new((200, 160), params, |ui, params| {
//!     let centre = (ui.width() / 2.0, ui.height() / 2.0);
//!     ui.knob(&params.gain, centre, 48.0);
//! })
//! .boxed()
//! # }
//! ```

mod drag;
mod embed;
mod input;
mod knob;
pub mod layout;
mod meter;
#[cfg(feature = "egui")]
mod overlay;
mod render;
mod segmented;
mod slider;
mod svg;
#[cfg(test)]
mod testing;
mod text;
mod toggle;
mod ui;

pub use input::Input;
pub use knob::{Knob, KnobStyle};
pub use meter::{Meter, MeterStyle};
pub use segmented::{Segmented, SegmentedStyle};
pub use slider::{Slider, SliderStyle};
pub use svg::{Svg, SvgError};
pub use text::{Align, DEFAULT_FAMILY, TextStyle};
pub use toggle::{Toggle, ToggleStyle};
pub use ui::{Id, Response, Ui};

#[cfg(feature = "egui")]
pub use egui;
#[cfg(feature = "egui")]
pub use ichos_egui;
pub use vello;
pub use vello::Scene;
pub use vello::kurbo;
pub use vello::peniko;

use ichos_core::{Editor, EditorError, EditorWindow, GuiHost, ParentWindow, UndoHistory, UndoHost};
use ichos_params::Param;
use ichos_wgpu_baseview::{WgpuWindow, WgpuWindowSettings};
use std::sync::{Arc, Mutex};
use vello::peniko::Color;

/// `param`'s current value as it displays it, with its unit: "-6.0 dB".
pub fn value_text(param: &dyn Param) -> String {
    format!(
        "{}{}",
        param.format_normalized(param.normalized()),
        param.unit()
    )
}

/// The per-frame drawing function of a [`VelloEditor`].
type DrawFn<S> = Box<dyn FnMut(&mut Ui<'_>, &mut S) + Send>;

/// The UI state and drawing function, shared so the editor can be opened,
/// closed and reopened. Only the GUI thread locks it.
pub(crate) struct Inner<S> {
    state: S,
    draw: DrawFn<S>,
}

impl<S> Inner<S> {
    pub(crate) fn draw(&mut self, ui: &mut Ui<'_>) {
        (self.draw)(ui, &mut self.state);
    }
}

/// An [`Editor`] drawn with Vello.
pub struct VelloEditor<S> {
    size: (u32, u32),
    min_size: (u32, u32),
    resizable: bool,
    background: Color,
    /// Font files added to the built-in Inter.
    fonts: Vec<&'static [u8]>,
    inner: Arc<Mutex<Inner<S>>>,
    /// Edits made in this editor, kept while its window closes and reopens.
    history: Arc<UndoHistory>,
}

impl<S> std::fmt::Debug for VelloEditor<S> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("VelloEditor")
            .field("size", &self.size)
            .finish_non_exhaustive()
    }
}

impl<S: Send + 'static> VelloEditor<S> {
    /// An editor of `size` (logical pixels) drawing `state` with `draw`
    /// every frame. `state` is whatever the UI needs, usually the plugin's
    /// `Arc<Params>`. Fixed size unless given [`with_resizing`](Self::with_resizing).
    pub fn new(
        size: (u32, u32),
        state: S,
        draw: impl FnMut(&mut Ui<'_>, &mut S) + Send + 'static,
    ) -> Self {
        Self {
            size,
            min_size: size,
            resizable: false,
            background: Color::from_rgb8(0x20, 0x22, 0x26),
            fonts: Vec::new(),
            inner: Arc::new(Mutex::new(Inner {
                state,
                draw: Box::new(draw),
            })),
            history: Arc::new(UndoHistory::new()),
        }
    }

    /// Lets the user (or host) resize the window, down to `min_size`.
    pub fn with_resizing(mut self, min_size: (u32, u32)) -> Self {
        self.resizable = true;
        self.min_size = ichos_core::clamp_editor_size(min_size, (1, 1));
        self
    }

    /// The colour behind everything the scene draws.
    pub fn with_background(mut self, color: Color) -> Self {
        self.background = color;
        self
    }

    /// Adds a font (the contents of a TTF or OTF file) for text to use,
    /// by setting [`TextStyle::family`] to its family name. Inter is built
    /// in and is the default.
    ///
    /// ```no_run
    /// # fn f(editor: ichos_vello::VelloEditor<()>) -> ichos_vello::VelloEditor<()> {
    /// editor.with_font(include_bytes!("../fonts/InterVariable.ttf"))
    /// # }
    /// ```
    pub fn with_font(mut self, data: &'static [u8]) -> Self {
        self.fonts.push(data);
        self
    }

    /// As a `Box<dyn Editor>`, what [`Plugin::editor`](ichos_core::Plugin::editor) returns.
    pub fn boxed(self) -> Box<dyn Editor> {
        Box::new(self)
    }

    fn settings(&self) -> WgpuWindowSettings {
        WgpuWindowSettings {
            size: self.size,
            min_size: self.resizable.then_some(self.min_size),
            resizable: self.resizable,
            ..Default::default()
        }
    }

    fn app(&self, host: Arc<dyn GuiHost>) -> render::VelloApp<S> {
        let host = Arc::new(UndoHost::new(host, self.history.clone()));
        render::VelloApp::new(self.inner.clone(), host, self.background, &self.fonts)
    }
}

impl<S: Send + 'static> Editor for VelloEditor<S> {
    fn size(&self) -> (u32, u32) {
        self.size
    }

    fn run_window(&mut self, title: &str, host: Arc<dyn GuiHost>) -> Result<(), EditorError> {
        let settings = WgpuWindowSettings {
            title: title.to_owned(),
            ..self.settings()
        };
        WgpuWindow::run(settings, self.app(host))
            .map_err(|e| EditorError(format!("couldn't open editor window: {e}")))
    }

    fn attach(
        &mut self,
        parent: ParentWindow,
        host: Arc<dyn GuiHost>,
        scale: f64,
    ) -> Result<Box<dyn EditorWindow>, EditorError> {
        embed::attach(
            self.settings(),
            self.app(host),
            parent,
            scale,
            self.size,
            self.min_size,
        )
    }

    fn resizable(&self) -> bool {
        self.resizable
    }

    fn min_size(&self) -> (u32, u32) {
        if self.resizable {
            self.min_size
        } else {
            self.size
        }
    }
}
