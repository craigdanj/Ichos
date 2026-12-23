//! Plugins' own editors, each in a window of its own.

use ichos_core::ParentWindow;
use ichos_host::graph::NodeId;
use ichos_rack::{Engine, Rack};
use std::collections::HashMap;
use std::time::{Duration, Instant};
use winit::dpi::{LogicalSize, PhysicalSize, Size};
use winit::event::WindowEvent;
use winit::event_loop::ActiveEventLoop;
use winit::raw_window_handle::{HasWindowHandle, RawWindowHandle};
use winit::window::{Window, WindowId};

/// How long a requested window size takes precedence over resize events
/// for other sizes, queued before the request.
const SETTLE: Duration = Duration::from_millis(500);

/// CLAP and VST3 editors on macOS measure in points, elsewhere in pixels.
fn editor_size(w: u32, h: u32) -> Size {
    if cfg!(target_os = "macos") {
        LogicalSize::new(w, h).into()
    } else {
        PhysicalSize::new(w, h).into()
    }
}

struct Editor {
    node: NodeId,
    window: Window,
    size: (u32, u32),
    awaiting: Option<((u32, u32), Instant)>,
}

impl Editor {
    fn request_size(&mut self, w: u32, h: u32) {
        let _ = self.window.request_inner_size(editor_size(w, h));
        self.awaiting = Some(((w, h), Instant::now() + SETTLE));
    }
}

/// The open editor windows.
#[derive(Default)]
pub(crate) struct Editors {
    open: HashMap<WindowId, Editor>,
}

impl Editors {
    pub fn owns(&self, id: WindowId) -> bool {
        self.open.contains_key(&id)
    }

    /// Opens plugin `i`'s editor, or brings its window forward if it's
    /// already open.
    pub fn open(
        &mut self,
        event_loop: &ActiveEventLoop,
        engine: &Engine,
        rack: &Rack,
        i: usize,
    ) -> Result<(), String> {
        let slot = rack.slots.get(i).ok_or("no such plugin")?;
        if let Some(e) = self.open.values().find(|e| e.node == slot.node) {
            e.window.focus_window();
            return Ok(());
        }
        let window = event_loop
            .create_window(
                Window::default_attributes()
                    .with_title(&slot.description.name)
                    .with_inner_size(LogicalSize::new(640.0, 480.0))
                    .with_visible(false),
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
        let (size, resizable) = {
            let mut core = engine.lock();
            let plugin = rack.plugin(&mut core, i).ok_or("the plugin is gone")?;
            let size = plugin.open_editor(parent).map_err(|e| e.0)?;
            (size, plugin.can_resize_editor())
        };
        window.set_resizable(resizable);
        let mut editor = Editor {
            node: slot.node,
            window,
            size,
            awaiting: None,
        };
        editor.request_size(size.0, size.1);
        editor.window.set_visible(true);
        self.open.insert(editor.window.id(), editor);
        Ok(())
    }

    pub fn event(&mut self, engine: &Engine, rack: &Rack, id: WindowId, event: &WindowEvent) {
        match event {
            WindowEvent::CloseRequested => {
                if let Some(e) = self.open.remove(&id) {
                    close(engine, rack, e.node);
                }
            }
            WindowEvent::Resized(physical) => {
                if let Some(e) = self.open.get_mut(&id) {
                    resized(engine, rack, e, *physical);
                }
            }
            _ => {}
        }
    }

    /// Drops the windows of plugins no longer in the rack (removing a
    /// plugin closes its editor first).
    pub fn prune(&mut self, rack: &Rack) {
        self.open
            .retain(|_, e| rack.slots.iter().any(|s| s.node == e.node));
    }

    pub fn close_all(&mut self, engine: &Engine, rack: &Rack) {
        for (_, e) in self.open.drain() {
            close(engine, rack, e.node);
        }
    }
}

fn index(rack: &Rack, node: NodeId) -> Option<usize> {
    rack.slots.iter().position(|s| s.node == node)
}

fn close(engine: &Engine, rack: &Rack, node: NodeId) {
    if let Some(i) = index(rack, node)
        && let Some(p) = rack.plugin(&mut engine.lock(), i)
    {
        p.close_editor();
    }
}

/// The window's inner size changed: give the editor the same size, or put
/// the window back to a size the editor accepts.
fn resized(engine: &Engine, rack: &Rack, e: &mut Editor, physical: PhysicalSize<u32>) {
    let wanted = if cfg!(target_os = "macos") {
        let l = physical.to_logical::<f64>(e.window.scale_factor());
        (l.width.round() as u32, l.height.round() as u32)
    } else {
        (physical.width, physical.height)
    };
    if let Some((size, until)) = e.awaiting {
        if size == wanted || Instant::now() >= until {
            e.awaiting = None;
        } else {
            return;
        }
    }
    if wanted == e.size {
        return;
    }
    let Some(i) = index(rack, e.node) else { return };
    let got = rack
        .plugin(&mut engine.lock(), i)
        .and_then(|p| p.resize_editor(wanted.0, wanted.1));
    match got {
        Some(got) => {
            e.size = got;
            if got != wanted {
                e.request_size(got.0, got.1);
            }
        }
        None => e.request_size(e.size.0, e.size.1),
    }
}
