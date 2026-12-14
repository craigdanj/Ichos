# A plugin, line by line

Here's a complete gain plugin with a smoothed gain control and an editor. It
runs as a standalone app and, with one line per format, as a plugin.

```rust,no_run
use ichos::dsp::{Smoother, db_to_gain};
use ichos::prelude::*;

#[derive(Params)]
struct GainParams {
    gain: FloatParam,
}

struct Gain {
    params: Arc<GainParams>,
    gain: Smoother,
}

impl Default for Gain {
    fn default() -> Self {
        let gain = FloatParam::new("gain", "Gain", 0.0, FloatRange::Linear { min: -60.0, max: 12.0 })
            .with_unit(" dB");
        Self {
            params: Arc::new(GainParams { gain }),
            gain: Smoother::new(20.0),
        }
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

    fn prepare(&mut self, config: &ProcessConfig) -> bool {
        self.gain.set_sample_rate(config.sample_rate);
        self.gain.reset(self.params.gain.value());
        true
    }

    fn process(&mut self, buffer: &mut Buffer, _: &mut ProcessContext) -> ProcessStatus {
        self.gain.set_target(self.params.gain.value());
        for frame in 0..buffer.frames() {
            let gain = db_to_gain(self.gain.next_sample());
            for channel in buffer.channels_mut() {
                channel[frame] *= gain;
            }
        }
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

## The parameters

```rust,ignore
#[derive(Params)]
struct GainParams {
    gain: FloatParam,
}
```

A plugin's parameters live in their own struct. `#[derive(Params)]` lists its
fields for the host, so each `FloatParam`, `IntParam`, `BoolParam` or
`EnumParam` field becomes something a DAW can automate. Parameters are
atomics: the editor sets them, the audio thread reads them, and neither waits
for the other. They're shared between the two in an `Arc`.

Each parameter has an ID (`"gain"`), a display name, a default and a range.
The ID is what projects and presets store, so **never change an ID once
you've shipped**; change the display name instead. The [parameters
chapter](parameters.md) has the details.

## The plugin's description

```rust,ignore
const INFO: PluginInfo = PluginInfo {
    name: "Gain",
    vendor: "Me",
    id: "com.example.gain",
    ..PluginInfo::effect()
};
```

`PluginInfo` is what DAWs show and how they identify the plugin. The `id` is
a reverse-domain name and, like parameter IDs, must stay the same forever: it
connects saved projects to your plugin. `PluginInfo::effect()` fills in the
rest for a stereo effect; `PluginInfo::instrument()` is the starting point
for a synth (no audio input, MIDI in).

## `prepare` and `process`

The host calls `prepare` before audio starts, and again whenever the sample
rate or block size changes. Allocate here, never in `process`: size your
buffers, set sample rates, reset state. Returning `false` tells the host the
plugin can't run with this configuration.

`process` is called for every block of audio, on the audio thread. The buffer
holds the input on the way in and your output on the way out (it's processed
in place). `buffer.frames()` is the block length, which can be any size up to
`config.max_block_frames`, and can change from one call to the next.

Reading `self.params.gain.value()` gives the current value. Using it directly
would step the gain once per block, which clicks ("zipper noise") when you
move the control. The `Smoother` glides to it over 20 ms instead, one sample
at a time.

`process` must finish quickly, and must not allocate, free, lock or do I/O.
Debug builds check this for you: see [Catching real-time
mistakes](realtime-safety.md).

## The editor

`editor` returns the plugin's window: here an egui editor showing
`generic_ui`, which draws a control for every parameter. The closure runs
every frame with whatever state you passed in, usually the parameters. The
[editors chapter](editors.md) covers drawing your own.

## Running it

`ichos::standalone::run::<Gain>()` runs the plugin as a desktop app. For the
plugin formats, build the crate as a library too, with
`crate-type = ["cdylib", "rlib"]` in `Cargo.toml`, and export each format:

```rust,ignore
ichos::clap::export_clap!(Gain);
ichos::vst3::export_vst3!(Gain);
ichos::lv2::export_lv2!(Gain);
```

`cargo ichos new` sets all of this up for you.
