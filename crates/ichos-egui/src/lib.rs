//! egui support for Ichos: an [`Editor`] built from a UI closure, widgets
//! bound to parameters, a generic editor, a preset bar, level meters, a scope,
//! a spectrum display, a modulation-matrix editor and an on-screen keyboard.
//!
//! Any egui widget library works inside the closure, including crug.
//!
//! ```no_run
//! use ichos_egui::{create_editor, param_slider};
//! # use std::sync::Arc;
//! # struct MyParams { gain: ichos_params::FloatParam }
//! # fn make(params: Arc<MyParams>) -> Box<dyn ichos_core::Editor> {
//! create_editor((420, 240), params, |ui, params| {
//!     ui.heading("My Plugin");
//!     param_slider(ui, &params.gain);
//! })
//! # }
//! ```

mod cpu;
mod embed;
mod file_dialog;
mod keyboard;
mod marks;
mod midi_learn;
mod mod_matrix;
mod monitor;
mod presets;
mod undo;
mod widgets;

pub use cpu::{cpu_meter, load_bar, profile_view};
pub use egui;
pub use file_dialog::{FileDialog, drop_zone, file_slot};
pub use ichos_core::GuiHost;
pub use keyboard::Keyboard;
pub use midi_learn::{midi_learn_items, midi_learn_menu, mpe_menu};
pub use mod_matrix::mod_matrix;
pub use monitor::{level_meter, scope, spectrum};
pub use presets::PresetBar;
pub use undo::{undo_buttons, undo_host, undo_shortcuts};
pub use widgets::{generic_ui, param_choice, param_slider, param_toggle};

use ichos_core::{
    DirectHost, Editor, EditorError, EditorWindow, ParentWindow, UndoHistory, UndoHost,
};
use std::sync::{Arc, Mutex};
use std::time::Duration;

/// The per-frame drawing function of an [`EguiEditor`].
type UiFn<S> = Box<dyn FnMut(&mut egui::Ui, &mut S) + Send>;

/// The UI state and drawing function. Shared so the editor can be opened,
/// closed and reopened; only the GUI thread ever locks it.
pub(crate) struct Inner<S> {
    state: S,
    ui: UiFn<S>,
}

impl<S> Inner<S> {
    /// Draws one frame into `ui` with `host` available to the widgets.
    pub(crate) fn draw(&mut self, ui: &mut egui::Ui, host: &Arc<UndoHost>) {
        set_host(ui.ctx(), host.clone());
        (self.ui)(ui, &mut self.state);
    }
}

/// An [`Editor`] that draws with egui.
pub struct EguiEditor<S> {
    size: (u32, u32),
    min_size: (u32, u32),
    resizable: bool,
    /// Window and Dock icon for the stand-alone app (plugins use the host's).
    icon: Option<Arc<egui::IconData>>,
    inner: Arc<Mutex<Inner<S>>>,
    /// Edits made in this editor, kept while its window closes and reopens.
    history: Arc<UndoHistory>,
}

impl<S> std::fmt::Debug for EguiEditor<S> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("EguiEditor")
            .field("size", &self.size)
            .finish_non_exhaustive()
    }
}

/// Creates a fixed-size editor: shorthand for
/// `Box::new(EguiEditor::new(size, state, ui))`. `state` is whatever the UI
/// needs, usually the plugin's `Arc<Params>` plus any queues to the audio
/// thread. `ui` is called every frame.
pub fn create_editor<S: Send + 'static>(
    size: (u32, u32),
    state: S,
    ui: impl FnMut(&mut egui::Ui, &mut S) + Send + 'static,
) -> Box<dyn Editor> {
    Box::new(EguiEditor::new(size, state, ui))
}

/// A small minimum size for [`EguiEditor::with_resizing`], for a UI that
/// works at any size.
pub const DEFAULT_MIN_SIZE: (u32, u32) = (200, 120);

impl<S: Send + 'static> EguiEditor<S> {
    /// An editor of `size` drawing `state` with `ui` every frame. Fixed size
    /// unless given [`with_resizing`](Self::with_resizing):
    ///
    /// ```no_run
    /// # use ichos_egui::EguiEditor;
    /// # use ichos_core::Editor;
    /// let editor: Box<dyn Editor> = EguiEditor::new((560, 420), (), |ui, _| {
    ///     ui.label("Hello");
    /// })
    /// .with_resizing((400, 300))
    /// .boxed();
    /// ```
    pub fn new(
        size: (u32, u32),
        state: S,
        ui: impl FnMut(&mut egui::Ui, &mut S) + Send + 'static,
    ) -> Self {
        Self {
            size,
            min_size: size,
            resizable: false,
            icon: None,
            inner: Arc::new(Mutex::new(Inner {
                state,
                ui: Box::new(ui),
            })),
            history: Arc::new(UndoHistory::new()),
        }
    }

    /// Lets the user (or host) resize the window, down to `min_size` (for a
    /// UI that stops fitting below some size; [`DEFAULT_MIN_SIZE`] if any
    /// size will do).
    pub fn with_resizing(mut self, min_size: (u32, u32)) -> Self {
        self.resizable = true;
        self.min_size = ichos_core::clamp_editor_size(min_size, (1, 1));
        self
    }

    /// An icon for the stand-alone app's window and Dock. Plugin windows
    /// inside a host ignore it.
    pub fn with_icon(mut self, icon: egui::IconData) -> Self {
        self.icon = Some(Arc::new(icon));
        self
    }

    /// As a `Box<dyn Editor>`, what [`Plugin::editor`](ichos_core::Plugin::editor) returns.
    pub fn boxed(self) -> Box<dyn Editor> {
        Box::new(self)
    }
}

impl<S> EguiEditor<S> {
    /// Wraps the host a window gets so its edits are recorded for undo.
    fn recording(&self, host: Arc<dyn GuiHost>) -> Arc<UndoHost> {
        Arc::new(UndoHost::new(host, self.history.clone()))
    }
}

#[derive(Clone)]
struct HostHandle(Arc<UndoHost>);

/// Makes `host` the [`GuiHost`] that this crate's widgets in `ctx` send
/// parameter edits to, and the undo history they use. Ichos editors do this
/// every frame; call it only when running egui some other way, such as over
/// a Vello editor.
pub fn set_gui_host(ctx: &egui::Context, host: Arc<UndoHost>) {
    set_host(ctx, host);
}

fn set_host(ctx: &egui::Context, host: Arc<UndoHost>) {
    ctx.data_mut(|d| d.insert_temp(egui::Id::NULL, HostHandle(host)));
}

/// The [`GuiHost`] for the editor currently drawing. Widgets send parameter
/// edits through it. Falls back to [`DirectHost`] outside an Ichos editor.
pub fn gui_host(ctx: &egui::Context) -> Arc<dyn GuiHost> {
    ctx.data(|d| d.get_temp::<HostHandle>(egui::Id::NULL))
        .map_or_else(
            || Arc::new(DirectHost) as Arc<dyn GuiHost>,
            |h| h.0 as Arc<dyn GuiHost>,
        )
}

/// The undo-recording host of the editor currently drawing.
pub(crate) fn current_undo_host(ctx: &egui::Context) -> Option<Arc<UndoHost>> {
    ctx.data(|d| d.get_temp::<HostHandle>(egui::Id::NULL))
        .map(|h| h.0)
}

impl<S: Send + 'static> Editor for EguiEditor<S> {
    fn size(&self) -> (u32, u32) {
        self.size
    }

    fn run_window(&mut self, title: &str, host: Arc<dyn GuiHost>) -> Result<(), EditorError> {
        let size = self.size;
        let inner = self.inner.clone();
        let host = self.recording(host);
        let mut viewport = egui::ViewportBuilder::default()
            .with_title(title)
            .with_inner_size([size.0 as f32, size.1 as f32])
            .with_min_inner_size([self.min_size.0 as f32, self.min_size.1 as f32]);
        if let Some(icon) = &self.icon {
            viewport = viewport.with_icon(icon.clone());
        }
        let options = eframe::NativeOptions {
            viewport,
            ..Default::default()
        };
        eframe::run_ui_native(title, options, move |root, _frame| {
            if let Ok(mut inner) = inner.lock() {
                egui::CentralPanel::default().show(root, |panel| inner.draw(panel, &host));
            }
            // Parameters can change from outside the GUI (host automation,
            // MIDI), so redraw at about 30 fps even without input.
            root.ctx().request_repaint_after(Duration::from_millis(33));
        })
        .map_err(|e| EditorError(e.to_string()))
    }

    fn attach(
        &mut self,
        parent: ParentWindow,
        host: Arc<dyn GuiHost>,
        scale: f64,
    ) -> Result<Box<dyn EditorWindow>, EditorError> {
        embed::attach(
            self.inner.clone(),
            self.size,
            self.min_size,
            self.resizable,
            parent,
            self.recording(host),
            scale,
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
