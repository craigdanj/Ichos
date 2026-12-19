//! Vello support for Ichos: plugin editors drawn as GPU vector graphics.
//!
//! A [`VelloEditor`] calls a drawing function each frame with a Vello
//! [`Scene`] to fill, in logical pixels; the editor scales it for the
//! display and renders it on the GPU through wgpu. It is the alternative
//! to `ichos-egui`, which stays available as the fallback.
//!
//! ```no_run
//! use ichos_vello::{VelloEditor, kurbo::{Affine, Circle}, peniko::Color};
//! # use ichos_core::Editor;
//! let editor: Box<dyn Editor> = VelloEditor::new((300, 200), (), |scene, cx, _| {
//!     let centre = (cx.width / 2.0, cx.height / 2.0);
//!     scene.fill(
//!         vello::peniko::Fill::NonZero,
//!         Affine::IDENTITY,
//!         Color::from_rgb8(0xe0, 0x80, 0x30),
//!         None,
//!         &Circle::new(centre, 40.0),
//!     );
//! })
//! .boxed();
//! ```

mod embed;
mod render;

pub use vello;
pub use vello::Scene;
pub use vello::kurbo;
pub use vello::peniko;

use ichos_core::{Editor, EditorError, EditorWindow, GuiHost, ParentWindow, UndoHistory, UndoHost};
use ichos_wgpu_baseview::{WgpuWindow, WgpuWindowSettings};
use std::sync::{Arc, Mutex};
use vello::peniko::Color;

/// What a drawing function knows about the frame it draws.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct DrawContext {
    /// The editor's width in logical pixels.
    pub width: f64,
    /// The editor's height in logical pixels.
    pub height: f64,
    /// Physical pixels per logical pixel (2.0 on a Retina display). The
    /// scene is scaled by this already; it's here for choosing detail.
    pub scale: f64,
}

/// The per-frame drawing function of a [`VelloEditor`].
type DrawFn<S> = Box<dyn FnMut(&mut Scene, &DrawContext, &mut S) + Send>;

/// The UI state and drawing function, shared so the editor can be opened,
/// closed and reopened. Only the GUI thread locks it.
pub(crate) struct Inner<S> {
    state: S,
    draw: DrawFn<S>,
}

impl<S> Inner<S> {
    pub(crate) fn draw(&mut self, scene: &mut Scene, cx: &DrawContext) {
        (self.draw)(scene, cx, &mut self.state);
    }
}

/// An [`Editor`] drawn with Vello.
pub struct VelloEditor<S> {
    size: (u32, u32),
    min_size: (u32, u32),
    resizable: bool,
    background: Color,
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
    /// every frame. Fixed size unless given [`with_resizing`](Self::with_resizing).
    pub fn new(
        size: (u32, u32),
        state: S,
        draw: impl FnMut(&mut Scene, &DrawContext, &mut S) + Send + 'static,
    ) -> Self {
        Self {
            size,
            min_size: size,
            resizable: false,
            background: Color::from_rgb8(0x20, 0x22, 0x26),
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
        render::VelloApp::new(self.inner.clone(), host, self.background)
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
