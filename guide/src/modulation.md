# Modulation

Modulation moves a parameter without the user touching it: an LFO sweeping a
filter, velocity opening it, aftertouch adding vibrato. In Ichos it comes
from two places, which add together: the host's polyphonic modulation, and
your own modulation matrix.

## Polyphonic modulation from the host

Mark a parameter `.with_poly_modulation()` and CLAP hosts such as Bitwig can
modulate it separately for each note:

```rust,ignore
let cutoff = FloatParam::new("cutoff", "Cutoff", 2_000.0, range).with_poly_modulation();
```

The modulation arrives as `EventKind::ParamMod` offsets that never change the
parameter itself. `Voices` keeps track of them per note (and the kind that
applies to every note), so a voice reads its own value:

```rust,ignore
let cutoff = note.modulate(&params.cutoff, smoothed_cutoff); // in plain units
```

VST3 has no polyphonic modulation, so there a voice just sees the parameter.

## The modulation matrix

`ichos::modulation::ModMatrix` routes sources to parameters, per voice. It
holds up to 32 routes, each with:

- a **source**: velocity, key, pressure, brightness, mod wheel, unison
  spread, a random value per note, or up to 32 of your own
  (`ModSource::custom(n)`), such as LFOs and envelopes;
- an optional **via** source that scales it (an LFO through the mod wheel);
- a **destination** parameter and an **amount**.

The editor changes it while the audio thread reads it, without locks. It's a
`PluginState`, so returning it from `Plugin::state` saves the routes with the
project.

Each block, take a snapshot of the routes. For each voice, fill in the
sources, apply the routes, and read parameters through the result. That also
adds the host's polyphonic modulation:

```rust,ignore
let routes = self.matrix.routes(); // once per block

// per voice, per chunk:
let mut sources = ModSources::from_note(note);
sources.set(ModSource::custom(0), voice.lfo.next_block(range.len()));
let cutoff = routes.apply(&sources).modulate_note(note, &params.cutoff, cutoff_now);
```

`ichos::gui::mod_matrix` draws an editor for it:

```rust,ignore
let sources = [ModSource::BUILT_IN.as_slice(), &[(ModSource::custom(0), "LFO")]].concat();
mod_matrix(ui, &matrix, &sources, &[&params.cutoff, &params.resonance]);
```

## LFOs and envelopes

`ichos::modulation` also has two sources to feed the matrix.

`Lfo` runs at a rate in Hz, or synced to the host's tempo
(`LfoRate::Sync(NoteValue)`), staying in phase with the song when
free-running. It can run freely, restart with each note, or run once per
note, and has a delay, a fade-in, and smoothing for stepped shapes:

```rust,ignore
let mut lfo = Lfo::new(sample_rate);
lfo.set(LfoSettings {
    rate: LfoRate::Hz(5.0),
    shape: LfoShape::Triangle,
    trigger: LfoTrigger::Retrigger,
    fade: 0.5,
    ..LfoSettings::default()
});
```

`ModEnvelope` is a delay–attack–hold–decay–sustain–release envelope. Each
segment takes exactly its set time and has its own curve, and it never jumps
when a note starts or ends part-way through.

Both run per sample (`next_sample()`) or per control chunk
(`next_block(frames)`: the value for the chunk, then moved on by its
length), and keep exact time either way. The poly-synth example gives each
voice an LFO and a mod envelope and routes aftertouch to its filter.
