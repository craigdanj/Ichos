# Processing audio

`process` is where your plugin makes sound. The host calls it on its audio
thread, once per block of a few hundred samples, and needs it back well
before the block's time is up: at 48 kHz, a 256-sample block lasts 5.3 ms.

## The buffer

`Buffer` holds the audio for one block, one slice per channel (planar). It's
processed in place: it holds the input when `process` starts, and whatever is
in it when `process` returns is the output. An instrument's buffer starts
silent.

| Method | Does |
|---|---|
| `frames()` | the block length, which may change from call to call |
| `channel_count()` | how many channels |
| `channel(i)`, `channel_mut(i)` | one channel's samples |
| `channels()`, `channels_mut()` | every channel in turn |
| `clear()` | silence |
| `apply_gain(g)` | multiply everything by `g` |
| `copy_to_all(i)` | copy channel `i` to the others (mono to stereo) |
| `peak()` | the loudest sample |

Blocks can be any length up to `ProcessConfig::max_block_frames`, including
very short ones: Ichos splits a block wherever a parameter is automated, so
every sample sees the right value.

## The context

`ProcessContext` carries everything else for the block:

- `events`: notes, MIDI and host modulation, each with a `time`, its sample
  offset in this block, in order.
- `output_events`: where to send events back (MIDI out, or notes ending).
- `transport`: the host's tempo, time signature, position and play state.
  Any of these can be missing (`None`), since not every host knows them.
- `sidechain`: the sidechain input's channels, if the plugin has one.
- `sample_rate`.

## Events, sample-accurately

An event at `time` 100 should take effect at sample 100, not at the start of
the block. The usual way is to process up to each event, apply it, and carry
on. Here's a gate that only lets audio through while a MIDI note is held:

```rust
use ichos::prelude::*;
use ichos::{OfflineRender, render_offline};
use std::ops::Range;

#[derive(Params)]
struct GateParams {
    depth: FloatParam,
}

struct Gate {
    params: Arc<GateParams>,
    held: usize,
}

impl Default for Gate {
    fn default() -> Self {
        let depth = FloatParam::new("depth", "Depth", 1.0, FloatRange::Linear { min: 0.0, max: 1.0 });
        Self { params: Arc::new(GateParams { depth }), held: 0 }
    }
}

impl Gate {
    fn apply(&self, buffer: &mut Buffer, range: Range<usize>, closed: f32) {
        let gain = if self.held > 0 { 1.0 } else { closed };
        for channel in buffer.channels_mut() {
            for sample in &mut channel[range.clone()] {
                *sample *= gain;
            }
        }
    }
}

impl Plugin for Gate {
    const INFO: PluginInfo = PluginInfo {
        name: "Gate",
        vendor: "Me",
        id: "com.example.gate",
        wants_midi: true,
        ..PluginInfo::effect()
    };
    type Params = GateParams;

    fn params(&self) -> Arc<GateParams> {
        self.params.clone()
    }

    fn process(&mut self, buffer: &mut Buffer, context: &mut ProcessContext) -> ProcessStatus {
        let closed = 1.0 - self.params.depth.value();
        let mut start = 0;
        for event in context.events {
            let at = (event.time as usize).min(buffer.frames());
            self.apply(buffer, start..at, closed);
            start = at;
            match event.kind {
                EventKind::NoteOn { .. } => self.held += 1,
                EventKind::NoteOff { .. } => self.held = self.held.saturating_sub(1),
                _ => {}
            }
        }
        self.apply(buffer, start..buffer.frames(), closed);
        ProcessStatus::Normal
    }
}

fn main() {
    let note_on = EventKind::NoteOn { channel: 0, key: 60, velocity: 1.0, note_id: -1 };
    let note_off = EventKind::NoteOff { channel: 0, key: 60, velocity: 0.0, note_id: -1 };
    let input = vec![vec![1.0; 400]; 2];
    let out = render_offline(&mut Gate::default(), &OfflineRender {
        frames: 400,
        block_frames: 128,
        input: &input,
        events: &[Event::new(100, note_on), Event::new(300, note_off)],
        ..OfflineRender::default()
    });
    assert_eq!(out.audio[0][99], 0.0);
    assert_eq!(out.audio[0][100], 1.0);
    assert_eq!(out.audio[0][299], 1.0);
    assert_eq!(out.audio[0][300], 0.0);
}
```

`EventKind` will gain new kinds of event, so a `match` on it needs a `_` arm.

For instruments, `Voices` does this splitting for you and hands each voice
its notes; see [Instruments](instruments.md).

## What `process` returns

- `ProcessStatus::Normal`: carry on.
- `ProcessStatus::Sleep`: the output is silent and will stay so until new
  input or events arrive, so the host may skip calling `process`. An
  instrument with no notes playing can return this.
- `ProcessStatus::Error(why)`: something went wrong; the block is silenced.

If `process` panics, Ichos catches it at the boundary and the plugin goes
silent rather than taking the DAW down with it. Output is also cleaned of
NaN and infinity before the host sees it.

## Latency and tail

- `latency_samples()`: if your plugin delays its output (a look-ahead
  limiter, linear-phase EQ), say by how much, and the DAW will line it up
  with the other tracks.
- `tail()`: how long sound continues after the input stops: `Tail::None`,
  `Tail::Samples(n)` for a reverb or delay, or `Tail::Infinite`. Hosts use it
  to decide when they can stop processing a silent track.

## Testing

`render_offline` runs a plugin over a stretch of audio and events, block by
block, as a host would, and returns what it made, any events it sent, and how
much CPU it used. `ichos::render` is a shorthand for instruments. The example
above is a test as it stands; put tests like it in your crate's `tests/`
folder. In debug builds they also catch any allocation in `process` (see
[Catching real-time mistakes](realtime-safety.md)).

To call `process` yourself, build a context with `ProcessContext::new(events,
&mut output, sample_rate)` and `ProcessConfig::default()` for `prepare`.
