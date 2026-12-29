# Physical modelling

A sampled instrument plays recordings. A modelled one works out the sound as
you play: it has a string, a column of air or a bar of wood, and you pluck,
blow or strike it. Every note then answers to how it's played, there's nothing
to download, and the instrument can be one nobody has built.

`ichos::dsp::physical` has the parts:

| Part | What it is | Good for |
|---|---|---|
| `ModelString` | a string to pluck, strike or feed | guitar, harp, bass, clavinet |
| `Tube` | a column of air | the body of a wind instrument, a drain pipe |
| `Reed` | what blows a tube shut at one end | clarinet |
| `Jet` | what blows a tube open at both | flute, recorder, organ pipe |
| `ModalBody` | anything solid that rings | marimba, bells, drums, a guitar's body |

They're `f32` in and `f32` out, allocate only in `new`, and are light enough for
one per voice. Each stays in tune over the whole keyboard by itself.

## A plucked string

A voice needs little more than the string. It has no envelope: the string fades
as strings do, and says when it has fallen silent.

```rust
use ichos::dsp::physical::{ModelString, StringSettings};
use ichos::prelude::*;
use ichos::voices::{NoteState, Voice, VoiceConfig, Voices};

struct GuitarString(ModelString);

impl Voice for GuitarString {
    fn start(&mut self, note: &NoteState) {
        // Tuning it afresh also lifts the damping of the note before.
        self.0.set(note.frequency(), StringSettings::default());
        // Harder playing is louder and brighter.
        self.0.pluck(note.velocity, 0.3 + 0.6 * note.velocity);
    }
    fn release(&mut self, _: &NoteState) {
        self.0.damp(0.15); // the finger comes down on it
    }
    fn is_active(&self) -> bool {
        self.0.is_active()
    }
    fn reset(&mut self) {
        self.0.reset();
    }
}

fn main() {
    let mut guitar = Voices::new(VoiceConfig { polyphony: 6, ..VoiceConfig::default() }, 48_000.0, |_| {
        GuitarString(ModelString::new(48_000.0, 80.0)) // down to 80 Hz, a guitar's low E
    });
    let note_on = EventKind::NoteOn { channel: 0, key: 45, velocity: 0.8, note_id: -1 };
    let mut out = vec![0.0f32; 4_800];
    guitar.process(&[Event::new(0, note_on)], out.len(), |voices, range| {
        for (voice, note) in voices.active_mut() {
            voice.0.set_frequency(note.frequency()); // bends and vibrato
            for sample in &mut out[range.clone()] {
                *sample += voice.0.process(0.0);
            }
        }
    });
    assert!(out.iter().any(|s| s.abs() > 0.1), "A2 should sound");
}
```

`StringSettings` says what the string is made of. `decay` is how long the note
rings and `high_decay` how long its highs do, which is most of what tells nylon
from steel. `stiffness` pulls the overtones sharp, from a guitar's trace of it to
the clang of a thick wire. `position` is where you pluck, and `pickup` turns it
into an electric guitar.

What you pass to `process` goes into the string at the bridge, so a little of
the other strings' sound there makes it hum along with them:

```rust,ignore
let hum = 0.002 * everything_last_sample;
out += string.process(hum);
```

Keep the amount small: the strings feed each other round and round.

## A wind instrument

A string is set going once and left to ring. A wind instrument is blown the whole
time, so it takes two parts: a `Tube`, and what the player does at its end. Those
two answer each other every sample. The tube hands over the wave that has just
come back, and the reed or the jet returns the one that sets off again.

```rust
use ichos::dsp::physical::{Reed, Tube, TubeMouth, TubeSettings};

let mut tube = Tube::new(48_000.0, TubeMouth::Closed, 100.0);
let mut reed = Reed::new(48_000.0);
tube.set(220.0, TubeSettings::default());
tube.set_answer_delay(reed.delay()); // in tune with this reed

let mut loudest = 0.0f32;
for n in 0..24_000 {
    let breath = 0.6 * (n as f32 / 960.0).min(1.0); // blown in over 20 ms
    let x = tube.process(|back| reed.play(breath, back));
    loudest = loudest.max(x.abs());
}
assert!(loudest > 0.05);
```

`breath` is the player: it's the envelope, the volume and the tone at once. Too
little gives only air, more is louder and brighter, and too much chokes the reed.
Drive it from an `Adsr`, the mod wheel or a breath controller, and don't multiply
the result by an envelope as well.

| To make | Use |
|---|---|
| a clarinet | `TubeMouth::Closed` and a `Reed` |
| a flute | `TubeMouth::Open` and a `Jet`, with noise in the breath. Give the jet the note as well: `jet.set_frequency(hz)` |
| a flute that overblows | a breath above 0.8: it jumps up an octave |
| something nobody has built | put any sound of your own in the closure |

The bell (`bell_hz`) decides which waves stay in and which get out. Notes near it
hardly speak, so raise it to a few times the note for a high part.

## Bars, bells and drums

Solid things ring at a few pitches of their own, each fading in its own time.
Which pitches depends on the shape, so `ModalBody` takes a `Shape` and a note, and
you strike it:

```rust
use ichos::dsp::physical::{BodySettings, MAX_SHAPE_MODES, ModalBody, Shape};

let mut bar = ModalBody::new(48_000.0, MAX_SHAPE_MODES);
bar.set(Shape::MarimbaBar, 220.0, BodySettings::default());
bar.strike(0.8, 0.3); // fairly loud, with a soft mallet
let ringing: Vec<f32> = (0..4_800).map(|_| bar.process(0.0)).collect();
assert!(ringing.iter().any(|s| s.abs() > 0.05));
```

| `Shape` | Sounds like | `decay` and `high_decay` to start from |
|---|---|---|
| `MarimbaBar` | marimba, vibraphone | 1.2 and 0.05; 6 and 1.5 in metal |
| `XylophoneBar` | xylophone | 0.5 and 0.05 |
| `FreeBar` | glockenspiel, chimes, tubular bells | 6 and 1.5 |
| `Tongue` | kalimba, music box | 2 and 0.2 |
| `Drumhead` | tom, timpani | 0.5 and 0.05 |
| `Bell` | church bell | 12 and 1 |
| `Bowl` | glass, singing bowl | 2 and 0.3 |

`position` is where you strike it. A drum hit in the middle thumps, and near the
rim it rings. For something of your own, list the pitches yourself with
`set_modes`.

## The body of an instrument

A string alone sounds thin, because on a real instrument you mostly hear the wood.
A `ModalBody` that is fed rather than struck does that job, and `guitar_body()` has
the pitches a guitar's box rings at. One body serves all the strings:

```rust
use ichos::dsp::physical::{ModalBody, ModelString, StringSettings, guitar_body};

let mut string = ModelString::new(48_000.0, 80.0);
let mut body = ModalBody::new(48_000.0, 16);
string.set(110.0, StringSettings::default());
body.set_modes(&guitar_body());
string.pluck(0.8, 0.5);
for _ in 0..4_800 {
    let strings = string.process(0.0); // add up all the voices here
    let out = 0.5 * strings + 0.5 * body.process(strings);
    assert!(out.abs() < 4.0);
}
```
