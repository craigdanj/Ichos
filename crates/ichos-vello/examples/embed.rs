//! Opens a plain window, as a DAW would, and embeds a Vello editor in it
//! through [`Editor::attach`]: the path CLAP and VST3 editors take.
//!
//! `cargo run -p ichos-vello --example embed` (add `-- --standalone` to open
//! the editor as its own top-level window instead).

use ichos_core::{DirectHost, Editor, EditorWindow, ParentWindow};
use ichos_vello::kurbo::{Affine, Circle, Line, Point, RoundedRect, Stroke};
use ichos_vello::peniko::{Color, Fill, Gradient};
use ichos_vello::{DrawContext, Scene, VelloEditor};
use ichos_wgpu_baseview::baseview::{
    self, Event, EventStatus, HandlerError, Window, WindowContext, WindowHandler, WindowSettings,
    WindowSize, dpi::LogicalSize,
};
use raw_window_handle::{HasWindowHandle, RawWindowHandle};
use std::sync::Arc;
use std::time::Instant;

/// A knob that sweeps on its own, so redraws are visible.
fn draw(scene: &mut Scene, cx: &DrawContext, start: &mut Instant) {
    let panel = RoundedRect::new(12.0, 12.0, cx.width - 12.0, cx.height - 12.0, 14.0);
    let shade = Gradient::new_linear((0.0, 12.0), (0.0, cx.height - 12.0)).with_stops([
        Color::from_rgb8(0x3a, 0x3f, 0x48),
        Color::from_rgb8(0x24, 0x27, 0x2d),
    ]);
    scene.fill(Fill::NonZero, Affine::IDENTITY, &shade, None, &panel);

    let centre = Point::new(cx.width / 2.0, cx.height / 2.0);
    let radius = 56.0;
    let body = Gradient::new_radial(centre - (16.0, 20.0), radius as f32 * 1.4).with_stops([
        Color::from_rgb8(0x5c, 0x63, 0x70),
        Color::from_rgb8(0x1b, 0x1d, 0x22),
    ]);
    scene.fill(
        Fill::NonZero,
        Affine::IDENTITY,
        &body,
        None,
        &Circle::new(centre, radius),
    );

    let value = (start.elapsed().as_secs_f64() * 0.5).sin() * 0.5 + 0.5;
    let angle = (-135.0 + 270.0 * value).to_radians();
    let tip = centre
        + (
            angle.sin() * (radius - 10.0),
            -angle.cos() * (radius - 10.0),
        );
    scene.stroke(
        &Stroke::new(5.0).with_caps(ichos_vello::kurbo::Cap::Round),
        Affine::IDENTITY,
        Color::from_rgb8(0xf0, 0x8a, 0x2c),
        None,
        &Line::new(centre, tip),
    );
}

fn editor() -> VelloEditor<Instant> {
    VelloEditor::new((320, 200), Instant::now(), draw).with_resizing((200, 150))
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
        .with_size(LogicalSize::new(320.0, 200.0));
    let window = Window::create(settings, |window| {
        let editor = editor()
            .attach(parent_of(&window), Arc::new(DirectHost), 1.0)
            .map_err(|e| HandlerError::from_boxed(e.to_string().into()))?;
        Ok(HostWindow { _editor: editor })
    })
    .expect("host window");
    let _ = baseview::Window::run_until_closed(window);
}
