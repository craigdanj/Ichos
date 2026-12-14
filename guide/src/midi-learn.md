# MIDI learn

Any plugin that takes MIDI input can have hardware controllers linked to its
parameters, with no code from you.

In the editor, right-click any parameter widget from `ichos::gui` and choose
**MIDI Learn**, then move a knob on the controller. The same menu lists the
parameter's links and forgets them. For your own widgets, add the menu with
`ichos::gui::midi_learn_menu(ui, &response, param)`.

The wrapper applies the links before the plugin runs. A linked controller
becomes a sample-accurate parameter change, and the plugin doesn't also see
the CC. CLAP and VST3 tell the DAW about the change, so it can record it as
automation, and the links are saved with the project. Learning skips bank
select, the sustain pedal and channel-mode messages, which aren't meant for
parameters.

## In code

The links live in a `MidiMap`, which the editor reaches through its host.
`CcMapping` links one controller on one channel to a parameter, over a range
(reversed to invert):

```rust,ignore
use ichos::gui::gui_host;
use ichos::CcMapping;

if let Some(map) = gui_host(ui.ctx()).midi_map() {
    map.map(CcMapping { min: 1.0, max: 0.0, ..CcMapping::new(0, 74, params.cutoff.hash()) });
}
```

`MidiMap::learn(hash)` starts learning for a parameter, `forget(hash)` drops
its links and `mappings_for(hash)` lists them.
