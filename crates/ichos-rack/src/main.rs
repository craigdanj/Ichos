//! `ichos-rack`: a window for chaining plugins and playing them live.
//!
//! `ichos-rack [--output <device>] [--input <device>] [--buffer <frames>] [setup.json]`

mod editors;
mod gui;
mod ui;

use ichos_rack::{Engine, Rack};
use std::sync::Arc;
use std::time::{Duration, Instant};
use winit::application::ApplicationHandler;
use winit::dpi::LogicalSize;
use winit::event::WindowEvent;
use winit::event_loop::{ActiveEventLoop, ControlFlow, EventLoop};
use winit::window::{Window, WindowId};

/// The window redraws this often, for the meters and plugins' idle work.
const FRAME: Duration = Duration::from_millis(33);

const USAGE: &str =
    "usage: ichos-rack [--output <device>] [--input <device>] [--buffer <frames>] [setup.json]";

struct Options {
    output: Option<String>,
    input: Option<String>,
    buffer: Option<u32>,
    setup: Option<std::path::PathBuf>,
}

fn options() -> Result<Options, String> {
    let mut o = Options {
        output: None,
        input: None,
        buffer: None,
        setup: None,
    };
    let mut args = std::env::args().skip(1);
    while let Some(a) = args.next() {
        let mut value = || args.next().ok_or(format!("{a} needs a value\n{USAGE}"));
        match a.as_str() {
            "--output" => o.output = Some(value()?),
            "--input" => o.input = Some(value()?),
            "--buffer" => {
                o.buffer = Some(
                    value()?
                        .parse()
                        .map_err(|_| "--buffer takes a number of frames")?,
                )
            }
            "-h" | "--help" => {
                println!("{USAGE}");
                std::process::exit(0);
            }
            other if other.starts_with('-') => {
                return Err(format!("unknown option {other}\n{USAGE}"));
            }
            _ if o.setup.is_none() => o.setup = Some(a.into()),
            _ => return Err(format!("only one setup can be opened\n{USAGE}")),
        }
    }
    Ok(o)
}

struct Shell {
    app: ui::App,
    gui: Option<gui::Gui>,
    editors: editors::Editors,
    next: Instant,
}

impl ApplicationHandler for Shell {
    fn resumed(&mut self, event_loop: &ActiveEventLoop) {
        if self.gui.is_some() {
            return;
        }
        let window = event_loop.create_window(
            Window::default_attributes()
                .with_title("Ichos Rack")
                .with_inner_size(LogicalSize::new(1100.0, 720.0)),
        );
        match window
            .map_err(|e| e.to_string())
            .and_then(|w| gui::Gui::new(Arc::new(w)))
        {
            Ok(g) => self.gui = Some(g),
            Err(e) => {
                eprintln!("ichos-rack: {e}");
                event_loop.exit();
            }
        }
    }

    fn window_event(&mut self, event_loop: &ActiveEventLoop, id: WindowId, event: WindowEvent) {
        if self.editors.owns(id) {
            let app = &self.app;
            self.editors.event(&app.engine, &app.rack, id, &event);
            return;
        }
        let Some(gui) = &mut self.gui else { return };
        match event {
            WindowEvent::CloseRequested => {
                self.editors.close_all(&self.app.engine, &self.app.rack);
                event_loop.exit();
            }
            WindowEvent::RedrawRequested => {
                self.app.tick();
                let app = &mut self.app;
                gui.frame(|ui| app.ui(ui));
                self.editors.prune(&self.app.rack);
                if let Some(i) = self.app.want_editor.take()
                    && let Err(e) =
                        self.editors
                            .open(event_loop, &self.app.engine, &self.app.rack, i)
                {
                    self.app.say(format!("couldn't open the editor: {e}"));
                }
            }
            other => {
                if gui.event(&other) {
                    gui.window.request_redraw();
                }
            }
        }
    }

    fn about_to_wait(&mut self, event_loop: &ActiveEventLoop) {
        if Instant::now() >= self.next {
            self.next = Instant::now() + FRAME;
            if let Some(g) = &self.gui {
                g.window.request_redraw();
            }
        }
        event_loop.set_control_flow(ControlFlow::WaitUntil(self.next));
    }
}

fn main() {
    // this executable doubles as the helper scanned and sandboxed plugins run in
    ichos_host::scan_helper_main();
    let options = match options() {
        Ok(o) => o,
        Err(e) => {
            eprintln!("{e}");
            std::process::exit(2);
        }
    };
    let mut engine = Engine::new(48_000.0);
    let mut startup = Vec::new();
    if let Err(e) = engine.open_output(options.output.as_deref(), options.buffer) {
        startup.push(format!("no audio output: {e}"));
    }
    if let Some(input) = &options.input
        && let Err(e) = engine.open_input(Some(input))
    {
        startup.push(e);
    }
    let midi = engine.connect_midi();
    startup.push(format!("{midi} MIDI inputs connected"));
    let mut app = ui::App::new(engine, Rack::new());
    for m in startup {
        app.say(m);
    }
    if let Some(path) = &options.setup {
        app.open_setup(path);
    }
    let event_loop = match EventLoop::new() {
        Ok(l) => l,
        Err(e) => {
            eprintln!("ichos-rack: {e}");
            std::process::exit(1);
        }
    };
    let mut shell = Shell {
        app,
        gui: None,
        editors: editors::Editors::default(),
        next: Instant::now(),
    };
    if let Err(e) = event_loop.run_app(&mut shell) {
        eprintln!("ichos-rack: {e}");
        std::process::exit(1);
    }
}
