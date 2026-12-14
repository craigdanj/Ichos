# Standalone apps

`ichos::standalone::run::<MyPlugin>()` runs a plugin as a desktop app: its
editor in a window, audio through the system's devices, MIDI from every
connected controller, and the computer keyboard as a MIDI keyboard. Your
plugin doesn't need to know it isn't in a DAW.

```rust,ignore
fn main() {
    ichos::standalone::run::<MySynth>().unwrap();
}
```

## Command-line options

Every Ichos app takes the same options:

```sh
my-synth --list-devices
my-synth --output "MacBook Pro Speakers" --buffer 128
my-synth --record take1.wav --record-format 24
```

- `--list-devices` shows the audio devices; `--input`, `--output` and
  `--buffer` choose a device and block size.
- `--record <file>` records the output to WAV, in the format
  `--record-format` gives (16, 24 or 32-bit float).
- `--record-input <file>` records every input channel, before the plugin.
- The device's input channels feed the plugin's main input first and its
  sidechain after that.

## Settings that last

The app remembers its settings between launches: parameters, MIDI-learn
links and the plugin's own state (the sampler's loaded file, say). They're
restored at launch and saved on quit and every 10 seconds, in the system's
app settings folder (`~/Library/Application Support/<vendor>/<name>` on
macOS).

- `--state <file>` keeps them somewhere else.
- `--fresh` starts from the defaults.
- `--no-state` neither restores nor saves.

When the app quits, it prints the CPU load and any
[real-time violations](realtime-safety.md).

## Building your own app

`run_with(plugin, options)` runs a plugin you've already made, with options
from code instead of the command line. For an app with its own window or
routing, use the piece `run` is built on: `Session` runs a plugin on the
audio devices and gives you its state, and `session.saved_state(path)` keeps
settings between launches the same way.
