//! A tiny plugin host for checking editors: loads a CLAP or VST3 plugin,
//! opens its editor in a window, and prints every parameter gesture the
//! editor sends, as a DAW would record them for automation.
//!
//! ```text
//! cargo ichos bundle delay --format clap --features vello
//! cargo run -p ichos-vello --example host -- "target/bundled/Ichos Delay.clap"
//! ```

use ichos_core::ParentWindow;
use ichos_host::{HostedPlugin, ParamChange};
use ichos_wgpu_baseview::baseview::{
    Event, EventStatus, HandlerError, TimerHandle, Window, WindowContext, WindowHandler,
    WindowSettings, WindowSize, dpi::LogicalSize,
};
use raw_window_handle::{HasWindowHandle, RawWindowHandle};
use std::cell::RefCell;
use std::time::Duration;

struct Host {
    plugin: RefCell<Box<dyn HostedPlugin>>,
    names: Vec<(u32, String)>,
    timer: TimerHandle,
}

impl Host {
    fn name(&self, id: u32) -> &str {
        self.names
            .iter()
            .find(|(i, _)| *i == id)
            .map_or("?", |(_, n)| n.as_str())
    }
}

impl WindowHandler for Host {
    fn draw(&self) -> Result<(), HandlerError> {
        Ok(())
    }
    fn resized(&self, _: WindowSize) -> Result<(), HandlerError> {
        Ok(())
    }
    fn on_event(&self, _: Event) -> EventStatus {
        EventStatus::Ignored
    }
    fn on_timer(&self, timer: &TimerHandle) {
        if *timer != self.timer {
            return;
        }
        let mut plugin = self.plugin.borrow_mut();
        plugin.idle();
        for change in plugin.take_param_changes() {
            match change {
                ParamChange::Begin(id) => println!("begin {}", self.name(id)),
                ParamChange::Set(id, value) => {
                    let text = plugin.param_text(id, value).unwrap_or_default();
                    println!("  set {} = {value:.3} ({text})", self.name(id));
                }
                ParamChange::End(id) => println!("end   {}", self.name(id)),
            }
        }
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
    let path = std::env::args()
        .nth(1)
        .expect("usage: host <plugin.clap | plugin.vst3>");
    let found = ichos_host::describe(&path).expect("couldn't read the plugin");
    let description = found.first().expect("no plugin in that file").clone();
    println!("{} by {}", description.name, description.vendor);
    let plugin = ichos_host::load(&description).expect("couldn't load the plugin");
    assert!(plugin.has_editor(), "the plugin has no editor");

    let settings = WindowSettings::new()
        .with_title(format!("Host: {}", description.name))
        .with_size(LogicalSize::new(400.0, 300.0));
    let window = Window::create(settings, move |window| {
        let mut plugin = plugin;
        let (w, h) = plugin
            .open_editor(parent_of(&window))
            .map_err(|e| HandlerError::from_boxed(e.to_string().into()))?;
        println!("editor open at {w}x{h}");
        window.resize(LogicalSize::new(w as f64, h as f64))?;
        let names = plugin
            .params()
            .into_iter()
            .map(|p| (p.id, p.name))
            .collect();
        let timer = window.create_timer(Duration::from_millis(33))?;
        Ok(Host {
            plugin: RefCell::new(plugin),
            names,
            timer,
        })
    })
    .expect("host window");
    let _ = window.run_until_closed();
}
