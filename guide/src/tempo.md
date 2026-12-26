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

## In step with other apps: Ableton Link

`ichos::link` (feature `link`) shares tempo and beat with the music apps and
devices on the same network that speak Ableton Link: Live, many iPad apps,
grooveboxes. There's nothing to connect, and anyone can change the tempo.

A plugin doesn't need it, as its DAW has Link itself. It's for apps:

- Every standalone app has a `--link` option. The plugin's transport then
  follows the shared beat, so the tools above play along.
- An app of your own, such as a DAW, keeps a `Link`:

```rust,ignore
use ichos::link::{BlockClock, Link};

let link = Link::new(120.0);          // joins whoever is there, at their tempo
link.set_tempo(128.0);                // for everyone

// on the audio thread, without locks:
let heard = clock.start(link.now(), frames) + latency_micros; // a BlockClock
let state = link.state();
let phase = state.phase_at(heard, 4.0);       // where in the bar
let start = state.next_start(heard, 4.0);     // when to come in with the others
```

- All apps agree on the place in the bar, not on which bar it is.
- `set_playing` and `LinkState::playing` pass on play and stop. Follow them only
  if the user asks for it, as other apps do.
- It's our own implementation of the protocol, so it's free of the GPL that
  Ableton's library is under. "Ableton Link" is still their name: ask them before
  you advertise with it.
- On macOS, put an `NSLocalNetworkUsageDescription` in your app's `Info.plist`:
  the system shows it when it asks to let the app use the network.

> **Not yet tried with other makers' apps.** It reads and writes messages
> captured from Live and an iPad app byte for byte, and keeps Ichos apps within a
> millisecond of each other. How apps compare clocks is written from what's known
> of the protocol, without captured messages to check against.

The [modulation chapter](modulation.md#lfos-and-envelopes)'s `Lfo` can also
sync to a `BeatClock`, and the `delay` example's Sync switch sets its time as
a note length.
