# Tuning

`Voices` plays in twelve-tone equal temperament until you give it another
tuning. Microtonal and historical tunings come from two places: files the
user loads, and MTS-ESP, which retunes every plugin in a project at once.

## Scala files

`ichos::tuning` reads Scala scales (`.scl`, the intervals) and keyboard maps
(`.kbm`, which key plays which degree, and the reference pitch) into a
`Tuning`: a pitch for every MIDI key, or none for keys the map leaves out.

```rust,ignore
use ichos::tuning::{KeyboardMap, Scale, Tuning};

let tuning = Tuning::new(&Scale::parse(&scl)?, &KeyboardMap::parse(&kbm)?);
```

Parse files off the audio thread, with a [loader](loading-files.md), and copy
the finished `Tuning` in. In `process`, when it changes:

```rust,ignore
self.voices.set_tuning(&tuning);
```

Held notes retune on the spot, glides run between tuned pitches, pitch bend
and tuning expressions work on top, and keys the map leaves out don't play.

`Scale::equal(steps, period_cents)` and `KeyboardMap::linear(...)` build the
common cases in code, such as 19 equal steps to the octave.

## MTS-ESP

With MTS-ESP, one plugin (the *master*, such as MTS-ESP Suite or Bitwig's
tuning device) sets the tuning and every client plugin in the project
follows. Make an `ichos::mts::MtsClient` when the plugin is created and poll
it each block:

```rust,ignore
// when created:
let mts = MtsClient::connect();
// in process():
if self.mts.update(&mut self.tuning, None) {
    self.voices.set_tuning(&self.tuning);
}
```

It loads the user's installed `libMTS` at run time, so there's nothing to
link or ship. Without MTS-ESP installed it simply never has a master, and
`MtsClient::connect_to(path)` reports why a particular library couldn't load
as an `MtsError`.
