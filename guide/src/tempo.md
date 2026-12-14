# Tempo sync

`ichos::tempo` keeps time with the host, for delays in note lengths, synced
LFOs and step sequencers.

- `NoteValue` is a note length such as `1/8`, `1/8.` (dotted) or `1/16T`
  (triplet). It implements `ParamEnum`, so `EnumParam<NoteValue>` is a
  ready-made sync-rate parameter.
- `BeatClock` follows the host's tempo, bar and position. While the
  transport is stopped, or in a host that doesn't report position, it runs on
  by itself at the last tempo.
- `TempoLfo` and `StepSequencer` read the beat position from the clock, so
  they stay in phase with the song and with loops.

```rust,ignore
use ichos::tempo::{BeatClock, LfoShape, NoteValue, TempoLfo};

// in process():
self.clock.sync(&context.transport);
let rate = self.params.rate.value(); // an EnumParam<NoteValue>
let wobble = TempoLfo::new(rate, LfoShape::Sine).value(&self.clock);
let delay_samples = self.clock.samples(rate);
// … render the block, then:
self.clock.advance(buffer.frames());
```

`StepSequencer::process` reports each step's start and the end of its gate
at the exact sample, with swing and gate length. When the host jumps to a new
position, it closes the open gate.

The [modulation chapter](modulation.md#lfos-and-envelopes)'s `Lfo` can also
sync to a `BeatClock`, and the `delay` example's Sync switch sets its time as
a note length.
