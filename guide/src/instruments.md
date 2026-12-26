# Instruments

An instrument turns notes into sound. The hard part isn't the oscillator but
deciding which voice plays which note. What happens when there are more notes
than voices? How do sustain pedals, glides, mono and legato modes work? How
do per-note expressions reach the right voice? `ichos::voices::Voices` does
all of that. You write one voice.

## A small synth

```rust
use ichos::dsp::{Adsr, AdsrSettings, Oscillator, Waveform};
use ichos::prelude::*;
use ichos::voices::{NoteState, Voice, VoiceConfig, Voices};

#[derive(Params)]
struct SynthParams {
    volume: FloatParam,
}

struct SineVoice {
    osc: Oscillator,
    env: Adsr,
    velocity: f32,
}

impl Voice for SineVoice {
    fn start(&mut self, note: &NoteState) {
        self.velocity = note.velocity;
        self.env.note_on();
    }
    fn release(&mut self, _: &NoteState) {
        self.env.note_off();
    }
    fn is_active(&self) -> bool {
        self.env.is_active()
    }
    fn reset(&mut self) {
        self.env.reset();
    }
}

fn make_voice(sample_rate: f64) -> SineVoice {
    let mut env = Adsr::new(sample_rate);
    env.set(AdsrSettings { attack: 0.005, decay: 0.2, sustain: 0.6, release: 0.3 });
    SineVoice { osc: Oscillator::new(Waveform::Sine), env, velocity: 0.0 }
}

struct Synth {
    params: Arc<SynthParams>,
    voices: Voices<SineVoice>,
    sample_rate: f64,
}

impl Default for Synth {
    fn default() -> Self {
        let volume = FloatParam::new("volume", "Volume", 0.3, FloatRange::Linear { min: 0.0, max: 1.0 });
        Self {
            params: Arc::new(SynthParams { volume }),
            voices: Voices::new(VoiceConfig { polyphony: 8, ..VoiceConfig::default() }, 48_000.0, |_| make_voice(48_000.0)),
            sample_rate: 48_000.0,
        }
    }
}

impl Plugin for Synth {
    const INFO: PluginInfo = PluginInfo {
        name: "Sine Synth",
        vendor: "Me",
        id: "com.example.sine-synth",
        ..PluginInfo::instrument()
    };
    type Params = SynthParams;

    fn params(&self) -> Arc<SynthParams> {
        self.params.clone()
    }

    fn prepare(&mut self, config: &ProcessConfig) -> bool {
        // Make the voices here, where allocating is fine.
        self.sample_rate = config.sample_rate;
        let sample_rate = config.sample_rate;
        self.voices = Voices::new(*self.voices.config(), sample_rate, |_| make_voice(sample_rate));
        true
    }

    fn process(&mut self, buffer: &mut Buffer, context: &mut ProcessContext) -> ProcessStatus {
        let frames = buffer.frames();
        let (sample_rate, volume) = (self.sample_rate, self.params.volume.value());
        let out = buffer.channel_mut(0);
        self.voices.process(context.events, frames, |voices, range| {
            for (voice, note) in voices.active_mut() {
                voice.osc.set_frequency(note.frequency(), sample_rate);
                for sample in &mut out[range.clone()] {
                    *sample += voice.osc.next_sample() * voice.env.next_sample() * voice.velocity * volume;
                }
            }
        });
        // So hosts that track notes know which have finished.
        self.voices.take_note_ends(context.output_events, frames.saturating_sub(1) as u32);
        buffer.copy_to_all(0);
        if self.voices.is_active() { ProcessStatus::Normal } else { ProcessStatus::Sleep }
    }
}

fn main() {
    let note_on = EventKind::NoteOn { channel: 0, key: 69, velocity: 1.0, note_id: -1 };
    let audio = ichos::render(&mut Synth::default(), 48_000.0, 256, 4_800, &[Event::new(0, note_on)]);
    assert!(audio[0].iter().any(|s| s.abs() > 0.1), "A4 should sound");
}
```

`Voices::process` reads the block's events, starts and releases voices, and
calls your closure for each stretch between events, so every note starts on
its exact sample. It also splits every `control_frames` samples (32 by
default), so anything you set per chunk (pitch, filter cutoff, modulation)
moves smoothly. It never allocates.

Each active voice comes with its `NoteState`: `frequency()` (with pitch
bend, glide and tuning applied), `velocity`, `pressure()`, the per-note
`expression(...)`s, and `modulate(...)` for host modulation.

## Voice modes

`VoiceConfig` sets how notes are given to voices:

| Field | Options |
|---|---|
| `polyphony` | how many voices |
| `mode` | `VoiceMode::Poly`, `Mono` or `Legato` |
| `stealing` | which voice a new note takes when all are busy: oldest, quietest, lowest or highest (released notes always go first) |
| `glide`, `glide_time` | glide between notes always, or only when legato |
| `unison` | voices per note, with `NoteState::unison_spread()` for detune and pan |
| `pitch_bend_range` | in semitones |
| `control_frames` | how often the closure is split for control updates |

Change it while running with `Voices::set_config`. The sustain and sostenuto
pedals work in every mode.

## Expressive controllers

Per-note pitch bend, pressure and timbre arrive from MPE controllers (the
Seaboard, LinnStrument and others), from CLAP note expressions and from VST3
note expressions. Set `note_expressions: true` in `PluginInfo` to get them all
as `EventKind::NoteExpression`. `Voices` matches each to the note it belongs
to: bend is already in `note.frequency()`, and a voice reads the rest with
`note.pressure()` and `note.expression(NoteExpression::Brightness)`.

An MPE controller sends each note on a MIDI channel of its own. Ichos notices
by itself, from the message such controllers send when they're set up or from
the way they play. Some DAWs hold that message back, so give the user a switch:
`ichos::gui::mpe_menu(ui)` offers Auto, On and Off, and shows when MPE is being
read. The choice is saved with the project. In your own editor, use
`MidiMap::mpe` and `set_mpe`.

Bend ranges come from the controller: 48 semitones for a note's own bend and 2
for the whole instrument's unless it says otherwise. The sustain pedal on the
main channel holds every note.

## An on-screen keyboard

`ichos::gui::Keyboard` draws a playable keyboard and turns the computer's
`A`–`L` row into keys (`Z` and `X` change octave). It sends notes to the
audio thread through an `event_queue`; the poly-synth example shows the
wiring.
