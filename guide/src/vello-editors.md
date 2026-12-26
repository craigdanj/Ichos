# Vector editors with Vello

[Editors](editors.md) are drawn with egui by default: quick to build, but they
look like egui. For an editor with its own look (shaded knobs, your own
artwork, crisp at any size), Ichos can draw it with [Vello], a vector
renderer that runs on the GPU through [wgpu].

You still write one function that draws the whole editor every frame, and
read the parameters as you draw, as with egui. What changes is how it's
drawn: shapes, gradients, text and SVG go into a Vello scene, so there is no
pixel art to scale and you choose every colour.

Vello editors need the `vello` feature of `ichos`.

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
use ichos::vello::{Chassis, Knob, Module, Vec2, VelloEditor, layout};

#[derive(Params)]
struct FilterParams {
    cutoff: FloatParam,
    resonance: FloatParam,
    bypass: BoolParam,
}

fn editor(params: Arc<FilterParams>) -> Box<dyn Editor> {
    VelloEditor::new((420, 300), params, |ui, params| {
        let inside = Chassis::new().show(ui, ui.rect());
        let module = Module::new("FILTER").show(ui, inside);
        let bypass = layout::split_right(module.header, 100.0, 0.0).1;
        ui.switch(&params.bypass, bypass.min + Vec2::new(0.0, 8.0));
        let cells = layout::columns(module.body, 2, 16.0);
        Knob::new(&params.cutoff).arc(true).show_labelled(ui, cells[0]);
        Knob::new(&params.resonance).arc(true).show_labelled(ui, cells[1]);
    })
    .boxed()
}
```

Geometry and colours are egui's types (`Pos2`, `Vec2`, `Rect`, `Color32`,
`Align2`), re-exported from `ichos::vello`, so layout code moves easily
between a Vello editor and an egui one. `with_scaling(min_scale)` makes the
window resizable and scales the whole panel to fit, keeping its shape, down
to `min_scale` of its size (0.75 is three quarters; the templates use it).
`with_resizing(min_size)` instead lets the window take any size, and the
drawing function lays the panel out to fit `ui.rect()`. `with_theme` sets the starting [theme](#themes),
`with_background` the colour behind everything (the theme's by default),
`with_font` adds a font (see [Text](#text)), and `with_icon` gives the
standalone app an icon (its Dock icon on a Mac).

The widgets send changes through the host as the egui ones do: a *begin
edit* when a drag starts, values while it moves, an *end edit* when it
stops, so DAWs record automation and undo steps. Each edit is also recorded
for the editor's own undo.

## Widgets

| Widget | For |
|---|---|
| `Knob::new(&param).show(ui, centre)` | a knob centred on a point; `ui.knob(&param, centre, radius)` for short |
| `Knob::new(&param).show_labelled(ui, cell)` | a knob as big as fits `cell`, its name underneath |
| `Fader::new(&param).show(ui, rect)` | a fader filling `rect`: vertical if it's taller than wide; `.meter(level)` shows a signal in its slot |
| `ui.switch(&param, at)` | a `BoolParam`, as a slide switch with its name |
| `ui.segmented(&param, rect)` | an `EnumParam` or `IntParam`, a segment per value |
| `ui.meter(readings, rect)` | levels from a `MeterBallistics`; returns `clicked` to reset the clip lights |
| `Meter::db(db, floor).show(ui, rect)` | one level bar; `.segments(n)` for LEDs, `Meter::gain_reduction` for a compressor |
| `Chassis::new().show(ui, rect)` | the device's body; returns the space inside |
| `Module::new("TITLE").show(ui, rect)` | a panel with an engraved title; returns its `header` and `body` |
| `caption(ui, pos, anchor, text)` | an engraved label |
| `paint_icon(&mut ui.painter(), icon, rect, colour)` | one of 40-odd `Icon`s: power, play, loop, waveforms… |
| `ui.text(pos, anchor, text, &style)` | text; `text_in` places it in a rect |
| `ui.svg(&svg, rect)` | an SVG picture, fitted to a rect |

Beyond those, `ichos::vello` has most of what a plugin's panel needs. Each
works on a parameter, or on a value of your own (see below):

| Group | Widgets |
|---|---|
| Buttons and lights | `PillButton`, `IconButton`, `ToggleChip`, `Led`, `Switch` |
| Choosing | `Segmented`, `Selector` (a value with arrows), `RailSelector` (a rotary-style rail of stops), `ParameterList` (every parameter as an editable row) |
| Displays | `ValueDisplay` (an LCD readout), `Scope`, `Analyzer` (a spectrum, with labelled bands) |
| Metering | `LevelMeter`, `LevelFader` (a fader over a meter), `VuMeter` with `VuBallistics`, `Goniometer`, `CorrelationMeter`, `Tuner` |
| Dynamics | `CompressorCurve`, `Multiband`, `MacroRing` (a knob with modulation segments around it) |
| Editors | `EqEditor` with `EqBand`s, `EnvelopeEditor` (`Adsr`), `XyPad`, `LfoDisplay` |
| Keys | `Keyboard` (returns `NoteEvent`s), `Wheel` (pitch and modulation), `PianoRoll` |
| Samples | `WaveformView` (selection and playhead), `WavetableView` |
| Sequencing | `StepSequencer`, `DrumPads`, `ModMatrix` |
| Ranges | `RangeSlider`, `FilterRange` (a high-pass and low-pass pair on a log scale) |
| Arranging | `TimelineView` with `Ruler`, `Timeline` (lanes of clips and automation, returning `TimelineEvent`s), `TrackHeader`, `VelocityLane` |
| Mixing and transport | `ChannelStrip`, `TransportBar`, `NumberBox` (drag or type a number), `PresetBar` |

Widgets that edit something bigger than a number (a keyboard, a timeline,
a step sequencer) take your data by `&mut` and return what happened, for
you to apply: notes played, a clip moved, a preset to load.

The widgets example shows them all, a page per group, in each theme:

```sh
cargo run -p ichos-vello --release --example widgets
```

Knobs have options for the look: `.arc(true)` for a value arc,
`.end_dots(true)`, `.ticks(n)` for scale dots, `.led_ring(true)`,
`.value_inside(unit)` to print the value on the cap, `.modulation(below,
above)` and `.mod_live(position)` for a modulation ring, `.bipolar()`,
`.range_labels("-60", "+12")`, and `.small()`, `.large()` or `.diameter(d)`.

Knobs and faders follow the mouse: drag to change (Shift for fine control),
scroll over them, double-click or Alt-click to reset. Each widget returns a
`Response` saying whether it was hovered, dragged, changed or clicked.

Every value widget also works on a number of your own rather than a
parameter, such as a zoom level or a setting kept in your state:
`Knob::value(&mut zoom, 1.0..=8.0)`, `Fader::value(...)`,
`Switch::new(&mut solo)`, `Segmented::new(Choice::index(&mut mode,
&["A", "B"]))`. Those change the number directly and send nothing to the
host.

Anything else you draw with `ui.painter()`: rounded rectangles, circles,
arcs, lines, gradients, soft shadows and glows, and text, in the same types:

```rust
use ichos::vello::{Color32, Pos2, Stroke, Ui, Vec2};

fn badge(ui: &mut Ui<'_>, centre: Pos2) {
    let mut p = ui.painter();
    p.soft_circle(centre + Vec2::new(0.0, 3.0), 20.0, Color32::from_black_alpha(90), 10.0);
    p.disc_gradient(centre, 18.0, Color32::from_rgb(90, 96, 110), Color32::from_rgb(40, 44, 52));
    p.circle_stroke(centre, 18.0, Stroke::new(1.0, Color32::from_white_alpha(40)));
}
```

`p.scene()` is the Vello `Scene` itself, for anything else, with the shapes
of `ichos::vello::kurbo` and the brushes of `ichos::vello::peniko`.

`ichos::vello::layout` divides the window: `inset`, `columns`,
`columns_weighted`, `rows`, `split_top`, `split_bottom`, `split_left` and
`split_right` each take a `Rect` and return the parts.

## Themes

Widgets don't hold their own colours: a `Theme` draws them all. It has
three parts:

- a `Palette`: every colour, from the background and panels to the text
  and the accent. `Palette::slate()` is the default; `amber()`,
  `graphite()`, `vintage()`, `scifi()`, `field_radio()`, `frost()` and
  `daylight()` come built in.
- a `Skin`: how each kind of control is drawn. `Theme::skeuomorphic()`
  (machined panels, sculpted knobs, glowing lights) is the default;
  `Theme::flat()` is minimal, `Theme::vintage()` is cream panels and
  scalloped Bakelite knobs, `Theme::chroma_metallic()` is chrome knobs on
  deep, glowing colour, `Theme::scifi()` is navy glass with cyan light,
  `Theme::field_radio()` is hammered olive paint with bakelite bar knobs and
  green phosphor screens, and `Theme::frost()` is frosted glass with icicles,
  brushed metal knobs and round buttons cut like crystals.
- `Typography`: the font and sizes.

The palette and skin swap independently, and at any time:

```rust
use ichos::prelude::*;
use ichos::vello::{Knob, KnobStyle, Accent, Palette, Theme, VelloEditor};

#[derive(Params)]
struct AmpParams {
    drive: FloatParam,
    tone: FloatParam,
}

fn editor(params: Arc<AmpParams>) -> Box<dyn Editor> {
    VelloEditor::new((300, 200), params, |ui, params| {
        let cells = ichos::vello::layout::columns(ui.rect(), 2, 0.0);
        Knob::new(&params.drive).style(KnobStyle::Brass).show_labelled(ui, cells[0]);
        // One panel in another theme.
        ui.with_theme(Theme::flat().with_palette(Palette::daylight()), |ui| {
            Knob::new(&params.tone).accent(Accent::GREEN).show_labelled(ui, cells[1]);
        });
    })
    .with_theme(Theme::skeuomorphic().with_palette(Palette::amber()))
    .boxed()
}
```

`ui.set_theme(theme)` changes the editor's theme from the next widget on,
for a skin switcher, say. A single widget can still override its accent
with `.accent(colour)`, and knobs take a cap with `.style(KnobStyle::Black)`,
`Silver` or `Brass`.

For a look of your own, implement the `Skin` trait
(`ichos::vello::skin`). Each widget describes what it needs drawn with a
small "look" struct (`KnobLook`, `FaderLook`, `ButtonLook`…) and hands it to
the skin with a `Painter`. Delegate to a built-in skin for anything you
don't change.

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

- Right-click a knob, fader, switch or segmented control for its menu:
  *Type a Value…*, *Reset to Default*, and MIDI learn when the host has a
  MIDI map ([MIDI learn](midi-learn.md)).
- Click a labelled knob's label to type a new value. Enter sets it,
  Escape cancels.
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

## Screen readers and the keyboard

Vello editors work with screen readers: VoiceOver on macOS, Narrator and
NVDA on Windows, Orca on Linux. The built-in parameter widgets (knobs,
faders, switches, buttons, segmented switches, selectors, value displays)
tell the screen reader what they are, their parameter's name and its value,
and a screen reader can change them. Changes reach the host as ordinary
edits, so they're automated and undoable like mouse edits.

The keyboard works too. Tab and Shift-Tab move between controls, outlining
the focused one. The arrow keys nudge it (Shift for fine steps), Page Up and
Page Down move it further, Home and End go to its ends, and Space or Return
toggles or presses it. Escape leaves it. While no control has focus, keys
other than Tab go on to the host, so its shortcuts keep working.

A widget of your own describes itself each frame and applies what comes
back:

```rust,ignore
use ichos_vello::{AccessAction, AccessRole, Description, Id};

let id = Id::new("hold");
let desc = Description::new(AccessRole::Switch, "Hold").toggled(*on);
for action in ui.describe(id, rect, desc) {
    if action == AccessAction::Activate {
        *on = !*on;
    }
}
if ui.pressed_in(rect) {
    ui.take_focus(id);
}
```

Meters aren't announced: their values change every frame. Widgets drawn in
the egui overlay (the preset bar, parameter menus) aren't in the tree yet.
Screen reader support is the `accessibility` feature, on by default; turn it
off with `default-features = false, features = ["egui"]`. The keyboard
works either way.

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

- wgpu finds no GPU adapter (checked once, the first time an editor opens),
  or only Windows' software renderer, which crashes running Vello;
- the Vello window fails to open: the fallback is used from then on;
- the `ICHOS_GUI` environment variable is `egui`. Set it to try your
  fallback, or to get round a GPU problem on one machine.

The editor reports the fallback's size to the host when the fallback will
be used. Without a fallback, the editor fails to open in those cases, and
the DAW shows its own generic controls. That can also happen with one: an
egui editor needs OpenGL 2, which Windows doesn't have without a graphics
driver.

The templates made with `--gui vello` come with a fallback.

[Vello]: https://github.com/linebender/vello
[wgpu]: https://wgpu.rs
[Inter]: https://rsms.me/inter/
