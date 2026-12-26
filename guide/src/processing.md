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

## Oversampling

Distortion, saturation, clipping and other nonlinear processing make
harmonics above half the sample rate. Those can't exist at that rate, so they
fold back down as aliasing: inharmonic tones that make distortion sound harsh
and digital. Running the processing at a higher rate leaves room for them,
so they can be filtered out before coming back down.

One line in your `Plugin` does that for the whole of `process`:

```rust,ignore
const OVERSAMPLING: Oversampling = Oversampling::linear(4);
```

The wrapper upsamples the input, calls `prepare` and `process` at 4× the
host's rate (the sample rate, block sizes, event times and transport
position are all at that rate), then filters and downsamples the output. The
filters' latency is reported to the host, which compensates for it. A hard
clipper on a 7 kHz sine at 48 kHz measures 15 dB of aliasing below the
fundamental without oversampling and 45 dB below with 4×.

- `Oversampling::linear(n)`: linear-phase filters. No phase change; a little
  more latency.
- `Oversampling::minimum_phase(n)`: a few samples of latency and a quarter
  of the filtering work, with some phase shift near 20 kHz. Better for live
  playing.

`n` is 2, 4, 8 or 16. Linear-phase 4× costs about 0.4 % of one core per
channel on an Apple silicon Mac, on top of your own processing, which now
runs four times as often. Report `latency_samples` and `tail` at the
oversampled rate; the wrapper converts them. Oversampled plugins process in
`f32`, even in double-precision hosts.

To oversample only part of your processing, use `ichos::dsp::Oversampler`
around that part instead.

## Exports

`context.realtime` is `false` while the DAW renders offline (an export, a
bounce, a freeze). There's no deadline then, so it's the moment for a slower,
better method: more oversampling, a finer interpolation. Keep the sound
recognisably the same, since people mix by what they heard live, and keep the
latency the same too. `ProcessConfig::realtime` says the same in `prepare`,
but a DAW may switch without preparing again, so go by the context's.

## Latency and tail

- `latency_samples()`: if your plugin delays its output (a look-ahead
  limiter, linear-phase EQ), say by how much, and the DAW will line it up
  with the other tracks. It may change while playing, when a quality setting
  does, say: return the new value and the DAW is asked to line things up
  again. Most stop and prepare the plugin for that, leaving a short gap, so
  don't tie it to something that moves all the time. It's read after every
  block on the audio thread, so return a number you already have.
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

### Has the sound changed?

A test can keep watch over how your plugin sounds, so that tidying up its code,
or updating Ichos, doesn't change people's songs by accident:

```rust,ignore
#[test]
fn lead_sounds_the_same() {
    let sound = ichos::render(&mut MySynth::default(), 48_000.0, 256, 24_000, &notes);
    ichos::io::SoundTest::new("tests/sounds/lead.flac")
        .check(&sound, 48_000.0)
        .unwrap();
}
```

The first run saves the sound: listen to it and commit the file. When it
changes later on, the test fails and tells you how:

```text
tests/sounds/lead.flac sounds different now:
- it starts at 0.23 s
- the difference is loudest at 0.41 s in channel 1: -31.2 dB, with the sound at -14.0 dB there (-80 dB is allowed)
- it's -0.4 dB overall
- around 8000 Hz: -3.1 dB
The new sound is in tests/sounds/lead.new.flac. If that's how it should be, run the tests again with ICHOS_UPDATE_SOUNDS=1.
```

Half a second of each preset is plenty. The poly-synth example has such a test.
Differences below -80 dB pass, as computers differ a little in their maths.

To call `process` yourself, build a context with `ProcessContext::new(events,
&mut output, sample_rate)` and `ProcessConfig::default()` for `prepare`.
