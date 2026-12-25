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
