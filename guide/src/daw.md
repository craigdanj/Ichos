# Working with the DAW

A plugin can tell the DAW more than its parameters. Everything here is
optional, and most of it is a line or two.

## Knob pages for hardware controllers

A controller with eight knobs shows a plugin's parameters eight at a time.
Without any help from you, Ichos hands them out in the order you declared
them. To put the ones that belong together on the same page, list the pages:

```rust,ignore
fn control_pages(&self) -> Vec<ControlPage> {
    vec![
        ControlPage::new("Filter", ["cutoff", "resonance", "drive"]),
        // "" leaves a knob free: the envelope starts on the second row of four
        ControlPage::new("Amp", ["volume", "", "", "", "attack", "decay", "sustain", "release"]),
        ControlPage::new("LFO 1", ["lfo1.rate", "lfo1.depth"]).in_section("Modulation"),
    ]
}
```

Put what a player reaches for most on the first page: that's the one they get
without touching anything. A page with more than eight parameters continues on
another. CLAP hosts such as Bitwig Studio use these; the other formats have no
equivalent.

## Names for keys

A drum machine's piano roll is easier to use when it says "Kick" and "Snare"
rather than C1 and D1. Keep a `NoteNames` in the plugin and return it:

```rust,ignore
fn note_names(&self) -> Option<Arc<NoteNames>> {
    Some(self.names.clone())
}
```

Fill it with `NoteNames::new([NoteName::new(36, "Kick"), NoteName::new(38, "Snare")])`.
When the player loads another kit, call `names.set(…)` from the editor or the
loader's thread (not from `process`) and the DAW shows the new ones. Only CLAP
plugins pass these on so far.

## How many notes at once

A CLAP host that modulates every note separately, as Bitwig Studio does, keeps
its own set of voices and matches it to yours. An instrument built on `Voices`
has the answer ready:

```rust,ignore
fn voice_info(&self) -> Option<VoiceInfo> {
    Some(self.voices.info())
}
```

It follows the settings: when the player switches to mono, the host hears
about it. It's read after every block, so return something you already have.

## Marks on mapped and automated knobs

CLAP hosts can say which parameters are on a hardware control or have
automation. The widgets of `ichos::gui` and `ichos-vello` show it with no code
from you: a dot in the top right corner for a hardware control, in the color of
its light, and one in the top left for automation. The automation dot is filled
while it plays, a ring while it doesn't, and struck through when the player has
taken over the knob. The tooltip says the same in words.

Your own widgets get the dots with the menu: `midi_learn_menu` in egui,
`ui.param_menu` in Vello. To draw them some other way, ask the editor's host:

```rust,ignore
if let Some(mark) = host.param_marks().and_then(|m| m.get(param.hash())) {
    // mark.hardware, mark.automation, mark.text()
}
```
