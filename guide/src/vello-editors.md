# Vector editors with Vello

[Editors](editors.md) are drawn with egui by default: quick to build, but they
look like egui. For an editor with its own look (shaded knobs, your own
artwork, crisp at any size), Ichos can draw it with [Vello], a vector
renderer that runs on the GPU through [wgpu].

You still write one function that draws the whole editor every frame, and
read the parameters as you draw, as with egui. What changes is how it's
drawn: shapes, gradients, text and SVG go into a Vello scene, so there is no
pixel art to scale and you choose every colour.

Vello editors need the `vello` feature of `ichos`, and Rust 1.89 or newer.

## Starting a project

Give `cargo ichos new` the `--gui vello` flag:

```sh
cargo ichos new my-synth --template synth --gui vello
```

The project's `src/editor.rs` then holds a Vello editor: a knob for each
continuous parameter and a segmented control for each choice, with undo
buttons. `--gui egui`, the default, gives the slider editor instead.

To add one to an existing plugin, turn on the feature:

```toml
ichos = { version = "0.2", features = ["clap", "vst3", "lv2", "vello"] }
```

## Making one

`VelloEditor::new` takes the size in logical pixels, the state the editor
keeps (usually the parameters) and the drawing function:

```rust
use ichos::prelude::*;
use ichos::vello::{Knob, VelloEditor, layout};

#[derive(Params)]
struct FilterParams {
    cutoff: FloatParam,
    resonance: FloatParam,
    bypass: BoolParam,
}

fn editor(params: Arc<FilterParams>) -> Box<dyn Editor> {
    VelloEditor::new((360, 220), params, |ui, params| {
        let area = layout::inset(ui.rect(), 20.0);
        let (top, knobs) = layout::split_top(area, 20.0, 16.0);
        ui.toggle(&params.bypass, (top.x0, top.y0));
        let cells = layout::columns(knobs, 2, 16.0);
        Knob::new(&params.cutoff).show_labelled(ui, cells[0]);
        Knob::new(&params.resonance).show_labelled(ui, cells[1]);
    })
    .boxed()
}
```

`with_resizing(min_size)` lets the window be resized, `with_background`
sets the colour behind everything, and `with_font` adds a font (see
[Text](#text)).

The widgets send changes through the host as the egui ones do: a *begin
edit* when a drag starts, values while it moves, an *end edit* when it
stops, so DAWs record automation and undo steps. Each edit is also recorded
for the editor's own undo.

## Widgets

| Widget | For |
|---|---|
| `Knob::new(&param).show(ui, centre)` | any parameter, as a knob of `radius` |
| `Knob::new(&param).show_labelled(ui, cell)` | a knob filling `cell`, with its name above and value below |
| `Slider::new(&param).show(ui, rect)` | any parameter, as a slider; `.vertical()` for a fader |
| `ui.toggle(&param, at)` | a `BoolParam`, as a switch with its name |
| `ui.segmented(&param, rect)` | an `EnumParam` or `IntParam`, a segment per value |
| `ui.meter(readings, rect)` | levels from a `MeterBallistics`; returns `clicked` to reset the clip lights |
| `ui.text(text, at, align, &style)` | text; `text_in` places it in a rect |
| `ui.svg(&svg, rect)` | an SVG picture, fitted to a rect |

Knobs and sliders follow the mouse: drag to change (Shift for fine
control), scroll over them, double-click or Alt-click to reset. Each returns a
`Response` saying whether it was hovered, dragged, changed or clicked.

Anything else you draw yourself on `ui.scene()`, a Vello `Scene`, with the
shapes of `ichos::vello::kurbo` and the colours and gradients of
`ichos::vello::peniko`:

```rust
use ichos::vello::kurbo::{Affine, RoundedRect};
use ichos::vello::peniko::{Color, Fill, Gradient};
use ichos::vello::Ui;

fn panel(ui: &mut Ui<'_>) {
    let (w, h) = (ui.width(), ui.height());
    let shape = RoundedRect::new(10.0, 10.0, w - 10.0, h - 10.0, 14.0);
    let shade = Gradient::new_linear((0.0, 10.0), (0.0, h - 10.0)).with_stops([
        Color::from_rgb8(0x2f, 0x3a, 0x44),
        Color::from_rgb8(0x1d, 0x23, 0x29),
    ]);
    ui.scene().fill(Fill::NonZero, Affine::IDENTITY, &shade, None, &shape);
}
```

`ichos::vello::layout` divides the window: `inset`, `columns`, `rows`,
`split_top` and `split_right` each take a `Rect` and return the parts.

## Skins

Each widget has a style struct of colours and sizes: `KnobStyle`,
`SliderStyle`, `ToggleStyle`, `SegmentedStyle`, `MeterStyle`. Start from
the default and change what you need:

```rust
use ichos::prelude::*;
use ichos::vello::peniko::Color;
use ichos::vello::{Knob, KnobStyle, Ui};

fn teal_knob(ui: &mut Ui<'_>, param: &FloatParam, cell: ichos::vello::kurbo::Rect) {
    let style = KnobStyle {
        fill: Color::from_rgb8(0x2c, 0xc4, 0xb0),
        ..Default::default()
    };
    Knob::new(param).style(style).show_labelled(ui, cell);
}
```

For a designer's artwork, give a knob two SVG layers: a body that stays
still, and a pointer, drawn pointing straight up, that turns with the
value. Load them once, outside the drawing function:

```rust
use ichos::prelude::*;
use ichos::vello::{Knob, Svg, VelloEditor};

#[derive(Params)]
struct DriveParams {
    drive: FloatParam,
}

const BODY: &str = r##"<svg xmlns="http://www.w3.org/2000/svg" width="64" height="64">
  <circle cx="32" cy="32" r="30" fill="#33373d"/></svg>"##;
const POINTER: &str = r##"<svg xmlns="http://www.w3.org/2000/svg" width="64" height="64">
  <rect x="30" y="6" width="4" height="18" rx="2" fill="#f2f2f2"/></svg>"##;

fn editor(params: Arc<DriveParams>) -> Box<dyn Editor> {
    let body = Svg::from_str(BODY).expect("valid SVG");
    let pointer = Svg::from_str(POINTER).expect("valid SVG");
    VelloEditor::new((200, 200), params, move |ui, params| {
        Knob::new(&params.drive)
            .svg(&body, &pointer)
            .show_labelled(ui, ui.rect());
    })
    .boxed()
}
```

`include_str!` or `include_bytes!` (with `Svg::from_bytes`) keeps the files
next to your code.

## Text

Text is drawn with [Inter], built in. `TextStyle` sets the size, weight
(100 to 900: Inter is a variable font), colour and family. To use another
font, add its file with `with_font(include_bytes!("..."))` and set
`family` to its family name.

## egui on top

A Vello editor also runs egui, drawn over the scene, so the egui tools work
in it:

- Right-click a knob, slider, switch or segmented control for its menu:
  *Type a Value…*, *Reset to Default*, and MIDI learn when the host has a
  MIDI map ([MIDI learn](midi-learn.md)).
- Click a labelled knob's value to type a new one. Enter sets it, Escape
  cancels.
- `ui.egui_in(id, rect, |ui| ...)` puts any egui widgets in a rect of the
  editor: the preset bar, undo buttons, a file slot.

```rust
use ichos::gui::{PresetBar, undo_buttons};
use ichos::prelude::*;
use ichos::vello::{VelloEditor, layout};

#[derive(Params)]
struct DelayParams {
    mix: FloatParam,
}

struct State {
    params: Arc<DelayParams>,
    presets: PresetBar,
}

fn editor(state: State) -> Box<dyn Editor> {
    VelloEditor::new((420, 200), state, |ui, state| {
        let (bar, _rest) = layout::split_top(layout::inset(ui.rect(), 16.0), 22.0, 12.0);
        let (presets, undo) = layout::split_right(bar, 110.0, 8.0);
        let State { params, presets: bar } = state;
        ui.egui_in("presets", presets, |ui| bar.show(ui, &**params, None));
        ui.egui_in("undo", undo, |ui| undo_buttons(ui, &**params));
    })
    .boxed()
}
```

egui gets the mouse only over its own widgets; everywhere else it goes to
the Vello widgets. Keys go to egui while one of its text fields has focus,
and on to the DAW otherwise, so the DAW's shortcuts keep working.

## When there's no GPU

wgpu needs a GPU it can draw with: Metal on macOS, Vulkan, DirectX 12 or
OpenGL elsewhere. Some machines don't have one it can use: an old graphics
driver, a virtual machine, a remote desktop. Give the editor a fallback,
usually an egui editor of the same parameters, and it opens that instead:

```rust
use ichos::prelude::*;
use ichos::vello::{Knob, VelloEditor};

#[derive(Params)]
struct GainParams {
    gain: FloatParam,
}

fn editor(params: Arc<GainParams>) -> Box<dyn Editor> {
    let fallback = ichos::gui::create_editor((320, 120), params.clone(), |ui, params| {
        ichos::gui::generic_ui(ui, &**params);
    });
    VelloEditor::new((240, 220), params, |ui, params| {
        Knob::new(&params.gain).show_labelled(ui, ui.rect());
    })
    .with_fallback(fallback)
    .boxed()
}
```

The fallback opens when:

- wgpu finds no GPU adapter (checked once, the first time an editor opens);
- the Vello window fails to open: the fallback is used from then on;
- the `ICHOS_GUI` environment variable is `egui`. Set it to try your
  fallback, or to get round a GPU problem on one machine.

The editor reports the fallback's size to the host when the fallback will
be used. Without a fallback, the editor fails to open in those cases, and
the DAW shows its own generic controls.

The templates made with `--gui vello` come with a fallback.

[Vello]: https://github.com/linebender/vello
[wgpu]: https://wgpu.rs
[Inter]: https://rsms.me/inter/
