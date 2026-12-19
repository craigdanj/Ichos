//! Opens a plain window, as a DAW would, and embeds a Vello editor in it
//! through [`Editor::attach`]: the path CLAP and VST3 editors take.
//!
//! `cargo run -p ichos-vello --example embed` (add `-- --standalone` to open
//! the editor as its own top-level window instead).

use ichos_core::{DirectHost, Editor, EditorWindow, ParentWindow};
use ichos_params::{FloatParam, FloatRange, IntParam};
use ichos_vello::kurbo::{Affine, RoundedRect};
use ichos_vello::peniko::{Color, Fill, Gradient};
use ichos_vello::{Knob, KnobStyle, Ui, VelloEditor};
use ichos_wgpu_baseview::baseview::{
    self, Event, EventStatus, HandlerError, Window, WindowContext, WindowHandler, WindowSettings,
    WindowSize, dpi::LogicalSize,
};
use raw_window_handle::{HasWindowHandle, RawWindowHandle};
use std::sync::Arc;

struct Params {
    gain: FloatParam,
    mix: FloatParam,
    mode: IntParam,
}

/// A panel with three knobs: drag them, scroll over them, double-click to
/// reset. The last one has five steps.
fn draw(ui: &mut Ui<'_>, params: &mut Arc<Params>) {
    let (w, h) = (ui.width(), ui.height());
    let panel = RoundedRect::new(12.0, 12.0, w - 12.0, h - 12.0, 14.0);
    let shade = Gradient::new_linear((0.0, 12.0), (0.0, h - 12.0)).with_stops([
        Color::from_rgb8(0x3a, 0x3f, 0x48),
        Color::from_rgb8(0x24, 0x27, 0x2d),
    ]);
    ui.scene()
        .fill(Fill::NonZero, Affine::IDENTITY, &shade, None, &panel);

    let y = h / 2.0;
    ui.knob(&params.gain, (w * 0.22, y), 44.0);
    Knob::new(&params.mix)
        .radius(44.0)
        .style(KnobStyle {
            fill: Color::from_rgb8(0x3c, 0xa8, 0xf0),
            ..Default::default()
        })
        .show(ui, (w * 0.5, y));
    Knob::new(&params.mode)
        .radius(30.0)
        .style(KnobStyle {
            fill: Color::from_rgb8(0x8c, 0xd0, 0x5a),
            ..Default::default()
        })
        .show(ui, (w * 0.78, y));
}

fn editor() -> VelloEditor<Arc<Params>> {
    let params = Arc::new(Params {
        gain: FloatParam::new(
            "gain",
            "Gain",
            0.0,
            FloatRange::Linear {
                min: -60.0,
                max: 12.0,
            },
        ),
        mix: FloatParam::new(
            "mix",
            "Mix",
            50.0,
            FloatRange::Linear {
                min: 0.0,
                max: 100.0,
            },
        ),
        mode: IntParam::new("mode", "Mode", 1, 1..=5),
    });
    VelloEditor::new((420, 180), params, draw).with_resizing((300, 140))
}

/// The "DAW" window: draws nothing itself, and holds the embedded editor.
struct HostWindow {
    _editor: Box<dyn EditorWindow>,
}

impl WindowHandler for HostWindow {
    fn draw(&self) -> Result<(), HandlerError> {
        Ok(())
    }
    fn resized(&self, _: WindowSize) -> Result<(), HandlerError> {
        Ok(())
    }
    fn on_event(&self, _: Event) -> EventStatus {
        EventStatus::Ignored
    }
}

fn parent_of(window: &WindowContext) -> ParentWindow {
    match window.window_handle().map(|h| h.as_raw()) {
        Ok(RawWindowHandle::AppKit(h)) => ParentWindow::AppKit(h.ns_view.as_ptr()),
        Ok(RawWindowHandle::Win32(h)) => ParentWindow::Win32(h.hwnd.get() as *mut _),
        #[allow(clippy::unnecessary_cast)] // c_ulong is u32 on some platforms.
        Ok(RawWindowHandle::Xlib(h)) => ParentWindow::X11(h.window as u64),
        Ok(RawWindowHandle::Xcb(h)) => ParentWindow::X11(h.window.get() as u64),
        other => panic!("no parent window handle: {other:?}"),
    }
}

fn main() {
    env_logger::Builder::from_env(env_logger::Env::default().default_filter_or("warn")).init();
    if std::env::args().any(|a| a == "--standalone") {
        editor()
            .run_window("Ichos Vello (standalone)", Arc::new(DirectHost))
            .expect("editor window");
        return;
    }
    let settings = WindowSettings::new()
        .with_title("Fake DAW: embedded Ichos Vello editor")
        .with_size(LogicalSize::new(420.0, 180.0));
    let window = Window::create(settings, |window| {
        let editor = editor()
            .attach(parent_of(&window), Arc::new(DirectHost), 1.0)
            .map_err(|e| HandlerError::from_boxed(e.to_string().into()))?;
        Ok(HostWindow { _editor: editor })
    })
    .expect("host window");
    let _ = baseview::Window::run_until_closed(window);
}
