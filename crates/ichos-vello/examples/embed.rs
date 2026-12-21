//! Opens a plain window, as a DAW would, and embeds a Vello editor in it
//! through [`Editor::attach`]: the path CLAP and VST3 editors take.
//!
//! The editor shows every widget: labelled knobs (one drawn from SVG
//! artwork), switches, a segmented switch, a fader and a level meter, on the
//! default skeuomorphic theme.
//!
//! `cargo run -p ichos-vello --example embed` (add `-- --standalone` to open
//! the editor as its own top-level window instead).

use ichos_core::{DirectHost, Editor, EditorWindow, ParentWindow};
use ichos_dsp::monitor::{Level, MeterBallistics};
use ichos_params::{BoolParam, FloatParam, FloatRange, IntParam};
use ichos_vello::{
    Accent, Align2, Chassis, Fader, Knob, KnobStyle, Module, Segmented, Svg, Ui, Vec2, VelloEditor,
    caption, layout,
};
use ichos_wgpu_baseview::baseview::{
    self, Event, EventStatus, HandlerError, Window, WindowContext, WindowHandler, WindowSettings,
    WindowSize, dpi::LogicalSize,
};
use raw_window_handle::{HasWindowHandle, RawWindowHandle};
use std::sync::Arc;
use std::time::Instant;

struct Params {
    gain: FloatParam,
    mix: FloatParam,
    drive: FloatParam,
    mode: IntParam,
    pan: FloatParam,
    bypass: BoolParam,
    link: BoolParam,
}

/// The editor's state: the parameters, SVG artwork parsed once, and a meter
/// fed a made-up signal.
struct State {
    params: Arc<Params>,
    body: Svg,
    pointer: Svg,
    meter: MeterBallistics,
    started: Instant,
    last_frame: Instant,
}

/// A knob body drawn as an SVG: a brushed-metal disc with tick marks, 100
/// units square, centred on (50, 50).
const KNOB_BODY: &str = r##"<svg xmlns="http://www.w3.org/2000/svg" width="100" height="100">
  <defs>
    <radialGradient id="metal" cx="38%" cy="32%" r="75%">
      <stop offset="0" stop-color="#d9dde3"/>
      <stop offset="0.55" stop-color="#8a919c"/>
      <stop offset="1" stop-color="#3b4049"/>
    </radialGradient>
  </defs>
  <g stroke="#8a919c" stroke-width="3" stroke-linecap="round">
    <line x1="50" y1="3" x2="50" y2="9" transform="rotate(-135 50 50)"/>
    <line x1="50" y1="3" x2="50" y2="9" transform="rotate(-90 50 50)"/>
    <line x1="50" y1="3" x2="50" y2="9" transform="rotate(-45 50 50)"/>
    <line x1="50" y1="3" x2="50" y2="9"/>
    <line x1="50" y1="3" x2="50" y2="9" transform="rotate(45 50 50)"/>
    <line x1="50" y1="3" x2="50" y2="9" transform="rotate(90 50 50)"/>
    <line x1="50" y1="3" x2="50" y2="9" transform="rotate(135 50 50)"/>
  </g>
  <circle cx="50" cy="50" r="36" fill="#15171b"/>
  <circle cx="50" cy="50" r="33" fill="url(#metal)"/>
</svg>"##;

/// Its pointer, pointing straight up, in the same 100-unit square.
const KNOB_POINTER: &str = r##"<svg xmlns="http://www.w3.org/2000/svg" width="100" height="100">
  <rect x="47" y="20" width="6" height="22" rx="3" fill="#e8463c"/>
</svg>"##;

/// Every widget, on the default skeuomorphic theme: knobs (one drawn from
/// SVG artwork), switches, a segmented switch, a fader and a level meter.
fn draw(ui: &mut Ui<'_>, state: &mut State) {
    // A made-up stereo signal for the meter: a slow swell, now and then
    // over 0 dB to light the clip lights.
    let now = Instant::now();
    let dt = now.duration_since(state.last_frame).as_secs_f32();
    state.last_frame = now;
    let t = now.duration_since(state.started).as_secs_f32();
    let swell = |phase: f32| 0.55 + 0.5 * (t * 0.7 + phase).sin() * (t * 3.1 + phase).sin().abs();
    let levels = [0.0, 1.3].map(|p| Level {
        peak: swell(p),
        rms: swell(p) * 0.6,
        samples: 512,
    });
    state.meter.update(&levels, dt);

    let p = &*state.params;
    let inside = Chassis::new().margin(18.0).show(ui, ui.rect());
    let (main, meter) = layout::split_right(inside, 40.0, 12.0);
    let module = Module::new("ICHOS WIDGETS").show(ui, main);
    let switches = layout::split_right(module.header, 200.0, 0.0).1;
    ui.switch(&p.bypass, switches.min + Vec2::new(0.0, 8.0));
    ui.switch(&p.link, switches.min + Vec2::new(110.0, 8.0));

    let meter = Module::new("")
        .recessed()
        .radius(12.0)
        .margin(8.0)
        .show(ui, meter);
    if ui.meter(state.meter.readings(), meter.body).clicked {
        state.meter.reset_clip();
    }

    let (knobs, controls) = layout::split_bottom(module.body, 44.0, 10.0);
    let cells = layout::columns(knobs, 3, 12.0);
    Knob::new(&p.gain).arc(true).show_labelled(ui, cells[0]);
    Knob::new(&p.mix)
        .style(KnobStyle::Silver)
        .accent(Accent::BLUE)
        .ticks(11)
        .show_labelled(ui, cells[1]);
    Knob::new(&p.drive)
        .svg(&state.body, &state.pointer)
        .show_labelled(ui, cells[2]);

    let row = layout::columns(controls, 2, 20.0);
    let (mode_label, mode) = layout::split_top(row[0], 14.0, 4.0);
    caption(ui, mode_label.left_center(), Align2::LEFT_CENTER, "MODE");
    Segmented::new(&p.mode).show(ui, mode);
    let (pan_label, pan) = layout::split_top(row[1], 14.0, 4.0);
    caption(ui, pan_label.left_center(), Align2::LEFT_CENTER, "PAN");
    let value = ichos_vello::value_text(&p.pan);
    caption(ui, pan_label.right_center(), Align2::RIGHT_CENTER, &value);
    Fader::new(&p.pan).show(ui, pan);
}

fn editor() -> VelloEditor<State> {
    let percent = |id, name, default| {
        FloatParam::new(
            id,
            name,
            default,
            FloatRange::Linear {
                min: 0.0,
                max: 100.0,
            },
        )
        .with_unit("%")
    };
    let params = Arc::new(Params {
        gain: FloatParam::new(
            "gain",
            "Gain",
            0.0,
            FloatRange::Linear {
                min: -60.0,
                max: 12.0,
            },
        )
        .with_unit(" dB"),
        mix: percent("mix", "Mix", 50.0),
        drive: percent("drive", "Drive", 20.0),
        mode: IntParam::new("mode", "Mode", 1, 1..=5),
        pan: FloatParam::new(
            "pan",
            "Pan",
            0.0,
            FloatRange::Linear {
                min: -1.0,
                max: 1.0,
            },
        ),
        bypass: BoolParam::new("bypass", "Bypass", false),
        link: BoolParam::new("link", "Link", true),
    });
    let state = State {
        params,
        body: Svg::from_str(KNOB_BODY).expect("knob body SVG"),
        pointer: Svg::from_str(KNOB_POINTER).expect("knob pointer SVG"),
        meter: MeterBallistics::new(2),
        started: Instant::now(),
        last_frame: Instant::now(),
    };
    VelloEditor::new((620, 380), state, draw).with_resizing((520, 320))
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
        .with_size(LogicalSize::new(620.0, 380.0));
    let window = Window::create(settings, |window| {
        let editor = editor()
            .attach(parent_of(&window), Arc::new(DirectHost), 1.0)
            .map_err(|e| HandlerError::from_boxed(e.to_string().into()))?;
        Ok(HostWindow { _editor: editor })
    })
    .expect("host window");
    let _ = baseview::Window::run_until_closed(window);
}
