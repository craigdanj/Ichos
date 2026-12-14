# Parameters

Parameters are the values a DAW can see, automate and save with a project:
gain, cutoff, waveform, number of voices. Each is an atomic, so the editor
writes and the audio thread reads without either waiting.

## The four kinds

```rust
use ichos::params::validate;
use ichos::prelude::*;

#[derive(Clone, Copy, PartialEq, Debug)]
enum Shape {
    Sine,
    Saw,
    Square,
}

impl ParamEnum for Shape {
    const NAMES: &'static [&'static str] = &["Sine", "Saw", "Square"];
    fn from_index(index: usize) -> Self {
        [Shape::Sine, Shape::Saw, Shape::Square][index]
    }
    fn index(self) -> usize {
        self as usize
    }
}

#[derive(Params)]
struct SynthParams {
    cutoff: FloatParam,
    voices: IntParam,
    shape: EnumParam<Shape>,
    bypass: BoolParam,
}

impl Default for SynthParams {
    fn default() -> Self {
        Self {
            cutoff: FloatParam::new("cutoff", "Cutoff", 2_000.0, FloatRange::skewed_around(20.0, 20_000.0, 1_000.0))
                .with_unit(" Hz")
                .with_decimals(0),
            voices: IntParam::new("voices", "Voices", 8, 1..=16),
            shape: EnumParam::new("shape", "Shape", Shape::Saw),
            bypass: BoolParam::new("bypass", "Bypass", false),
        }
    }
}

fn main() {
    let params = SynthParams::default();
    assert_eq!(params.voices.value(), 8);
    assert_eq!(params.shape.value(), Shape::Saw);

    // Every ID valid and unique: worth a test in every plugin.
    validate(&params).unwrap();
}
```

- **`FloatParam`** is a continuous value in a `FloatRange`. `Linear` spaces
  values evenly. `Skewed` gives more of the control's travel to one end,
  which suits frequencies and times; `FloatRange::skewed_around(min, max,
  center)` puts `center` at the middle of the knob.
- **`IntParam`** is a whole number in a range such as `1..=16`.
- **`EnumParam<E>`** is a choice between the variants of an enum that
  implements `ParamEnum` (a name for each, and a mapping to and from an
  index).
- **`BoolParam`** is a switch.

`value()` reads each as its own type: `f32`, `i32`, `E` or `bool`.

## IDs

Each parameter's ID is how projects, presets, automation and MIDI links find
it. Once you've shipped, **never change or reuse an ID**. Rename the display
name instead. IDs use `A-Z a-z 0-9 . _ -`, and `validate` checks that they're
well formed and unique; call it in a test.

Hosts identify parameters by number, so each ID is hashed to a stable
`ParamHash`. You'll see hashes in modulation routes, MIDI links and parameter
events; `param.hash()` gives one, and `params.find_hash(hash)` goes back.

## Grouping

`#[derive(Params)]` lists every field in order. Two field attributes change
that:

- `#[param(skip)]` for a field that isn't a parameter.
- `#[param(nested)]` for a field that is itself a `Params` struct, such as
  one per oscillator. Its parameters are listed in its place.

## Reading parameters in `process`

`value()` is a relaxed atomic load, cheap enough to call every block or every
sample. Ichos splits a block wherever the host automates a parameter, so the
value is right for every sample of each call to `process`. A block may
therefore arrive in pieces; that's normal.

Stepping straight to a new value clicks. Glide continuous parameters with a
`Smoother`, as in [the first plugin](first-plugin.md):

```rust,ignore
self.cutoff.set_target(self.params.cutoff.value()); // once per block
let cutoff = self.cutoff.next_sample();             // per sample
```

## Changing parameters yourself

The editor's widgets send changes through the host, so it can record
automation and undo. To change a parameter from your own editor code, do the
same with `GuiHost` (see [Editors](editors.md)): `begin_edit`, `set_param`,
`end_edit` for one gesture. Setting a parameter directly with
`set_normalized` changes the value but the DAW never hears about it.

## Polyphonic modulation

Mark a `FloatParam` `.with_poly_modulation()` and CLAP hosts such as Bitwig
can modulate it separately for each note. See
[Modulation](modulation.md#polyphonic-modulation-from-the-host).
