# Editors

A plugin's editor is its own window: the knobs and displays the user sees.
In a DAW it opens inside the host's plugin window; in the standalone app it
is the app's window. `Plugin::editor` returns one, or `None` for a plugin
with no interface (DAWs then show their own generic controls).

Ichos editors are drawn with [egui], an immediate-mode GUI library: you
write a function that draws the whole interface, and it runs every frame.
There's no widget tree to keep in sync with the parameters; you read them as
you draw.

## Making one

`create_editor` makes a fixed-size editor. For more options, use the
`EguiEditor` builder:

```rust
use ichos::gui::{EguiEditor, cpu_meter, egui, param_slider, undo_buttons};
use ichos::prelude::*;

#[derive(Params)]
struct FilterParams {
    cutoff: FloatParam,
    resonance: FloatParam,
}

fn editor(params: Arc<FilterParams>) -> Box<dyn Editor> {
    EguiEditor::new((480, 240), params, |ui, params| {
        ui.horizontal(|ui| {
            ui.heading("Filter");
            undo_buttons(ui, &**params);
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                cpu_meter(ui);
            });
        });
        ui.separator();
        param_slider(ui, &params.cutoff);
        param_slider(ui, &params.resonance);
    })
    .with_resizing((360, 180))
    .boxed()
}
```

The second argument is the editor's state: whatever the drawing function
needs. Usually that's the plugin's `Arc<Params>`, plus anything shared with
the audio thread (a meter, a loader, a preset bar). The function gets
`&mut` to it each frame.

- `.with_resizing(min)` lets the user or host resize the window, down to
  `min`. Lay out with egui's layouts rather than fixed positions and it
  adapts.
- `.with_icon(icon)` sets the standalone app's window and Dock icon. In a
  DAW, the host's icon is used.
- `.boxed()` gives the `Box<dyn Editor>` that `Plugin::editor` returns.

## Parameter widgets

These draw a parameter and send changes through the host properly: a
*begin edit* when a drag starts, values while it moves, an *end edit* when
it stops. That's how a DAW records automation and groups an undo step. Each
also has MIDI learn on right-click.

| Widget | For |
|---|---|
| `param_slider(ui, &param)` | any parameter, as a slider with its value and unit |
| `param_toggle(ui, &bool_param)` | a `BoolParam`, as a checkbox |
| `param_choice(ui, &enum_param)` | an `EnumParam`, as a drop-down |
| `generic_ui(ui, &*params)` | a control for every parameter, for prototyping |

Any egui widget library works for the rest of the interface. To make your own
parameter widget, get the host with `ichos::gui::gui_host(ui.ctx())` and call
`begin_edit`, `set_param` (normalized, `0.0..=1.0`) and `end_edit` around a
gesture.

## Undo and redo

Every egui editor records its parameter edits: one step per drag, click or
typed value (quick repeats on one control merge into one), and one per preset
load. `undo_buttons(ui, &*params)` adds Undo and Redo buttons and the ⌘Z / ⇧⌘Z
(Ctrl+Z / Ctrl+Y) shortcuts. `generic_ui` handles the shortcuts by itself;
`undo_shortcuts` adds just those. Undo replays the old values through the
host, so the DAW records them too.

To make several changes one undo step, such as a "randomise" button, wrap
them in `begin_group` and `end_group` on the `GuiHost`.

## Other widgets

Later chapters cover the rest of `ichos::gui`:

- `PresetBar`: browse, load and save presets ([Presets](presets.md)).
- `Keyboard`: an on-screen keyboard that plays the plugin
  ([Instruments](instruments.md)).
- `mod_matrix`: edit a modulation matrix ([Modulation](modulation.md)).
- `FileDialog`, `file_slot`, `drop_zone`: choose files
  ([Loading files](loading-files.md)).
- `level_meter`, `scope`, `spectrum`: show audio
  ([Meters](meters.md)).
- `cpu_meter`, `profile_view`: CPU load ([CPU meter](cpu.md)).

## Another GUI library

For an editor with its own look, drawn as vector graphics on the GPU, see
[Vector editors with Vello](vello-editors.md).

`Editor` is a small trait: open a window inside a parent the host gives you,
report its size, close it. egui and Vello are what Ichos provides, but any library that
can draw into a child window (an `NSView`, `HWND` or X11 window) can
implement it.

[egui]: https://github.com/emilk/egui
