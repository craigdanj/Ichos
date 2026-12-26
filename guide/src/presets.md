# Presets and saved state

## Projects

Hosts save each plugin's state in their projects. Ichos saves every
parameter for you, by ID, so a project made with an older version of your
plugin still loads after you add parameters: new ones take their defaults.

State that isn't a parameter, such as a loaded sample's path, a modulation
matrix or a wavetable, goes in a `PluginState`: two methods, `save` to bytes
and `load` from them. Return it from `Plugin::state` and it's saved with the
parameters. Hosts call these on the main thread, possibly while audio runs,
so share it with the audio thread the way the editor does: atomics, queues or
`Arc` swaps. On load, parameters are restored first, then your state.

## Presets

A `Preset` is a named snapshot of the parameters (plus any `PluginState`),
stored as a small text file:

```text
ichos-preset 1
name = Bright Lead
category = Leads
author = Ichos
comment = Saw with a resonant, open filter.
tags = bright, mono
ichos-state 1
wave = 2
cutoff = 6500
resonance = 4
```

A `PresetLibrary` holds the factory presets you ship and the user's own,
which it saves in the platform's preset folder
(`~/Library/Audio/Presets/<vendor>/<name>` on macOS). Embed factory presets
in the plugin with `include_str!`:

```rust,ignore
const FACTORY: &[&str] = &[
    include_str!("../presets/bright-lead.ichospreset"),
    include_str!("../presets/soft-pad.ichospreset"),
];

fn factory_presets() -> Vec<Preset> {
    FACTORY.iter().map(|text| Preset::parse(text).expect("valid")).collect()
}
```

## A preset bar

`ichos::gui::PresetBar` gives an editor ‹ › buttons, a preset browser, an A/B
switch, **Save** and **Delete**:

```rust,ignore
// in the editor's state:
let presets = PresetBar::new(PresetLibrary::new(&Self::INFO, Self::factory_presets()));
// each frame:
presets.show(ui, &*params, None);
```

Loading a preset sends each change through the host as an edit, so DAWs
record it, and it's one step to undo.

Clicking the preset's name opens the browser. It finds presets by the words
you type, category, tags and favourites (the stars), and stays open while you
try them. The ‹ › buttons and the up and down keys step through what it
found. Favourites are kept in the user preset folder.

**A** switches to a second sound, **B**, and back. Both start the same; each
keeps its own edits and preset, so you can compare before and after, or two
presets. "Copy A to B" in the browser makes them the same again.

## Random sounds and morphing

At the bottom of the browser, **Randomise** moves the knobs by chance. The
percentage says how far: a small one gives variations of the sound you have,
100% anything at all. **Locks** lists the knobs to leave alone. Anything with
"output", "volume" or "master" in its name starts locked, so a random sound
isn't a painfully loud one, and `PresetBar::with_locked(&["mix"])` locks more.

**Morph** glides between the sounds in A and B: load one preset in each, then
drag. Knobs glide, and switches and choices change over halfway. A plugin's
own state, such as a loaded sample, can't be blended and stays. Each roll or
glide is one step to undo.

In your own code these are `ichos::core::randomize`, `Morph` and
`PresetLibrary::morph_to`.

## Your own controls

For your own controls, `PresetLibrary` does the work: `search` with a
`PresetFilter`, `set_favourite`, `step_in`, `compare_switch` and
`compare_copy`.

## Presets in the DAW's browser

Return the same presets from `Plugin::factory_presets()` and they also show
up in each DAW's own preset browser, followed by the user's saved ones:

| Format | How |
|---|---|
| CLAP | a preset-discovery factory (factory presets inside the plugin, the user folder as files) and the `preset-load` extension |
| AU | factory presets, through the CLAP ones |
| VST3 | a program list and a program-change parameter |
| LV2 | presets in the bundle's Turtle (factory only; LV2 hosts keep users' presets themselves) |

A preset chosen in the DAW sets every parameter except bypass. The editor's
`PresetBar` stays in step with the DAW through a shared `PresetSync`: it
shows the preset the DAW loaded, and a preset loaded in the bar becomes the
VST3 host's current program.
