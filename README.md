# Ichos

A Rust framework for audio applications and plugins, in the spirit of JUCE.

Write your audio code once as a `Plugin`, and run it as:

- a **desktop app** for macOS, Windows and Linux (works today)
- a **CLAP, VST3, AU or LV2 plugin** for Ableton Live, Logic Pro, Reaper and other DAWs (in progress, see the [roadmap](docs/ROADMAP.md))

Ichos handles audio and MIDI devices, thread-safe parameters, presets and GUI
hosting. You write the DSP and the interface, using egui or any egui widget library.

> **Status: 0.1, Phases 0 and 1 of the roadmap.** The core API, DSP basics,
> the standalone runner and the egui adapter work. Plugin formats come next.
> Expect breaking changes before 1.0.

## Try it

```sh
cargo run --release -p poly-synth
```

This opens a 16-voice synth. Play it with a MIDI keyboard, the on-screen
keys, or `A`–`L` on your computer keyboard (`Z` and `X` change octave).

```sh
cargo run --release -p poly-synth -- --list-devices
cargo run --release -p poly-synth -- --output "MacBook Pro Speakers" --buffer 128
cargo run --release -p poly-synth -- --record take1.wav --record-format 24
```

In a standalone app, the device's input channels feed the plugin's main input
first and its sidechain after that. `--record-input` captures every input
channel before the plugin.

## A minimal plugin

```rust
use ichos::prelude::*;

#[derive(Params)]
struct GainParams {
    gain: FloatParam,
}

struct Gain {
    params: Arc<GainParams>,
}

impl Default for Gain {
    fn default() -> Self {
        let gain = FloatParam::new("gain", "Gain", 0.0, FloatRange::Linear { min: -60.0, max: 12.0 })
            .with_unit(" dB");
        Self { params: Arc::new(GainParams { gain }) }
    }
}

impl Plugin for Gain {
    const INFO: PluginInfo = PluginInfo {
        name: "Gain",
        vendor: "Me",
        id: "com.example.gain",
        ..PluginInfo::effect()
    };
    type Params = GainParams;

    fn params(&self) -> Arc<GainParams> {
        self.params.clone()
    }

    fn process(&mut self, buffer: &mut Buffer, _: &mut ProcessContext) -> ProcessStatus {
        buffer.apply_gain(ichos::dsp::db_to_gain(self.params.gain.value()));
        ProcessStatus::Normal
    }

    fn editor(&mut self) -> Option<Box<dyn Editor>> {
        let params = self.params.clone();
        Some(ichos::gui::create_editor((320, 120), params, |ui, params| {
            ichos::gui::generic_ui(ui, &**params);
        }))
    }
}

fn main() {
    ichos::standalone::run::<Gain>().unwrap();
}
```

Real code would smooth the gain with `ichos::dsp::Smoother` to avoid zipper
noise. The poly-synth example shows how.

## Crates

| Crate | Purpose |
|---|---|
| `ichos` | The one to depend on. Re-exports everything below. |
| `ichos-core` | `Plugin` trait, planar `Buffer`, events, transport, offline `render` |
| `ichos-params` | Lock-free parameters, ranges, text formatting, preset state |
| `ichos-dsp` | Oscillators, state-variable filter, ADSR, smoothing |
| `ichos-standalone` | Desktop runner: audio devices (cpal), MIDI (midir), editor window |
| `ichos-egui` | egui editors, parameter widgets, generic editor, on-screen keyboard |

See [docs/ARCHITECTURE.md](docs/ARCHITECTURE.md) for how it fits together.

## Linux

Install the ALSA and X11 headers first:

```sh
sudo apt install libasound2-dev libx11-dev libxkbcommon-dev libgl1-mesa-dev
```

## Licence

MIT. See [LICENSE](LICENSE).
