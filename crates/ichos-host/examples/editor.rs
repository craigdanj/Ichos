//! Opens a plugin's editor in a window of its own, so editors can be tried
//! without a DAW.
//!
//! `cargo run -p ichos-host --example editor -- <plugin.clap|plugin.vst3> [--seconds <n>]`
//!
//! Parameter changes the editor makes are printed as they arrive. Close the
//! window (or pass `--seconds`) to finish.

use ichos_core::ParentWindow;
use ichos_host::{HostedPlugin, ParamChange, describe, load};
use std::time::{Duration, Instant};
use winit::application::ApplicationHandler;
use winit::dpi::{LogicalSize, PhysicalSize, Size};
use winit::event::WindowEvent;
use winit::event_loop::{ActiveEventLoop, ControlFlow, EventLoop};
use winit::raw_window_handle::{HasWindowHandle, RawWindowHandle};
use winit::window::{Window, WindowId};

/// How often the editor gets [`HostedPlugin::idle`].
const IDLE: Duration = Duration::from_millis(33);

struct App {
    plugin: Box<dyn HostedPlugin>,
    names: Vec<(u32, String)>,
    window: Option<Window>,
    deadline: Option<Instant>,
    error: Option<String>,
}

impl App {
    fn open(&mut self, event_loop: &ActiveEventLoop) -> Result<(), String> {
        let title = format!(
            "{} ({:?})",
            self.plugin.description().name,
            self.plugin.description().format
        );
        let window = event_loop
            .create_window(
                Window::default_attributes()
                    .with_title(title)
                    .with_inner_size(LogicalSize::new(640.0, 480.0)),
            )
            .map_err(|e| e.to_string())?;
        let parent = match window.window_handle().map_err(|e| e.to_string())?.as_raw() {
            RawWindowHandle::AppKit(h) => ParentWindow::AppKit(h.ns_view.as_ptr()),
            // `c_ulong` is only 32 bits on some targets.
            #[allow(clippy::useless_conversion)]
            RawWindowHandle::Xlib(h) => ParentWindow::X11(u64::from(h.window)),
            RawWindowHandle::Xcb(h) => ParentWindow::X11(u64::from(h.window.get())),
            RawWindowHandle::Win32(h) => ParentWindow::Win32(h.hwnd.get() as *mut _),
            other => return Err(format!("editors can't be embedded in {other:?}")),
        };
        let (w, h) = self.plugin.open_editor(parent).map_err(|e| e.0)?;
        // CLAP and VST3 editors on macOS measure in points, elsewhere in pixels.
        let size: Size = if cfg!(target_os = "macos") {
            LogicalSize::new(w, h).into()
        } else {
            PhysicalSize::new(w, h).into()
        };
        let _ = window.request_inner_size(size);
        window.set_resizable(false);
        println!(
            "editor open at {w}x{h} (window scale factor {})",
            window.scale_factor()
        );
        self.window = Some(window);
        Ok(())
    }

    fn name(&self, id: u32) -> &str {
        self.names
            .iter()
            .find(|(i, _)| *i == id)
            .map_or("?", |(_, n)| n.as_str())
    }

    fn finish(&mut self, event_loop: &ActiveEventLoop) {
        self.plugin.close_editor();
        self.window = None;
        event_loop.exit();
    }
}

impl ApplicationHandler for App {
    fn resumed(&mut self, event_loop: &ActiveEventLoop) {
        if self.window.is_none() {
            if let Err(e) = self.open(event_loop) {
                self.error = Some(e);
                event_loop.exit();
            }
        }
    }

    fn window_event(&mut self, event_loop: &ActiveEventLoop, _: WindowId, event: WindowEvent) {
        match event {
            WindowEvent::CloseRequested => self.finish(event_loop),
            WindowEvent::ScaleFactorChanged { scale_factor, .. } => {
                println!("window scale factor now {scale_factor}");
            }
            _ => {}
        }
    }

    fn about_to_wait(&mut self, event_loop: &ActiveEventLoop) {
        if self.window.is_none() {
            return;
        }
        self.plugin.idle();
        for change in self.plugin.take_param_changes() {
            match change {
                ParamChange::Begin(id) => println!("begin  {}", self.name(id)),
                ParamChange::Set(id, v) => {
                    let text = self.plugin.param_text(id, v).unwrap_or_default();
                    println!("set    {} = {text} ({v:.3})", self.name(id));
                }
                ParamChange::End(id) => println!("end    {}", self.name(id)),
            }
        }
        if self.deadline.is_some_and(|d| Instant::now() >= d) {
            self.finish(event_loop);
            return;
        }
        event_loop.set_control_flow(ControlFlow::WaitUntil(Instant::now() + IDLE));
    }
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let args: Vec<String> = std::env::args().collect();
    let path = args
        .get(1)
        .ok_or("usage: editor <plugin.clap|plugin.vst3> [--seconds <n>]")?;
    let deadline = match args.iter().position(|a| a == "--seconds") {
        Some(i) => {
            let secs: f64 = args.get(i + 1).ok_or("--seconds needs a value")?.parse()?;
            Some(Instant::now() + Duration::from_secs_f64(secs))
        }
        None => None,
    };
    let found = describe(path)?;
    let desc = found.first().ok_or("no plugins in that file")?;
    let plugin = load(desc)?;
    if !plugin.has_editor() {
        return Err(format!("{} has no editor", desc.name).into());
    }
    println!("{} by {} ({:?})", desc.name, desc.vendor, desc.format);
    let names = plugin.params().into_iter().map(|p| (p.id, p.name)).collect();
    let mut app = App {
        plugin,
        names,
        window: None,
        deadline,
        error: None,
    };
    EventLoop::new()?.run_app(&mut app)?;
    match app.error {
        Some(e) => Err(e.into()),
        None => {
            println!("editor closed");
            Ok(())
        }
    }
}
