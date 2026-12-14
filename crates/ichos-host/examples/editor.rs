//! Opens a plugin's editor in a window of its own, so editors can be tried
//! without a DAW.
//!
//! `cargo run -p ichos-host --example editor -- <plugin.clap|plugin.vst3> [--seconds <n>] [--resize <WxH,...>]`
//!
//! Parameter changes the editor makes are printed as they arrive. A resizable
//! editor's window can be resized by hand, or with `--resize`, which steps
//! through the given sizes (in points on macOS, pixels elsewhere) once a
//! second. Close the window (or pass `--seconds`) to finish.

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
/// Time between `--resize` steps.
const STEP: Duration = Duration::from_secs(1);

/// How long a requested window size takes precedence over resize events.
const SETTLE: Duration = Duration::from_millis(500);

/// CLAP and VST3 editors on macOS measure in points, elsewhere in pixels.
fn editor_size(w: u32, h: u32) -> Size {
    if cfg!(target_os = "macos") {
        LogicalSize::new(w, h).into()
    } else {
        PhysicalSize::new(w, h).into()
    }
}

struct App {
    plugin: Box<dyn HostedPlugin>,
    names: Vec<(u32, String)>,
    window: Option<Window>,
    deadline: Option<Instant>,
    error: Option<String>,
    /// The editor's current size.
    size: (u32, u32),
    /// `--resize` steps still to make, and when the next one is due.
    steps: Vec<(u32, u32)>,
    next_step: Instant,
    /// A window size just requested, and until when to ignore resize events
    /// for other sizes (ones queued before the request, like the window's
    /// first size), so they don't undo it.
    awaiting: Option<((u32, u32), Instant)>,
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
        self.size = (w, h);
        let resizable = self.plugin.can_resize_editor();
        window.set_resizable(resizable);
        println!(
            "editor open at {w}x{h} (window scale factor {}, {})",
            window.scale_factor(),
            if resizable { "resizable" } else { "fixed size" }
        );
        self.next_step = Instant::now() + STEP;
        self.window = Some(window);
        self.request_size(w, h);
        Ok(())
    }

    /// Asks for a window size that fits an editor of `w`x`h`.
    fn request_size(&mut self, w: u32, h: u32) {
        if let Some(window) = &self.window {
            let _ = window.request_inner_size(editor_size(w, h));
            self.awaiting = Some(((w, h), Instant::now() + SETTLE));
        }
    }

    fn name(&self, id: u32) -> &str {
        self.names
            .iter()
            .find(|(i, _)| *i == id)
            .map_or("?", |(_, n)| n.as_str())
    }

    /// The window's inner size changed: give the editor the same size, or
    /// put the window back to a size the editor accepts.
    fn window_resized(&mut self, physical: PhysicalSize<u32>) {
        let Some(scale) = self.window.as_ref().map(Window::scale_factor) else {
            return;
        };
        let wanted = if cfg!(target_os = "macos") {
            let l = physical.to_logical::<f64>(scale);
            (l.width.round() as u32, l.height.round() as u32)
        } else {
            (physical.width, physical.height)
        };
        if let Some((size, until)) = self.awaiting {
            if size == wanted || Instant::now() >= until {
                self.awaiting = None;
            } else {
                return;
            }
        }
        if wanted == self.size {
            return;
        }
        match self.plugin.resize_editor(wanted.0, wanted.1) {
            Some(got) => {
                self.size = got;
                println!(
                    "resized to {}x{} (asked for {}x{})",
                    got.0, got.1, wanted.0, wanted.1
                );
                if got != wanted {
                    self.request_size(got.0, got.1);
                }
            }
            None => self.request_size(self.size.0, self.size.1),
        }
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
            WindowEvent::Resized(size) => self.window_resized(size),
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
        if !self.steps.is_empty() && Instant::now() >= self.next_step {
            let (w, h) = self.steps.remove(0);
            println!("step: window to {w}x{h}");
            if let Some(window) = &self.window {
                let _ = window.request_inner_size(editor_size(w, h));
            }
            self.awaiting = None;
            self.next_step = Instant::now() + STEP;
            if self.steps.is_empty() && self.deadline.is_none() {
                self.deadline = Some(self.next_step);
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
        .ok_or("usage: editor <plugin.clap|plugin.vst3> [--seconds <n>] [--resize <WxH,...>]")?;
    let deadline = match args.iter().position(|a| a == "--seconds") {
        Some(i) => {
            let secs: f64 = args.get(i + 1).ok_or("--seconds needs a value")?.parse()?;
            Some(Instant::now() + Duration::from_secs_f64(secs))
        }
        None => None,
    };
    let steps = match args.iter().position(|a| a == "--resize") {
        Some(i) => args
            .get(i + 1)
            .ok_or("--resize needs sizes, like 1440x960,720x480")?
            .split(',')
            .map(|s| {
                let (w, h) = s.split_once('x').ok_or("sizes look like 1440x960")?;
                Ok((w.trim().parse()?, h.trim().parse()?))
            })
            .collect::<Result<Vec<(u32, u32)>, Box<dyn std::error::Error>>>()?,
        None => Vec::new(),
    };
    let found = describe(path)?;
    let desc = found.first().ok_or("no plugins in that file")?;
    let plugin = load(desc)?;
    if !plugin.has_editor() {
        return Err(format!("{} has no editor", desc.name).into());
    }
    println!("{} by {} ({:?})", desc.name, desc.vendor, desc.format);
    let names = plugin
        .params()
        .into_iter()
        .map(|p| (p.id, p.name))
        .collect();
    let mut app = App {
        plugin,
        names,
        window: None,
        deadline,
        error: None,
        size: (0, 0),
        steps,
        next_step: Instant::now(),
        awaiting: None,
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
