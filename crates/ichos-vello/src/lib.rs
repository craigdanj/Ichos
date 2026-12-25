//! Vello support for Ichos: plugin editors drawn as GPU vector graphics.
//!
//! A [`VelloEditor`] calls a drawing function each frame with a [`Ui`]: the
//! editor's rectangle, the mouse, a [`Painter`] for the Vello scene, the
//! theme, and the host that parameter edits go to. Widgets such as [`Knob`]
//! draw themselves and handle the mouse; anything else can be drawn with
//! the painter or straight into the scene. The editor scales the scene for
//! the display and renders it on the GPU through wgpu.
//!
//! Widgets are drawn by a [`Theme`]: a [`Palette`] of colours, a
//! [`Skin`](skin::Skin) that draws each kind of control (skeuomorphic or
//! flat, or your own), and [`Typography`]. Change the theme at any time
//! with [`Ui::set_theme`], draw one panel in another with
//! [`Ui::with_theme`], and override a single widget's accent with its
//! `.accent()`.
//!
//! The widgets: [`Knob`] (skinned, or from [`Svg`] artwork), [`Fader`],
//! [`Switch`], [`Segmented`], [`Meter`] and [`LevelMeter`]; the [`Chassis`]
//! and [`Module`] panels; and 40-odd [`Icon`]s. Value widgets take a
//! parameter or a number of your own ([`Binding`]). Geometry and colours
//! are egui's types ([`Pos2`], [`Rect`], [`Color32`]), so code moves
//! easily between this and the `ichos-egui` editors, which stay available
//! as the fallback. Text is Inter, built in, or a font added with
//! [`VelloEditor::with_font`]. [`layout`] cuts the editor into rectangles.
//!
//! ```no_run
//! use ichos_vello::{Chassis, Knob, Module, VelloEditor};
//! # use ichos_core::Editor;
//! # use std::sync::Arc;
//! # struct MyParams { gain: ichos_params::FloatParam }
//! # fn make(params: Arc<MyParams>) -> Box<dyn Editor> {
//! VelloEditor::new((260, 240), params, |ui, params| {
//!     let inside = Chassis::new().show(ui, ui.rect());
//!     let module = Module::new("OUTPUT").show(ui, inside);
//!     Knob::new(&params.gain).arc(true).show_labelled(ui, module.body);
//! })
//! .boxed()
//! # }
//! ```

pub mod access;
mod analyzer;
mod arrange;
mod button;
mod container;
mod display;
mod drag;
mod dynamics;
mod editors;
mod embed;
mod fader;
// Lets shared example code name this crate as its users do, in tests.
#[cfg(test)]
extern crate self as ichos_vello;
#[cfg(test)]
mod gallery;
pub mod icons;
mod image;
mod input;
mod keys;
mod knob;
pub mod layout;
mod led;
#[cfg(feature = "egui")]
mod marks;
mod meter;
mod metering;
mod mixer;
pub mod offscreen;
#[cfg(feature = "egui")]
mod overlay;
pub mod paint;
mod param_list;
mod preset;
mod rail;
mod range;
mod render;
mod segmented;
mod sequencing;
pub mod skin;
mod svg;
mod switch;
#[cfg(test)]
mod testing;
mod text;
pub mod theme;
mod tooltip;
mod transport;
mod ui;
pub mod value;
mod waveform;

pub use access::{AccessAction, AccessRole, Description, NavKey, NavPress, Numeric};
pub use analyzer::{Analyzer, Band};
pub use arrange::{
    AutoPoint, ClipContent, Lane, LaneKind, Ruler, RulerEvent, Timeline, TimelineClip,
    TimelineEvent, TimelineTool, TimelineView, TrackHeader, TrackHeaderResponse, VelocityLane,
    automation_value,
};
pub use button::{IconButton, PillButton, ToggleChip};
pub use container::{
    Chassis, Margin, Module, ModuleRects, caption, heading, paint_surface, paint_surface_tinted,
};
pub use display::{Scope, Selector, ValueDisplay};
pub use dynamics::{CompressorCurve, MacroRing, MbBand, Multiband, RingSegment, compressor_gain};
pub use editors::{
    Adsr, EnvelopeEditor, EqBand, EqEditor, FilterKind, LfoDisplay, LfoShape, XyPad,
};
pub use fader::Fader;
pub use icons::{Icon, paint_icon};
pub use image::Image;
pub use input::Input;
pub use keys::{Keyboard, Note, NoteEvent, PianoRoll, Wheel, is_black};
pub use knob::{Knob, KnobStyle};
pub use led::Led;
pub use meter::{LevelMeter, Meter, db_to_level};
pub use metering::{
    CorrelationMeter, Goniometer, LevelFader, Tuner, VuBallistics, VuMeter, note_name,
};
pub use mixer::{Channel, ChannelStrip};
pub use paint::{Painter, Stroke};
pub use param_list::{ListRow, ParamEdit, ParameterList};
pub use preset::{PresetAction, PresetBar};
pub use rail::{LabelSide, RailSelector};
pub use range::{FilterRange, RangeSlider};
pub use segmented::Segmented;
pub use sequencing::{DrumPads, ModMatrix, StepSequencer};
pub use svg::{Svg, SvgError};
pub use switch::Switch;
pub use text::{DEFAULT_FAMILY, TextStyle};
pub use theme::{Accent, Palette, Theme, Typography};
pub use transport::{NumberBox, Transport, TransportAction, TransportBar};
pub use ui::{Id, PointerDrag, Response, Ui};
pub use value::{Binding, Choice, Flag, Scale, format_hz, format_value};
pub use waveform::{WaveformView, WavetableView};

pub use ecolor::Color32;
#[cfg(feature = "egui")]
pub use egui;
pub use emath::{Align2, Pos2, Rect, Vec2, pos2, vec2};
#[cfg(feature = "egui")]
pub use ichos_egui;
/// The standalone app's icon, for [`VelloEditor::with_icon`].
pub use ichos_wgpu_baseview::WindowIcon;
/// The pointer's shape, for [`Ui::set_cursor`].
pub use ichos_wgpu_baseview::baseview::MouseCursor;
pub use vello;
pub use vello::Scene;
pub use vello::kurbo;
pub use vello::peniko;

use ichos_core::{Editor, EditorError, EditorWindow, GuiHost, ParentWindow, UndoHistory, UndoHost};
use ichos_params::Param;
use ichos_wgpu_baseview::{WgpuWindow, WgpuWindowSettings};
use std::sync::{Arc, Mutex};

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
    /// The size the panel is laid out at, in logical pixels.
    size: (u32, u32),
    min_size: (u32, u32),
    resizable: bool,
    /// Scale the panel to fit the window, keeping `size`'s shape, rather
    /// than laying it out at the window's size.
    scaling: bool,
    /// The window's size as of its last frame, so it reopens at that size.
    window_size: Arc<Mutex<(u32, u32)>>,
    background: Option<Color32>,
    theme: Theme,
    /// Font files added to the built-in Inter.
    fonts: Vec<&'static [u8]>,
    /// Window and Dock icon for the standalone app (plugins use the host's).
    icon: Option<WindowIcon>,
    inner: Arc<Mutex<Inner<S>>>,
    /// Edits made in this editor, kept while its window closes and reopens.
    history: Arc<UndoHistory>,
    /// The editor to open instead when Vello can't run.
    fallback: Option<Box<dyn Editor>>,
    /// Opening a Vello window failed once: use the fallback from now on.
    failed: bool,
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
            scaling: false,
            window_size: Arc::new(Mutex::new(size)),
            background: None,
            theme: Theme::default(),
            fonts: Vec::new(),
            icon: None,
            inner: Arc::new(Mutex::new(Inner {
                state,
                draw: Box::new(draw),
            })),
            history: Arc::new(UndoHistory::new()),
            fallback: None,
            failed: false,
        }
    }

    /// An editor to open instead when Vello can't run: there is no GPU,
    /// its window fails to open, or the `ICHOS_GUI` environment variable is
    /// `egui`. Usually an egui editor of the same parameters:
    ///
    /// ```no_run
    /// # use ichos_vello::VelloEditor;
    /// # fn f(editor: VelloEditor<()>, egui: Box<dyn ichos_core::Editor>) -> VelloEditor<()> {
    /// editor.with_fallback(egui)
    /// # }
    /// ```
    ///
    /// Without one, the editor fails to open in those cases.
    pub fn with_fallback(mut self, editor: Box<dyn Editor>) -> Self {
        self.fallback = Some(editor);
        self
    }

    /// The fallback, if it is to be used instead of Vello.
    fn fallback(&mut self) -> Option<&mut Box<dyn Editor>> {
        if self.failed || !vello_allowed() {
            self.fallback.as_mut()
        } else {
            None
        }
    }

    /// Lets the user (or host) resize the window, down to `min_size`. The
    /// drawing function lays the panel out at the window's size each frame
    /// ([`Ui::rect`]). For a panel that should keep its layout and grow or
    /// shrink as a whole, use [`with_scaling`](Self::with_scaling) instead.
    pub fn with_resizing(mut self, min_size: (u32, u32)) -> Self {
        self.resizable = true;
        self.scaling = false;
        self.min_size = ichos_core::clamp_editor_size(min_size, (1, 1));
        self
    }

    /// Lets the user (or host) resize the window, scaling the whole panel
    /// to fit: the drawing function always lays it out at the editor's
    /// size, and the window keeps that shape, down to `min_scale` of it
    /// (0.5 is half size). Hosts are asked to keep the shape; in a window of
    /// another shape the panel is centred.
    ///
    /// ```no_run
    /// # fn f(editor: ichos_vello::VelloEditor<()>) -> ichos_vello::VelloEditor<()> {
    /// editor.with_scaling(0.6)
    /// # }
    /// ```
    pub fn with_scaling(mut self, min_scale: f32) -> Self {
        let min_scale = min_scale.clamp(0.05, 1.0);
        self.resizable = true;
        self.scaling = true;
        self.min_size = ichos_core::clamp_editor_size(
            (
                (self.size.0 as f32 * min_scale).round() as u32,
                (self.size.1 as f32 * min_scale).round() as u32,
            ),
            (1, 1),
        );
        self
    }

    /// The size a resizable window first opens at, in logical pixels,
    /// instead of the editor's size: a large panel can open smaller on a
    /// laptop screen. It's kept within the smallest size (and, when
    /// scaling, the panel's shape), and the window reopens at whatever size
    /// the user leaves it.
    ///
    /// ```no_run
    /// # fn f(editor: ichos_vello::VelloEditor<()>) -> ichos_vello::VelloEditor<()> {
    /// editor.with_scaling(0.5).with_open_size((1086, 772))
    /// # }
    /// ```
    pub fn with_open_size(self, size: (u32, u32)) -> Self {
        if let Ok(mut last) = self.window_size.lock() {
            *last = size;
        }
        self
    }

    /// The size the window opens at: the last size it had, if it can be
    /// resized.
    fn open_size(&self) -> (u32, u32) {
        if !self.resizable {
            return self.size;
        }
        let last = self.window_size.lock().map_or(self.size, |s| *s);
        ichos_core::fit_editor_size(last, self.min_size, self.aspect())
    }

    /// The shape a scaling editor keeps.
    fn aspect(&self) -> Option<(u32, u32)> {
        self.scaling.then_some(self.size)
    }

    /// The colour behind everything the scene draws. By default it's the
    /// theme palette's background.
    pub fn with_background(mut self, color: Color32) -> Self {
        self.background = Some(color);
        self
    }

    /// The theme widgets start with: palette, skin and typography. The
    /// default is [`Theme::skeuomorphic`] on the slate palette.
    /// [`Ui::set_theme`] changes it while the editor is open.
    ///
    /// ```no_run
    /// # fn f(editor: ichos_vello::VelloEditor<()>) -> ichos_vello::VelloEditor<()> {
    /// use ichos_vello::{Palette, Theme};
    /// editor.with_theme(Theme::flat().with_palette(Palette::amber()))
    /// # }
    /// ```
    pub fn with_theme(mut self, theme: Theme) -> Self {
        self.theme = theme;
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

    /// An icon for the standalone app: its window and taskbar button, or its
    /// Dock icon on a Mac. Plugin windows inside a host ignore it. A
    /// [fallback](Self::with_fallback) editor has its own.
    ///
    /// ```no_run
    /// # fn f(editor: ichos_vello::VelloEditor<()>, rgba: Vec<u8>) -> ichos_vello::VelloEditor<()> {
    /// use ichos_vello::WindowIcon;
    /// // 256 × 256 pixels, four bytes each: red, green, blue, alpha
    /// editor.with_icon(WindowIcon { rgba, width: 256, height: 256 })
    /// # }
    /// ```
    pub fn with_icon(mut self, icon: WindowIcon) -> Self {
        self.icon = Some(icon);
        self
    }

    /// As a `Box<dyn Editor>`, what [`Plugin::editor`](ichos_core::Plugin::editor) returns.
    pub fn boxed(self) -> Box<dyn Editor> {
        Box::new(self)
    }

    fn settings(&self) -> WgpuWindowSettings {
        WgpuWindowSettings {
            size: self.open_size(),
            min_size: self.resizable.then_some(self.min_size),
            resizable: self.resizable,
            ..Default::default()
        }
    }

    fn app(&self, host: Arc<dyn GuiHost>) -> render::VelloApp<S> {
        let host = Arc::new(UndoHost::new(host, self.history.clone()));
        render::VelloApp::new(
            self.inner.clone(),
            host,
            self.background,
            &self.fonts,
            self.theme.clone(),
            render::Sizing {
                design: self.scaling.then_some(self.size),
                window_size: self.resizable.then(|| self.window_size.clone()),
            },
        )
    }
}

/// Whether Vello editors may open: there's a GPU, and `ICHOS_GUI` isn't
/// `egui`.
fn vello_allowed() -> bool {
    if std::env::var("ICHOS_GUI").is_ok_and(|v| v.eq_ignore_ascii_case("egui")) {
        return false;
    }
    ichos_wgpu_baseview::gpu_available()
}

impl<S: Send + 'static> VelloEditor<S> {
    /// The fallback after Vello failed with `error`, or the error.
    fn after_failure(&mut self, error: EditorError) -> Result<&mut Box<dyn Editor>, EditorError> {
        match &mut self.fallback {
            Some(fallback) => {
                log::warn!("{error}; using the fallback editor");
                self.failed = true;
                Ok(fallback)
            }
            None => Err(error),
        }
    }
}

impl<S: Send + 'static> Editor for VelloEditor<S> {
    fn size(&self) -> (u32, u32) {
        match &self.fallback {
            Some(f) if self.failed || !vello_allowed() => f.size(),
            _ => self.open_size(),
        }
    }

    fn run_window(&mut self, title: &str, host: Arc<dyn GuiHost>) -> Result<(), EditorError> {
        if let Some(fallback) = self.fallback() {
            return fallback.run_window(title, host);
        }
        let settings = WgpuWindowSettings {
            title: title.to_owned(),
            icon: self.icon.clone(),
            ..self.settings()
        };
        match WgpuWindow::run(settings, self.app(host.clone())) {
            Ok(()) => Ok(()),
            Err(e) => self
                .after_failure(EditorError(format!("couldn't open the Vello editor: {e}")))?
                .run_window(title, host),
        }
    }

    fn attach(
        &mut self,
        parent: ParentWindow,
        host: Arc<dyn GuiHost>,
        scale: f64,
    ) -> Result<Box<dyn EditorWindow>, EditorError> {
        if let Some(fallback) = self.fallback() {
            return fallback.attach(parent, host, scale);
        }
        match embed::attach(
            self.settings(),
            self.app(host.clone()),
            parent,
            scale,
            self.open_size(),
            self.min_size,
            self.aspect(),
        ) {
            Ok(window) => Ok(window),
            Err(e) => self.after_failure(e)?.attach(parent, host, scale),
        }
    }

    fn resizable(&self) -> bool {
        match &self.fallback {
            Some(f) if self.failed || !vello_allowed() => f.resizable(),
            _ => self.resizable,
        }
    }

    fn min_size(&self) -> (u32, u32) {
        match &self.fallback {
            Some(f) if self.failed || !vello_allowed() => f.min_size(),
            _ if self.resizable => self.min_size,
            _ => self.size,
        }
    }

    fn aspect_ratio(&self) -> Option<(u32, u32)> {
        match &self.fallback {
            Some(f) if self.failed || !vello_allowed() => f.aspect_ratio(),
            _ if self.resizable => self.aspect(),
            _ => None,
        }
    }
}

#[cfg(test)]
mod open_size_tests {
    use super::VelloEditor;

    fn editor() -> VelloEditor<()> {
        VelloEditor::new((1000, 500), (), |_, _| {}).with_scaling(0.5)
    }

    #[test]
    fn opens_at_the_size_given() {
        assert_eq!(editor().open_size(), (1000, 500));
        assert_eq!(editor().with_open_size((750, 375)).open_size(), (750, 375));
    }

    #[test]
    fn the_open_size_keeps_to_the_smallest_size_and_shape() {
        assert_eq!(editor().with_open_size((100, 50)).open_size(), (500, 250));
        let (w, h) = editor().with_open_size((800, 800)).open_size();
        assert_eq!(w, 2 * h);
    }
}
